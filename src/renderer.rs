//! ソフトウェア RGBA パネル描画エンジンと PNG プレビューエンコーダ。
//!
//! 同梱の Noto Sans JP（WOFF2）を `wuff` で実行時展開して `fontdue` で描画する。
//! 同梱フォント無効時や未配置時は OS フォント（Noto Sans JP 優先）へフォールバックし、
//! フォントが見つからない最小環境でも安全に動作する。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fontdue::{Font, FontSettings};

use crate::error::OverlayError;
use crate::gesture::TouchTarget;
use crate::types::{
    BadgeTone, ButtonStyle, CoexistenceMode, ColorRgba, HudInfoPosition, MountPreset, PanelSpec,
    PeerInfo, ScreenSide,
};

/// オーバーレイパネル横解像度 [px]。
pub const PANEL_WIDTH: u32 = 512;
/// オーバーレイパネル縦解像度 [px]。
pub const PANEL_HEIGHT: u32 = 640;
/// カーソル専用オーバーレイ画像の一辺 [px]（パネル画像と同じ縮尺）。
pub const CURSOR_SPRITE_SIZE: u32 = 40;

/// 視界固定時のボタン群・情報欄の画像横幅 [px]。
pub const HUD_WIDTH: u32 = 512;
/// 視界固定時に並べるボタンの最大数。
pub const HUD_MAX_BUTTONS: usize = 6;
/// 視界固定時のボタン 1 個の高さ [px]。
const HUD_BUTTON_HEIGHT: i32 = 112;
/// 視界固定時のボタン間の余白 [px]。
const HUD_BUTTON_GAP: i32 = 12;
/// 視界固定時の情報欄に並べるバッジの最大数。
pub const HUD_MAX_BADGES: usize = 6;

/// 下部システムバーの開始 Y 座標 [px]。
const BOTTOM_BAR_Y: i32 = 564;
/// アクションボタン群下端と下部システムバー上端の最小余白 [px]。
const BUTTON_BOTTOM_MARGIN: i32 = 12;

/// 内部ターゲット ID: ピア切替タブのプレフィックス。
pub const TARGET_PEER_PREFIX: &str = "__toolkit_vr_peer:";
/// 内部ターゲット ID: 共存モード（タブ切替 / 並列表示）のトグル。
pub const TARGET_MODE_TOGGLE: &str = "__toolkit_vr_mode_toggle";
/// 内部ターゲット ID: 装着プリセットのワンタッチ循環切替。
pub const TARGET_MOUNT_CYCLE: &str = "__toolkit_vr_mount_cycle";

/// 描画フレームの入力コンテキスト。
#[derive(Debug, Clone)]
pub struct RenderContext<'a> {
    /// ホストアプリから渡されたパネル定義。
    pub spec: &'a PanelSpec,
    /// 同一手上に検出されているピア一覧。
    pub peers: &'a [PeerInfo],
    /// 現在アクティブなピア ID。
    pub active_peer_id: Option<&'a str>,
    /// 現在の装着プリセット。
    pub mount_preset: MountPreset,
    /// 現在の共存モード。
    pub coexistence_mode: CoexistenceMode,
    /// 検出されている外部オーバーレイ名一覧。
    pub external_conflicts: &'a [String],
    /// 現在ホバー中のターゲット ID。
    pub hovered_id: Option<&'a str>,
    /// カーソルの UV 座標。
    pub cursor_uv: Option<(f32, f32)>,
    /// トリガーを引いているか。
    pub cursor_pressing: bool,
}

/// 1 フレーム分の描画結果（RGBA バッファとタッチ領域テーブル）。
#[derive(Debug, Clone)]
pub struct RenderedPanel {
    /// 画像横幅 [px]。
    pub width: u32,
    /// 画像縦幅 [px]。
    pub height: u32,
    /// RGBA8888 ピクセル列（`width * height * 4` バイト）。
    pub rgba: Vec<u8>,
    /// このフレームで配置されたタッチ領域一覧。
    pub targets: Vec<TouchTarget>,
}

/// プロセス全体で共有するデフォルトフォントキャッシュ（WOFF2 展開・パースを 1 回に限定）。
static DEFAULT_FONT: OnceLock<Option<Font>> = OnceLock::new();

/// 同梱フォント（Noto Sans JP WOFF2 等）がバイナリへ埋め込まれているかを返す。
pub const fn has_bundled_font() -> bool {
    cfg!(toolkit_vr_has_bundled_font)
}

/// パネル描画器。
pub struct PanelRenderer {
    default_font: Option<&'static Font>,
    custom_font: Option<Font>,
}

impl Default for PanelRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl PanelRenderer {
    /// デフォルトフォント（同梱 Noto Sans JP WOFF2 優先）で描画器を初期化する。
    pub fn new() -> Self {
        Self::with_font_path(None)
    }

    /// 任意のカスタムフォントファイル（`.woff2` / `.ttf` / `.otf` 等）を指定して初期化する。
    pub fn with_font_path(font_path: Option<&str>) -> Self {
        let custom_font = font_path
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .and_then(|p| load_font_file(Path::new(p)));
        Self {
            default_font: DEFAULT_FONT.get_or_init(load_default_font).as_ref(),
            custom_font,
        }
    }

    /// 現在有効なフォント参照を返す。
    fn active_font(&self) -> Option<&Font> {
        self.custom_font.as_ref().or(self.default_font)
    }

    /// 現在の状態から 512x640 RGBA パネルとタッチ領域テーブルを生成する。
    pub fn render(&self, ctx: &RenderContext<'_>) -> RenderedPanel {
        let mut canvas = Canvas::new(PANEL_WIDTH, PANEL_HEIGHT);
        let mut targets = Vec::new();

        let accent = ColorRgba::from_hex(&ctx.spec.accent_hex)
            .unwrap_or_else(|| ColorRgba::rgb(0, 100, 148));

        // 背面パネル（半透明ダークネイビー + アクセント枠線）
        canvas.fill_rounded_rect(8, 8, 496, 624, 24, ColorRgba::rgba(13, 20, 32, 242));
        canvas.stroke_rounded_rect(
            8,
            8,
            496,
            624,
            24,
            2,
            ColorRgba::rgba(accent.r, accent.g, accent.b, 190),
        );

        let mut cursor_y: i32 = 22;

        // 1. 同一手に複数ピアがある場合は上部アプリ切替タブバーを表示
        if ctx.peers.len() >= 2 {
            self.draw_peer_tab_bar(&mut canvas, ctx, cursor_y, &mut targets);
            cursor_y += 54;
        }

        // 2. ヘッダー帯
        self.draw_header(&mut canvas, ctx, accent, cursor_y);
        cursor_y += 66;

        // 区切り線
        canvas.fill_rect(24, cursor_y, 464, 1, ColorRgba::rgba(148, 163, 184, 55));
        cursor_y += 12;

        // 3. ステータスバッジグリッド（2 列構成、最大 6 件）
        if !ctx.spec.badges.is_empty() {
            let rows = self.draw_badges(&mut canvas, ctx, cursor_y);
            cursor_y += rows * 56 + 6;
        }

        // 4. アクションボタン群（下部システムバー上端まで均等配置）
        let available_h = (BOTTOM_BAR_Y - BUTTON_BOTTOM_MARGIN - cursor_y).max(0);
        self.draw_buttons(
            &mut canvas,
            ctx,
            accent,
            cursor_y,
            available_h,
            &mut targets,
        );

        // 5. 下部システムバー（装着プリセット切替 + 外部競合/状態表示）
        self.draw_bottom_bar(&mut canvas, ctx, BOTTOM_BAR_Y, &mut targets);

        // 6. カーソルレティクル（最前面）
        if let Some((u, v)) = ctx.cursor_uv {
            draw_cursor_reticle(&mut canvas, u, v, ctx.cursor_pressing);
        }

        RenderedPanel {
            width: PANEL_WIDTH,
            height: PANEL_HEIGHT,
            rgba: canvas.pixels,
            targets,
        }
    }

    /// キャッシュ済みベースパネル RGBA にカーソルのみを合成した新しいバッファを返す。
    ///
    /// ホバーカーソルのみが動いたフレームでテキスト・背景の CPU 再描画を避けるために使用する。
    pub fn compose_with_cursor(
        &self,
        base: &RenderedPanel,
        cursor_uv: Option<(f32, f32)>,
        cursor_pressing: bool,
    ) -> Vec<u8> {
        let mut canvas = Canvas {
            width: base.width,
            height: base.height,
            pixels: base.rgba.clone(),
        };
        if let Some((u, v)) = cursor_uv {
            draw_cursor_reticle(&mut canvas, u, v, cursor_pressing);
        }
        canvas.pixels
    }

    /// カーソル専用オーバーレイ用に、透明背景へカーソルだけを描いた正方形 RGBA を返す。
    ///
    /// 一辺は [`CURSOR_SPRITE_SIZE`] ピクセルで、パネル画像と同じ縮尺で描画する。
    pub fn render_cursor_sprite(&self, pressing: bool) -> Vec<u8> {
        let mut canvas = Canvas::new(CURSOR_SPRITE_SIZE, CURSOR_SPRITE_SIZE);
        draw_cursor_reticle(&mut canvas, 0.5, 0.5, pressing);
        canvas.pixels
    }

    /// 描画済みパネルを PNG バイト列へエンコードする（デスクトップ UI プレビュー用）。
    pub fn encode_png(&self, panel: &RenderedPanel) -> Result<Vec<u8>, OverlayError> {
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, panel.width, panel.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|e| OverlayError::Render(format!("PNG header: {e}")))?;
            writer
                .write_image_data(&panel.rgba)
                .map_err(|e| OverlayError::Render(format!("PNG write: {e}")))?;
        }
        Ok(buf)
    }

    /// 視界固定時のボタン群を、透明な背景へ縦に並べて描画する。
    ///
    /// 画像の高さはボタンの数に合わせて決まる（横幅は [`HUD_WIDTH`]）。
    /// カーソルが合っているボタンは不透明に、それ以外は `idle_alpha` の不透明度で描く。
    pub fn render_hud_buttons(
        &self,
        spec: &PanelSpec,
        hovered_id: Option<&str>,
        idle_alpha: f32,
    ) -> RenderedPanel {
        let accent =
            ColorRgba::from_hex(&spec.accent_hex).unwrap_or_else(|| ColorRgba::rgb(0, 100, 148));
        let count = spec.buttons.len().min(HUD_MAX_BUTTONS);
        let height = hud_buttons_height(spec);
        let mut canvas = Canvas::new(HUD_WIDTH, height);
        let mut targets = Vec::new();
        let idle = if idle_alpha.is_finite() {
            idle_alpha.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let btn_w = HUD_WIDTH as i32;

        for (i, btn) in spec.buttons.iter().take(count).enumerate() {
            let x = 0;
            let y = i as i32 * (HUD_BUTTON_HEIGHT + HUD_BUTTON_GAP);
            let h = HUD_BUTTON_HEIGHT;
            let is_hovered = btn.enabled && hovered_id == Some(btn.id.as_str());

            let base_col = button_style_color(btn.style, accent);
            let bg = if !btn.enabled {
                ColorRgba::rgba(30, 41, 59, 200)
            } else if is_hovered {
                mix_color(base_col, ColorRgba::rgb(255, 255, 255), 0.16, 250)
            } else if btn.active {
                ColorRgba::rgba(base_col.r, base_col.g, base_col.b, 250)
            } else {
                ColorRgba::rgba(base_col.r, base_col.g, base_col.b, 235)
            };
            canvas.fill_rounded_rect(x, y, btn_w, h, 18, bg);
            let (border_w, border) = if is_hovered {
                (5, ColorRgba::rgb(224, 242, 254))
            } else if btn.active {
                (2, ColorRgba::rgba(255, 255, 255, 200))
            } else {
                (2, ColorRgba::rgba(255, 255, 255, 90))
            };
            canvas.stroke_rounded_rect(x, y, btn_w, h, 18, border_w, border);

            let indicator_col = if !btn.enabled {
                ColorRgba::rgba(100, 116, 139, 200)
            } else if btn.active {
                ColorRgba::rgb(134, 239, 172)
            } else {
                ColorRgba::rgba(226, 232, 240, 200)
            };
            canvas.fill_circle(x + 30, y + h / 2, 8, indicator_col);

            let text_col = if btn.enabled {
                ColorRgba::rgb(248, 250, 252)
            } else {
                ColorRgba::rgb(148, 163, 184)
            };
            let text_x = x + 54;
            let text_w = (btn_w - 72) as f32;
            if let Some(sub) = btn.sub_label.as_deref().filter(|s| !s.trim().is_empty()) {
                self.draw_text(
                    &mut canvas,
                    &btn.label,
                    text_x,
                    y + 18,
                    32.0,
                    text_w,
                    text_col,
                );
                self.draw_text(
                    &mut canvas,
                    sub,
                    text_x,
                    y + 64,
                    22.0,
                    text_w,
                    ColorRgba::rgba(226, 232, 240, 225),
                );
            } else {
                self.draw_text(
                    &mut canvas,
                    &btn.label,
                    text_x,
                    y + 36,
                    36.0,
                    text_w,
                    text_col,
                );
            }

            // カーソルが合っていないボタンは半透明にする
            let alpha = if is_hovered {
                1.0
            } else if btn.enabled {
                idle
            } else {
                idle * 0.7
            };
            canvas.scale_alpha_rect(x, y, btn_w, h, alpha);

            targets.push(hud_rect_to_target(
                btn.id.clone(),
                x,
                y,
                btn_w,
                h,
                height,
                btn.enabled,
            ));
        }

        RenderedPanel {
            width: HUD_WIDTH,
            height,
            rgba: canvas.pixels,
            targets,
        }
    }

    /// 視界固定時の情報欄（タイトル・サブタイトル・ステータスバッジ）を描画する。
    ///
    /// 画像の高さはバッジの数に合わせて決まり（横幅は [`HUD_WIDTH`]）、
    /// 全体を `alpha` の不透明度で描く。
    pub fn render_hud_info(&self, spec: &PanelSpec, alpha: f32) -> RenderedPanel {
        let accent =
            ColorRgba::from_hex(&spec.accent_hex).unwrap_or_else(|| ColorRgba::rgb(0, 100, 148));
        let has_subtitle = !spec.subtitle.trim().is_empty();
        let count = spec.badges.len().min(HUD_MAX_BADGES);
        let pad = HUD_INFO_PAD;
        let row_h = HUD_INFO_ROW_HEIGHT;
        let row_gap = HUD_INFO_ROW_GAP;
        let header_h = hud_info_header_height(spec);
        let height = hud_info_height(spec);
        let width = HUD_WIDTH as i32;
        let mut canvas = Canvas::new(HUD_WIDTH, height);

        canvas.fill_rounded_rect(
            0,
            0,
            width,
            height as i32,
            20,
            ColorRgba::rgba(13, 20, 32, 235),
        );
        canvas.stroke_rounded_rect(
            0,
            0,
            width,
            height as i32,
            20,
            2,
            ColorRgba::rgba(accent.r, accent.g, accent.b, 200),
        );
        canvas.fill_rounded_rect(pad, pad + 2, 8, header_h - 8, 4, accent);
        self.draw_text(
            &mut canvas,
            &spec.title,
            pad + 22,
            pad,
            32.0,
            (width - pad * 2 - 22) as f32,
            ColorRgba::rgb(248, 250, 252),
        );
        if has_subtitle {
            self.draw_text(
                &mut canvas,
                &spec.subtitle,
                pad + 22,
                pad + 44,
                20.0,
                (width - pad * 2 - 22) as f32,
                ColorRgba::rgb(148, 163, 184),
            );
        }

        let start_y = pad + header_h + 14;
        let col_w = (width - pad * 2 - 10) / 2;
        for (i, badge) in spec.badges.iter().take(count).enumerate() {
            let col = (i % 2) as i32;
            let row = (i / 2) as i32;
            let x = pad + col * (col_w + 10);
            let y = start_y + row * (row_h + row_gap);
            canvas.fill_rounded_rect(x, y, col_w, row_h, 12, ColorRgba::rgba(24, 34, 52, 235));
            canvas.fill_circle(x + 16, y + 20, 6, badge_tone_color(badge.tone));
            self.draw_text(
                &mut canvas,
                &badge.label,
                x + 30,
                y + 9,
                18.0,
                (col_w - 40) as f32,
                ColorRgba::rgb(148, 163, 184),
            );
            self.draw_text(
                &mut canvas,
                &badge.value,
                x + 14,
                y + 36,
                30.0,
                (col_w - 24) as f32,
                ColorRgba::rgb(241, 245, 249),
            );
        }

        let safe_alpha = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            1.0
        };
        canvas.scale_alpha_rect(0, 0, width, height as i32, safe_alpha);

        RenderedPanel {
            width: HUD_WIDTH,
            height,
            rgba: canvas.pixels,
            targets: Vec::new(),
        }
    }

    /// 視界固定時のボタン群と情報欄を、設定した位置関係どおりに 1 枚へ並べたプレビュー画像を返す。
    ///
    /// 情報欄を反対側に置く設定では左右に並べ、上下に置く設定では縦に並べる。
    pub fn compose_hud_preview(
        &self,
        buttons: &RenderedPanel,
        info: Option<&RenderedPanel>,
        side: ScreenSide,
        info_position: HudInfoPosition,
    ) -> RenderedPanel {
        const GAP: u32 = 24;
        let Some(info) = info.filter(|_| info_position != HudInfoPosition::Hidden) else {
            return RenderedPanel {
                width: buttons.width,
                height: buttons.height,
                rgba: buttons.rgba.clone(),
                targets: Vec::new(),
            };
        };
        let (width, height, buttons_at, info_at) = match info_position {
            HudInfoPosition::Above => (
                buttons.width.max(info.width),
                info.height + GAP + buttons.height,
                (0, info.height + GAP),
                (0, 0),
            ),
            HudInfoPosition::Below => (
                buttons.width.max(info.width),
                buttons.height + GAP + info.height,
                (0, 0),
                (0, buttons.height + GAP),
            ),
            HudInfoPosition::OppositeSide | HudInfoPosition::Hidden => {
                let w = buttons.width + GAP * 4 + info.width;
                let h = buttons.height.max(info.height);
                match side {
                    ScreenSide::Right => (w, h, (info.width + GAP * 4, 0), (0, 0)),
                    ScreenSide::Left => (w, h, (0, 0), (buttons.width + GAP * 4, 0)),
                }
            }
        };
        let mut canvas = Canvas::new(width, height);
        canvas.blit(buttons, buttons_at.0, buttons_at.1);
        canvas.blit(info, info_at.0, info_at.1);
        RenderedPanel {
            width,
            height,
            rgba: canvas.pixels,
            targets: Vec::new(),
        }
    }

    /// 上部ピア切替タブバーと共存モード切替チップを描画する。
    fn draw_peer_tab_bar(
        &self,
        canvas: &mut Canvas,
        ctx: &RenderContext<'_>,
        y: i32,
        targets: &mut Vec<TouchTarget>,
    ) {
        let bar_h = 44;
        let visible_peers = ctx.peers.len().min(4);
        let tabs_total_w = 344;
        let gap = 6;
        let tab_w = (tabs_total_w - gap * (visible_peers as i32 - 1)) / visible_peers as i32;

        for (idx, peer) in ctx.peers.iter().take(visible_peers).enumerate() {
            let x = 24 + idx as i32 * (tab_w + gap);
            let target_id = format!("{TARGET_PEER_PREFIX}{}", peer.app_id);
            let is_active = ctx.active_peer_id == Some(peer.app_id.as_str());
            let is_hovered = ctx.hovered_id == Some(target_id.as_str());
            let peer_accent = ColorRgba::from_hex(&peer.accent_hex)
                .unwrap_or_else(|| ColorRgba::rgb(0, 100, 148));

            let bg = if is_active {
                ColorRgba::rgba(peer_accent.r, peer_accent.g, peer_accent.b, 235)
            } else if is_hovered {
                ColorRgba::rgba(51, 65, 85, 235)
            } else {
                ColorRgba::rgba(30, 41, 59, 210)
            };

            canvas.fill_rounded_rect(x, y, tab_w, bar_h, 10, bg);
            if is_hovered || is_active {
                let border = if is_hovered {
                    ColorRgba::rgb(224, 242, 254)
                } else {
                    ColorRgba::rgba(255, 255, 255, 130)
                };
                canvas.stroke_rounded_rect(x, y, tab_w, bar_h, 10, 2, border);
            }

            let label_col = if is_active {
                ColorRgba::rgb(255, 255, 255)
            } else {
                ColorRgba::rgb(203, 213, 225)
            };
            self.draw_text(
                canvas,
                &peer.short_label,
                x + 10,
                y + 13,
                16.0,
                (tab_w - 20).max(24) as f32,
                label_col,
            );

            targets.push(rect_to_target(target_id, x, y, tab_w, bar_h, true));
        }

        // 右端: 共存モード切替チップ
        let mode_x = 376;
        let mode_w = 112;
        let mode_hovered = ctx.hovered_id == Some(TARGET_MODE_TOGGLE);
        let mode_bg = if mode_hovered {
            ColorRgba::rgba(71, 85, 105, 240)
        } else {
            ColorRgba::rgba(30, 41, 59, 225)
        };
        canvas.fill_rounded_rect(mode_x, y, mode_w, bar_h, 10, mode_bg);
        canvas.stroke_rounded_rect(
            mode_x,
            y,
            mode_w,
            bar_h,
            10,
            if mode_hovered { 2 } else { 1 },
            ColorRgba::rgba(148, 163, 184, 150),
        );
        self.draw_text(
            canvas,
            ctx.coexistence_mode.short_label_ja(),
            mode_x + 12,
            y + 14,
            15.0,
            (mode_w - 20) as f32,
            ColorRgba::rgb(226, 232, 240),
        );
        targets.push(rect_to_target(
            TARGET_MODE_TOGGLE.to_string(),
            mode_x,
            y,
            mode_w,
            bar_h,
            true,
        ));
    }

    /// タイトル・サブタイトル・外部競合インジケータを描画する。
    fn draw_header(&self, canvas: &mut Canvas, ctx: &RenderContext<'_>, accent: ColorRgba, y: i32) {
        canvas.fill_rounded_rect(24, y + 4, 6, 52, 3, accent);
        let max_title_w = if ctx.external_conflicts.is_empty() {
            448.0
        } else {
            330.0
        };
        self.draw_text(
            canvas,
            &ctx.spec.title,
            40,
            y + 4,
            24.0,
            max_title_w,
            ColorRgba::rgb(248, 250, 252),
        );
        self.draw_text(
            canvas,
            &ctx.spec.subtitle,
            40,
            y + 36,
            15.0,
            max_title_w,
            ColorRgba::rgb(148, 163, 184),
        );

        if !ctx.external_conflicts.is_empty() {
            canvas.fill_rounded_rect(382, y + 12, 106, 32, 16, ColorRgba::rgba(180, 83, 9, 220));
            self.draw_text(
                canvas,
                "外部競合",
                398,
                y + 20,
                14.0,
                84.0,
                ColorRgba::rgb(254, 243, 199),
            );
        }
    }

    /// ステータスバッジを 2 列グリッドで描画し、消費行数を返す。
    fn draw_badges(&self, canvas: &mut Canvas, ctx: &RenderContext<'_>, start_y: i32) -> i32 {
        let count = ctx.spec.badges.len().min(6);
        let col_w = 228;
        let row_h = 48;
        let gap = 8;

        for (i, badge) in ctx.spec.badges.iter().take(count).enumerate() {
            let col = (i % 2) as i32;
            let row = (i / 2) as i32;
            let x = 24 + col * (col_w + gap);
            let y = start_y + row * (row_h + gap);

            canvas.fill_rounded_rect(x, y, col_w, row_h, 10, ColorRgba::rgba(24, 34, 52, 225));
            canvas.stroke_rounded_rect(
                x,
                y,
                col_w,
                row_h,
                10,
                1,
                ColorRgba::rgba(71, 85, 105, 140),
            );

            let dot_col = badge_tone_color(badge.tone);
            canvas.fill_circle(x + 14, y + 16, 4, dot_col);
            self.draw_text(
                canvas,
                &badge.label,
                x + 24,
                y + 7,
                13.0,
                (col_w - 34) as f32,
                ColorRgba::rgb(148, 163, 184),
            );
            self.draw_text(
                canvas,
                &badge.value,
                x + 14,
                y + 24,
                17.0,
                (col_w - 24) as f32,
                ColorRgba::rgb(241, 245, 249),
            );
        }

        count.div_ceil(2) as i32
    }

    /// ボタン群を縦積み描画し、操作領域を登録する。
    fn draw_buttons(
        &self,
        canvas: &mut Canvas,
        ctx: &RenderContext<'_>,
        accent: ColorRgba,
        start_y: i32,
        available_h: i32,
        targets: &mut Vec<TouchTarget>,
    ) {
        let buttons = &ctx.spec.buttons;
        if buttons.is_empty() || available_h <= 0 {
            return;
        }
        let count = buttons.len().min(5);
        let count_i32 = count as i32;
        let gaps = count_i32 - 1;
        let mut gap = if gaps > 0 { 10 } else { 0 };
        if gaps > 0 {
            for (candidate_gap, min_btn_h) in [(10, 48), (6, 36), (4, 24), (2, 12), (0, 1)] {
                gap = candidate_gap;
                let h = (available_h - candidate_gap * gaps) / count_i32;
                if h >= min_btn_h {
                    break;
                }
            }
            while gap > 0 && gap * gaps >= available_h {
                gap -= 1;
            }
        }
        let raw_h = (available_h - gap * gaps) / count_i32;
        let btn_h = raw_h.min(82);
        if btn_h <= 0 {
            return;
        }
        let btn_w = 464;
        let radius = if btn_h >= 48 {
            14
        } else {
            (btn_h / 4).clamp(6, 12)
        };
        let dot_r = if btn_h >= 44 { 6 } else { 5 };

        for (i, btn) in buttons.iter().take(count).enumerate() {
            let x = 24;
            let y = start_y + i as i32 * (btn_h + gap);
            let is_hovered = btn.enabled && ctx.hovered_id == Some(btn.id.as_str());

            let base_col = button_style_color(btn.style, accent);
            let bg = if !btn.enabled {
                ColorRgba::rgba(30, 41, 59, 150)
            } else if btn.active {
                ColorRgba::rgba(base_col.r, base_col.g, base_col.b, 245)
            } else if is_hovered {
                mix_color(base_col, ColorRgba::rgb(255, 255, 255), 0.16, 230)
            } else {
                ColorRgba::rgba(base_col.r, base_col.g, base_col.b, 185)
            };

            canvas.fill_rounded_rect(x, y, btn_w, btn_h, radius, bg);

            let border = if is_hovered {
                ColorRgba::rgb(224, 242, 254)
            } else if btn.active {
                ColorRgba::rgba(255, 255, 255, 190)
            } else {
                ColorRgba::rgba(255, 255, 255, 55)
            };
            let border_w = if is_hovered { 3 } else { 1 };
            canvas.stroke_rounded_rect(x, y, btn_w, btn_h, radius, border_w, border);

            // 左側の状態インジケータドット
            let indicator_col = if !btn.enabled {
                ColorRgba::rgba(100, 116, 139, 180)
            } else if btn.active {
                ColorRgba::rgb(134, 239, 172)
            } else {
                ColorRgba::rgba(226, 232, 240, 170)
            };
            canvas.fill_circle(x + 22, y + btn_h / 2, dot_r, indicator_col);

            let text_col = if btn.enabled {
                ColorRgba::rgb(248, 250, 252)
            } else {
                ColorRgba::rgb(148, 163, 184)
            };

            if let Some(sub) = btn.sub_label.as_deref()
                && btn_h >= 38
            {
                let (label_px, sub_px, line_gap, block_h) = if btn_h >= 54 {
                    (20.0, 14.0, 24, 42)
                } else {
                    (16.0, 12.0, 18, 32)
                };
                let top_pad = ((btn_h - block_h) / 2).max(3);
                self.draw_text(
                    canvas,
                    &btn.label,
                    x + 40,
                    y + top_pad,
                    label_px,
                    (btn_w - 56) as f32,
                    text_col,
                );
                self.draw_text(
                    canvas,
                    sub,
                    x + 40,
                    y + top_pad + line_gap,
                    sub_px,
                    (btn_w - 56) as f32,
                    ColorRgba::rgba(226, 232, 240, 210),
                );
            } else {
                let label_px = if btn_h >= 50 {
                    21.0
                } else {
                    (btn_h as f32 * 0.46).clamp(11.0, 19.0)
                };
                let top_pad = ((btn_h - label_px.round() as i32) / 2).max(3);
                self.draw_text(
                    canvas,
                    &btn.label,
                    x + 40,
                    y + top_pad,
                    label_px,
                    (btn_w - 56) as f32,
                    text_col,
                );
            }

            targets.push(rect_to_target(
                btn.id.clone(),
                x,
                y,
                btn_w,
                btn_h,
                btn.enabled,
            ));
        }
    }

    /// 下部システムバー（装着プリセット切替ボタン + 補足ノート）を描画する。
    fn draw_bottom_bar(
        &self,
        canvas: &mut Canvas,
        ctx: &RenderContext<'_>,
        y: i32,
        targets: &mut Vec<TouchTarget>,
    ) {
        let h = 50;
        let mount_w = 264;
        let mount_hovered = ctx.hovered_id == Some(TARGET_MOUNT_CYCLE);
        let mount_bg = if mount_hovered {
            ColorRgba::rgba(51, 65, 85, 240)
        } else {
            ColorRgba::rgba(30, 41, 59, 230)
        };
        canvas.fill_rounded_rect(24, y, mount_w, h, 12, mount_bg);
        canvas.stroke_rounded_rect(
            24,
            y,
            mount_w,
            h,
            12,
            if mount_hovered { 2 } else { 1 },
            ColorRgba::rgba(148, 163, 184, 150),
        );
        let mount_text = format!("位置: {} ▶", ctx.mount_preset.label_ja());
        self.draw_text(
            canvas,
            &mount_text,
            38,
            y + 16,
            16.0,
            (mount_w - 24) as f32,
            ColorRgba::rgb(226, 232, 240),
        );
        targets.push(rect_to_target(
            TARGET_MOUNT_CYCLE.to_string(),
            24,
            y,
            mount_w,
            h,
            true,
        ));

        // 右側: 外部オーバーレイ検知名またはフッター補足
        let info_x = 298;
        let info_w = 190;
        canvas.fill_rounded_rect(info_x, y, info_w, h, 12, ColorRgba::rgba(15, 23, 42, 210));
        let info_text = if let Some(first_conflict) = ctx.external_conflicts.first() {
            format!("検知: {first_conflict}")
        } else if let Some(note) = ctx.spec.footer_note.as_deref() {
            note.to_string()
        } else {
            "指してトリガーで操作".to_string()
        };
        let info_col = if ctx.external_conflicts.is_empty() {
            ColorRgba::rgb(148, 163, 184)
        } else {
            ColorRgba::rgb(251, 191, 36)
        };
        self.draw_text(
            canvas,
            &info_text,
            info_x + 12,
            y + 17,
            14.0,
            (info_w - 22) as f32,
            info_col,
        );
    }

    /// 文字列を最大横幅に収まるよう描画する（`fontdue` または ASCII フォールバック）。
    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &self,
        canvas: &mut Canvas,
        text: &str,
        x: i32,
        y: i32,
        px: f32,
        max_width: f32,
        color: ColorRgba,
    ) {
        if let Some(font) = self.active_font() {
            draw_text_fontdue(canvas, font, text, x, y, px, max_width, color);
        } else {
            let safe_px = if px.is_finite() { px } else { 14.0 };
            let scale = (safe_px / 9.0).round().clamp(1.0, 8.0) as i32;
            draw_text_fallback_ascii(canvas, text, x, y, scale, max_width, color);
        }
    }
}

/// キャンバス最前面に指先カーソルレティクルを描画する。
fn draw_cursor_reticle(canvas: &mut Canvas, u: f32, v: f32, pressing: bool) {
    if !u.is_finite() || !v.is_finite() || canvas.width == 0 || canvas.height == 0 {
        return;
    }
    let max_x = (canvas.width.saturating_sub(1)) as f32;
    let max_y = (canvas.height.saturating_sub(1)) as f32;
    let cx = (u.clamp(0.0, 1.0) * canvas.width as f32)
        .round()
        .clamp(0.0, max_x) as i32;
    let cy = (v.clamp(0.0, 1.0) * canvas.height as f32)
        .round()
        .clamp(0.0, max_y) as i32;
    let (ring_r, ring_col, core_col) = if pressing {
        (
            11,
            ColorRgba::rgba(56, 189, 248, 250),
            ColorRgba::rgba(255, 255, 255, 255),
        )
    } else {
        (
            15,
            ColorRgba::rgba(125, 211, 252, 220),
            ColorRgba::rgba(56, 189, 248, 220),
        )
    };
    canvas.stroke_circle(cx, cy, ring_r, 3, ring_col);
    canvas.fill_circle(cx, cy, 4, core_col);
}

/// 矩形ピクセル領域を UV タッチターゲットへ変換する。
fn rect_to_target(id: String, x: i32, y: i32, w: i32, h: i32, enabled: bool) -> TouchTarget {
    let pw = PANEL_WIDTH as f32;
    let ph = PANEL_HEIGHT as f32;
    TouchTarget {
        id,
        u_min: (x as f32 / pw).clamp(0.0, 1.0),
        u_max: ((x + w) as f32 / pw).clamp(0.0, 1.0),
        v_min: (y as f32 / ph).clamp(0.0, 1.0),
        v_max: ((y + h) as f32 / ph).clamp(0.0, 1.0),
        enabled,
    }
}

/// 視界固定時の情報欄の外側余白 [px]。
const HUD_INFO_PAD: i32 = 20;
/// 視界固定時の情報欄のバッジ 1 行の高さ [px]。
const HUD_INFO_ROW_HEIGHT: i32 = 80;
/// 視界固定時の情報欄のバッジ行間の余白 [px]。
const HUD_INFO_ROW_GAP: i32 = 10;

/// 視界固定時のボタン群画像の高さ [px] を返す（ボタンが無い場合も 1 個分の高さを確保する）。
pub fn hud_buttons_height(spec: &PanelSpec) -> u32 {
    let rows = spec.buttons.len().clamp(1, HUD_MAX_BUTTONS) as i32;
    (rows * HUD_BUTTON_HEIGHT + (rows - 1) * HUD_BUTTON_GAP) as u32
}

/// 視界固定時の情報欄の見出し部分の高さ [px]。
fn hud_info_header_height(spec: &PanelSpec) -> i32 {
    if spec.subtitle.trim().is_empty() {
        48
    } else {
        76
    }
}

/// 視界固定時の情報欄画像の高さ [px] を返す。
pub fn hud_info_height(spec: &PanelSpec) -> u32 {
    let rows = spec.badges.len().min(HUD_MAX_BADGES).div_ceil(2) as i32;
    let badges_h = if rows > 0 {
        14 + rows * HUD_INFO_ROW_HEIGHT + (rows - 1) * HUD_INFO_ROW_GAP
    } else {
        0
    };
    (HUD_INFO_PAD * 2 + hud_info_header_height(spec) + badges_h) as u32
}

/// 視界固定時の画像（横幅 [`HUD_WIDTH`]・高さ `height`）上の矩形を UV タッチターゲットへ変換する。
fn hud_rect_to_target(
    id: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    height: u32,
    enabled: bool,
) -> TouchTarget {
    let pw = HUD_WIDTH as f32;
    let ph = height.max(1) as f32;
    TouchTarget {
        id,
        u_min: (x as f32 / pw).clamp(0.0, 1.0),
        u_max: ((x + w) as f32 / pw).clamp(0.0, 1.0),
        v_min: (y as f32 / ph).clamp(0.0, 1.0),
        v_max: ((y + h) as f32 / ph).clamp(0.0, 1.0),
        enabled,
    }
}

/// バッジ色調に対応するドット色。
fn badge_tone_color(tone: BadgeTone) -> ColorRgba {
    match tone {
        BadgeTone::Neutral => ColorRgba::rgb(148, 163, 184),
        BadgeTone::Info => ColorRgba::rgb(56, 189, 248),
        BadgeTone::Success => ColorRgba::rgb(74, 222, 128),
        BadgeTone::Warning => ColorRgba::rgb(251, 191, 36),
        BadgeTone::Danger => ColorRgba::rgb(248, 113, 113),
    }
}

/// ボタンスタイルに対応する基準色。
fn button_style_color(style: ButtonStyle, accent: ColorRgba) -> ColorRgba {
    match style {
        ButtonStyle::Primary => accent,
        ButtonStyle::Secondary => ColorRgba::rgb(51, 65, 85),
        ButtonStyle::Success => ColorRgba::rgb(21, 128, 61),
        ButtonStyle::Warning => ColorRgba::rgb(180, 83, 9),
        ButtonStyle::Danger => ColorRgba::rgb(185, 28, 28),
    }
}

/// 2 色を比率 `t` で補間する。
fn mix_color(a: ColorRgba, b: ColorRgba, t: f32, alpha: u8) -> ColorRgba {
    let k = t.clamp(0.0, 1.0);
    let blend = |c1: u8, c2: u8| -> u8 {
        ((c1 as f32) * (1.0 - k) + (c2 as f32) * k)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    ColorRgba::rgba(blend(a.r, b.r), blend(a.g, b.g), blend(a.b, b.b), alpha)
}

/// 同梱フォント（WOFF2 優先）または OS フォントを読み込む。
fn load_default_font() -> Option<Font> {
    #[cfg(toolkit_vr_has_bundled_font)]
    {
        const BUNDLED_BYTES: &[u8] = include_bytes!(env!("TOOLKIT_VR_BUNDLED_FONT_PATH"));
        if let Some(font) = decode_and_parse_font(BUNDLED_BYTES) {
            return Some(font);
        }
    }
    load_system_font()
}

/// フォントファイルを読み込み、WOFF2 / WOFF1 の場合は展開してパースする。
fn load_font_file(path: &Path) -> Option<Font> {
    if !path.is_file() {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    decode_and_parse_font(&bytes)
}

/// WOFF2 / WOFF1 / TTF / OTF / TTC の生バイト列を `fontdue::Font` へ変換する。
fn decode_and_parse_font(raw: &[u8]) -> Option<Font> {
    let decoded: Vec<u8>;
    let sfnt_bytes: &[u8] = if raw.starts_with(b"wOF2") {
        decoded = wuff::decompress_woff2(raw).ok()?;
        &decoded
    } else if raw.starts_with(b"wOFF") {
        decoded = wuff::decompress_woff1(raw).ok()?;
        &decoded
    } else {
        raw
    };
    Font::from_bytes(sfnt_bytes, FontSettings::default()).ok()
}

/// OS 標準・ユーザーインストール済みの日本語フォント（Noto Sans JP 優先）を探索する。
fn load_system_font() -> Option<Font> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    let noto_names = [
        "NotoSansJP-Medium.woff2",
        "NotoSansJP-Medium.ttf",
        "NotoSansJP-Regular.ttf",
        "NotoSansJP-VF.ttf",
        "NotoSansJP-VariableFont_wght.ttf",
        "NotoSansJP[wght].ttf",
        "NotoSansJP-Medium.otf",
        "NotoSansJP-Regular.otf",
        "NotoSansCJKjp-Medium.otf",
        "NotoSansCJKjp-Regular.otf",
    ];

    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
        && !local_app_data.trim().is_empty()
    {
        let user_fonts = PathBuf::from(local_app_data)
            .join("Microsoft")
            .join("Windows")
            .join("Fonts");
        for name in noto_names {
            candidates.push(user_fonts.join(name));
        }
    }

    let win_fonts = Path::new(r"C:\Windows\Fonts");
    for name in noto_names {
        candidates.push(win_fonts.join(name));
    }

    let fallback_paths = [
        // Windows 日本語ゴシック系
        r"C:\Windows\Fonts\YuGothM.ttc",
        r"C:\Windows\Fonts\YuGothB.ttc",
        r"C:\Windows\Fonts\meiryo.ttc",
        r"C:\Windows\Fonts\BIZ-UDGothicR.ttc",
        r"C:\Windows\Fonts\msgothic.ttc",
        r"C:\Windows\Fonts\segoeui.ttf",
        // Linux / SteamOS 日本語・汎用フォント
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Medium.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansJP-Medium.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansJP-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        // macOS
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/System/Library/Fonts/Helvetica.ttc",
    ];
    for path in fallback_paths {
        candidates.push(PathBuf::from(path));
    }

    for path in candidates {
        if let Some(font) = load_font_file(&path) {
            return Some(font);
        }
    }
    None
}

/// 文字列が `max_width` を超える場合、末尾に省略記号（`…` 等）を付与して収まる範囲へ切り詰める。
fn truncate_text_with_ellipsis<F>(
    text: &str,
    max_width: f32,
    ellipsis: &str,
    mut char_width: F,
) -> String
where
    F: FnMut(char) -> f32,
{
    if !max_width.is_finite() || max_width <= 0.0 || text.is_empty() {
        return String::new();
    }

    let mut total_w = 0.0_f32;
    let mut widths: Vec<(char, f32)> = Vec::new();
    for ch in text.chars() {
        let w = char_width(ch);
        let safe_w = if w.is_finite() && w >= 0.0 { w } else { 0.0 };
        total_w += safe_w;
        widths.push((ch, safe_w));
    }
    if total_w <= max_width {
        return text.to_string();
    }

    let ellipsis_w: f32 = ellipsis
        .chars()
        .map(|ch| {
            let w = char_width(ch);
            if w.is_finite() && w >= 0.0 { w } else { 0.0 }
        })
        .sum();
    if ellipsis_w > max_width {
        return String::new();
    }

    let limit = max_width - ellipsis_w;
    let mut out = String::new();
    let mut used = 0.0_f32;
    for (ch, w) in widths {
        if used + w > limit {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str(ellipsis);
    out
}

/// `fontdue` で UTF-8 文字列を描画する。
#[allow(clippy::too_many_arguments)]
fn draw_text_fontdue(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    x: i32,
    y: i32,
    px: f32,
    max_width: f32,
    color: ColorRgba,
) {
    if !px.is_finite() || px <= 0.0 || !max_width.is_finite() || max_width <= 0.0 {
        return;
    }
    let ellipsis = if font.lookup_glyph_index('…') != 0 {
        "…"
    } else {
        "..."
    };
    let fitted = truncate_text_with_ellipsis(text, max_width, ellipsis, |ch| {
        font.metrics(ch, px).advance_width
    });
    if fitted.is_empty() {
        return;
    }

    let ascent = font
        .horizontal_line_metrics(px)
        .map(|m| m.ascent)
        .unwrap_or(px * 0.82);
    let baseline_y = y as f32 + ascent;
    let mut pen_x = x as f32;
    let right_limit = x as f32 + max_width + 0.5;

    for ch in fitted.chars() {
        let (metrics, bitmap) = font.rasterize(ch, px);
        if pen_x + metrics.advance_width > right_limit {
            break;
        }
        let gx = (pen_x + metrics.xmin as f32).round() as i32;
        let gy = (baseline_y - metrics.height as f32 - metrics.ymin as f32).round() as i32;

        for row in 0..metrics.height {
            for col in 0..metrics.width {
                let cov = bitmap[row * metrics.width + col];
                if cov == 0 {
                    continue;
                }
                let a = ((color.a as u16 * cov as u16) / 255) as u8;
                canvas.blend_pixel(
                    gx.saturating_add(col as i32),
                    gy.saturating_add(row as i32),
                    ColorRgba::rgba(color.r, color.g, color.b, a),
                );
            }
        }
        pen_x += metrics.advance_width;
    }
}

/// フォント未存在環境向けの最小限フォールバック描画（ドットマーカー）。
fn draw_text_fallback_ascii(
    canvas: &mut Canvas,
    text: &str,
    x: i32,
    y: i32,
    scale: i32,
    max_width: f32,
    color: ColorRgba,
) {
    let step = (scale * 6).max(6);
    let fitted = truncate_text_with_ellipsis(text, max_width, "…", |_| step as f32);
    for (idx, ch) in fitted.chars().enumerate() {
        if ch.is_whitespace() {
            continue;
        }
        let cx = x.saturating_add((idx as i32).saturating_mul(step));
        if ch == '…' {
            let dot_y = y.saturating_add((scale * 4).max(3));
            canvas.fill_rect(cx, dot_y, scale.max(2), scale.max(2), color);
            canvas.fill_rect(
                cx.saturating_add(scale.max(2) + 1),
                dot_y,
                scale.max(2),
                scale.max(2),
                color,
            );
        } else {
            canvas.fill_rect(cx, y + scale, (scale * 4).max(3), (scale * 5).max(4), color);
        }
    }
}

/// 軽量 2D RGBA ソフトウェアキャンバス。
struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
        }
    }

    fn blend_pixel(&mut self, x: i32, y: i32, src: ColorRgba) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || src.a == 0 {
            return;
        }
        let idx = ((y as u32 * self.width + x as u32) * 4) as usize;
        if src.a == 255 {
            self.pixels[idx] = src.r;
            self.pixels[idx + 1] = src.g;
            self.pixels[idx + 2] = src.b;
            self.pixels[idx + 3] = 255;
            return;
        }

        let sa = src.a as f32 / 255.0;
        let da = self.pixels[idx + 3] as f32 / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 1e-6 {
            return;
        }
        let blend_ch = |sc: u8, dc: u8| -> u8 {
            let val = (sc as f32 * sa + dc as f32 * da * (1.0 - sa)) / out_a;
            val.round().clamp(0.0, 255.0) as u8
        };
        self.pixels[idx] = blend_ch(src.r, self.pixels[idx]);
        self.pixels[idx + 1] = blend_ch(src.g, self.pixels[idx + 1]);
        self.pixels[idx + 2] = blend_ch(src.b, self.pixels[idx + 2]);
        self.pixels[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    /// 矩形範囲の画素の不透明度に `factor` (0.0..=1.0) を掛ける。
    fn scale_alpha_rect(&mut self, x: i32, y: i32, w: i32, h: i32, factor: f32) {
        if !factor.is_finite() || factor >= 1.0 {
            return;
        }
        let f = factor.max(0.0);
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                let idx = ((py as u32 * self.width + px as u32) * 4 + 3) as usize;
                self.pixels[idx] = (self.pixels[idx] as f32 * f).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    /// 別の画像を `(x, y)` を左上として上書きで貼り付ける（はみ出した部分は捨てる）。
    fn blit(&mut self, src: &RenderedPanel, x: u32, y: u32) {
        let expected = (src.width as usize) * (src.height as usize) * 4;
        if src.rgba.len() != expected {
            return;
        }
        for sy in 0..src.height {
            let dy = y + sy;
            if dy >= self.height {
                break;
            }
            let copy_w = src.width.min(self.width.saturating_sub(x));
            if copy_w == 0 {
                return;
            }
            let s = ((sy * src.width) * 4) as usize;
            let d = ((dy * self.width + x) * 4) as usize;
            let n = (copy_w * 4) as usize;
            self.pixels[d..d + n].copy_from_slice(&src.rgba[s..s + n]);
        }
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: ColorRgba) {
        for py in y..(y + h) {
            for px in x..(x + w) {
                self.blend_pixel(px, py, color);
            }
        }
    }

    fn fill_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, color: ColorRgba) {
        let clamped_r = r.min(w / 2).min(h / 2).max(0);
        for py in y..(y + h) {
            for px in x..(x + w) {
                if inside_rounded_rect(px - x, py - y, w, h, clamped_r) {
                    self.blend_pixel(px, py, color);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stroke_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        thickness: i32,
        color: ColorRgba,
    ) {
        let r = radius.min(w / 2).min(h / 2).max(0);
        let t = thickness.max(1);
        let inner_w = (w - t * 2).max(0);
        let inner_h = (h - t * 2).max(0);
        let inner_r = (r - t).max(0);

        for py in y..(y + h) {
            for px in x..(x + w) {
                let lx = px - x;
                let ly = py - y;
                let in_outer = inside_rounded_rect(lx, ly, w, h, r);
                if !in_outer {
                    continue;
                }
                let in_inner = lx >= t
                    && ly >= t
                    && lx < w - t
                    && ly < h - t
                    && inside_rounded_rect(lx - t, ly - t, inner_w, inner_h, inner_r);
                if !in_inner {
                    self.blend_pixel(px, py, color);
                }
            }
        }
    }

    fn fill_circle(&mut self, cx: i32, cy: i32, radius: i32, color: ColorRgba) {
        let r2 = radius * radius;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy <= r2 {
                    self.blend_pixel(cx.saturating_add(dx), cy.saturating_add(dy), color);
                }
            }
        }
    }

    fn stroke_circle(&mut self, cx: i32, cy: i32, radius: i32, thickness: i32, color: ColorRgba) {
        let outer2 = radius * radius;
        let inner = (radius - thickness.max(1)).max(0);
        let inner2 = inner * inner;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let d2 = dx * dx + dy * dy;
                if d2 <= outer2 && d2 >= inner2 {
                    self.blend_pixel(cx.saturating_add(dx), cy.saturating_add(dy), color);
                }
            }
        }
    }
}

/// ローカル座標 `(lx, ly)` が角丸矩形内部にあるか判定する。
fn inside_rounded_rect(lx: i32, ly: i32, w: i32, h: i32, r: i32) -> bool {
    if lx < 0 || ly < 0 || lx >= w || ly >= h {
        return false;
    }
    if r <= 0 {
        return true;
    }
    let dx = if lx < r {
        r - lx
    } else if lx >= w - r {
        lx - (w - r - 1)
    } else {
        0
    };
    let dy = if ly < r {
        r - ly
    } else if ly >= h - r {
        ly - (h - r - 1)
    } else {
        0
    };
    dx * dx + dy * dy <= r * r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{HandSide, OverlayButton, StatusBadge};

    fn sample_spec() -> PanelSpec {
        PanelSpec {
            title: "VR Overlay Demo".to_string(),
            subtitle: "20261205_0100".to_string(),
            accent_hex: "#006494".to_string(),
            badges: vec![
                StatusBadge {
                    label: "OSC".to_string(),
                    value: "受信中".to_string(),
                    tone: BadgeTone::Success,
                },
                StatusBadge {
                    label: "記録地点".to_string(),
                    value: "12 件".to_string(),
                    tone: BadgeTone::Info,
                },
            ],
            buttons: vec![
                OverlayButton {
                    id: "record_point".to_string(),
                    label: "現在地を記録".to_string(),
                    sub_label: Some("OSC 座標を即保存".to_string()),
                    style: ButtonStyle::Primary,
                    active: false,
                    enabled: true,
                },
                OverlayButton {
                    id: "toggle_track".to_string(),
                    label: "ルート記録開始".to_string(),
                    sub_label: None,
                    style: ButtonStyle::Success,
                    active: true,
                    enabled: true,
                },
            ],
            footer_note: None,
        }
    }

    #[test]
    fn renders_valid_rgba_and_png_with_peer_tabs() {
        let renderer = PanelRenderer::new();
        let spec = sample_spec();
        let peers = vec![
            PeerInfo {
                app_id: "app-alpha".to_string(),
                display_name: "Alpha App".to_string(),
                short_label: "Alpha".to_string(),
                accent_hex: "#006494".to_string(),
                hand: HandSide::Left,
                mount_preset: MountPreset::LeftInnerWrist,
                pid: 100,
                updated_at_ms: 1,
            },
            PeerInfo {
                app_id: "app-beta".to_string(),
                display_name: "Beta App".to_string(),
                short_label: "Beta".to_string(),
                accent_hex: "#15803d".to_string(),
                hand: HandSide::Left,
                mount_preset: MountPreset::LeftInnerWrist,
                pid: 200,
                updated_at_ms: 1,
            },
        ];

        let ctx = RenderContext {
            spec: &spec,
            peers: &peers,
            active_peer_id: Some("app-alpha"),
            mount_preset: MountPreset::LeftInnerWrist,
            coexistence_mode: CoexistenceMode::ExclusiveTab,
            external_conflicts: &[],
            hovered_id: Some("record_point"),
            cursor_uv: Some((0.5, 0.6)),
            cursor_pressing: false,
        };

        let panel = renderer.render(&ctx);
        assert_eq!(panel.rgba.len(), (PANEL_WIDTH * PANEL_HEIGHT * 4) as usize);
        assert!(panel.targets.iter().any(|t| t.id == "record_point"));
        assert!(panel.targets.iter().any(|t| t.id == TARGET_MOUNT_CYCLE));
        assert!(panel.targets.iter().any(|t| t.id == TARGET_MODE_TOGGLE));
        let beta_tab = format!("{TARGET_PEER_PREFIX}app-beta");
        assert!(panel.targets.iter().any(|t| t.id == beta_tab));

        let png = renderer.encode_png(&panel).expect("png encode");
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    }

    #[test]
    fn bundled_font_decodes_japanese_when_embedded() {
        if has_bundled_font() {
            let renderer = PanelRenderer::new();
            let font = renderer.active_font().expect("bundled font must decode");
            let (metrics, bitmap) = font.rasterize('町', 24.0);
            assert!(metrics.width > 0 && metrics.height > 0);
            assert!(!bitmap.is_empty());
        }
    }

    #[test]
    fn buttons_never_overflow_bottom_bar_with_peer_tabs_three_badge_rows_and_five_buttons() {
        let renderer = PanelRenderer::new();
        let spec = PanelSpec {
            title: "非常に長いアプリケーションタイトルの表示省略テスト".to_string(),
            subtitle: "20261207_session_overflow_check".to_string(),
            accent_hex: "#006494".to_string(),
            badges: (0..6)
                .map(|i| StatusBadge {
                    label: format!("項目{i}"),
                    value: format!("値 {i} / 非常に長いステータス値"),
                    tone: BadgeTone::Info,
                })
                .collect(),
            buttons: (0..5)
                .map(|i| OverlayButton {
                    id: format!("btn_{i}"),
                    label: format!("アクションボタン {i} の長いラベル"),
                    sub_label: if i % 2 == 0 {
                        Some(format!("補足テキスト {i}"))
                    } else {
                        None
                    },
                    style: ButtonStyle::Primary,
                    active: i == 0,
                    enabled: true,
                })
                .collect(),
            footer_note: Some("非常に長いフッター補足メッセージの表示テスト".to_string()),
        };
        let peers = vec![
            PeerInfo {
                app_id: "app-alpha".to_string(),
                display_name: "Alpha".to_string(),
                short_label: "AlphaLongName".to_string(),
                accent_hex: "#006494".to_string(),
                hand: HandSide::Left,
                mount_preset: MountPreset::LeftInnerWrist,
                pid: 100,
                updated_at_ms: 1,
            },
            PeerInfo {
                app_id: "app-beta".to_string(),
                display_name: "Beta".to_string(),
                short_label: "BetaLongName".to_string(),
                accent_hex: "#15803d".to_string(),
                hand: HandSide::Left,
                mount_preset: MountPreset::LeftInnerWrist,
                pid: 200,
                updated_at_ms: 1,
            },
        ];

        let panel = renderer.render(&RenderContext {
            spec: &spec,
            peers: &peers,
            active_peer_id: Some("app-alpha"),
            mount_preset: MountPreset::LeftInnerWrist,
            coexistence_mode: CoexistenceMode::ExclusiveTab,
            external_conflicts: &[],
            hovered_id: None,
            cursor_uv: None,
            cursor_pressing: false,
        });

        let bottom_target = panel
            .targets
            .iter()
            .find(|t| t.id == TARGET_MOUNT_CYCLE)
            .expect("bottom mount target");

        let btn_targets: Vec<&TouchTarget> = (0..5)
            .map(|i| {
                let id = format!("btn_{i}");
                panel
                    .targets
                    .iter()
                    .find(|t| t.id == id)
                    .expect("button target must exist")
            })
            .collect();

        let max_allowed_v = (BOTTOM_BAR_Y - BUTTON_BOTTOM_MARGIN) as f32 / PANEL_HEIGHT as f32;
        for (idx, t) in btn_targets.iter().enumerate() {
            assert!(t.v_min < t.v_max, "btn_{idx} height must be positive");
            assert!(
                t.v_max < bottom_target.v_min,
                "btn_{idx} bottom ({}) must be strictly above bottom bar top ({})",
                t.v_max,
                bottom_target.v_min
            );
            assert!(
                t.v_max <= max_allowed_v + 1e-5,
                "btn_{idx} bottom ({}) must stay within bottom margin ({})",
                t.v_max,
                max_allowed_v
            );
            if idx > 0 {
                assert!(
                    btn_targets[idx - 1].v_max <= t.v_min + 1e-5,
                    "btn_{} and btn_{idx} must not overlap",
                    idx - 1
                );
            }
        }
    }

    #[test]
    fn hud_buttons_turn_opaque_only_under_the_cursor() {
        let renderer = PanelRenderer::new();
        let spec = sample_spec();
        let count = spec.buttons.len().min(HUD_MAX_BUTTONS);
        assert!(count >= 2, "ボタンが 2 個以上あること");
        let first = spec.buttons[0].id.clone();

        let idle = renderer.render_hud_buttons(&spec, None, 0.4);
        let hovered = renderer.render_hud_buttons(&spec, Some(&first), 0.4);
        assert_eq!(idle.width, HUD_WIDTH);
        assert_eq!(idle.height, hud_buttons_height(&spec));
        assert_eq!(idle.rgba.len(), (idle.width * idle.height * 4) as usize);
        assert_eq!(idle.targets.len(), count);

        // ボタン中央付近（文字のない右寄り）の不透明度を比べる
        let alpha_at = |panel: &RenderedPanel, target: &TouchTarget| {
            let x = (target.u_max * panel.width as f32) as u32 - 20;
            let y = ((target.v_min + target.v_max) * 0.5 * panel.height as f32) as u32;
            panel.rgba[((y * panel.width + x) * 4 + 3) as usize]
        };
        let first_idle = alpha_at(&idle, &idle.targets[0]);
        let first_hover = alpha_at(&hovered, &hovered.targets[0]);
        let second_hover = alpha_at(&hovered, &hovered.targets[1]);
        assert!(first_hover >= 245, "カーソル下は不透明 ({first_hover})");
        assert!(first_idle < 120, "カーソルが無いと半透明 ({first_idle})");
        assert!(
            second_hover < 120,
            "他のボタンは半透明のまま ({second_hover})"
        );

        // ボタンの間は透明
        let gap_y = (idle.targets[0].v_max * idle.height as f32) as u32 + HUD_BUTTON_GAP as u32 / 2;
        assert_eq!(idle.rgba[((gap_y * idle.width + 256) * 4 + 3) as usize], 0);
    }

    #[test]
    fn hud_info_height_matches_badges_and_applies_alpha() {
        let renderer = PanelRenderer::new();
        let spec = sample_spec();
        let info = renderer.render_hud_info(&spec, 0.5);
        assert_eq!(info.width, HUD_WIDTH);
        assert_eq!(info.height, hud_info_height(&spec));
        assert!(info.targets.is_empty());
        let center = ((info.height / 2 * info.width + 4) * 4 + 3) as usize;
        let a = info.rgba[center];
        assert!((100..=135).contains(&a), "背景は指定の不透明度 ({a})");

        let mut no_badges = spec.clone();
        no_badges.badges.clear();
        assert!(hud_info_height(&no_badges) < info.height);
    }

    #[test]
    fn cursor_sprite_is_transparent_outside_the_reticle() {
        let renderer = PanelRenderer::new();
        for pressing in [false, true] {
            let sprite = renderer.render_cursor_sprite(pressing);
            let size = CURSOR_SPRITE_SIZE as usize;
            assert_eq!(sprite.len(), size * size * 4);
            // 四隅は透明、中心は不透明
            assert_eq!(sprite[3], 0);
            let center = (size / 2 * size + size / 2) * 4;
            assert!(sprite[center + 3] > 200);
        }
    }

    #[test]
    fn cursor_reticle_handles_non_finite_and_out_of_range_uv_without_panic() {
        let renderer = PanelRenderer::new();
        let spec = sample_spec();
        let base = renderer.render(&RenderContext {
            spec: &spec,
            peers: &[],
            active_peer_id: None,
            mount_preset: MountPreset::LeftInnerWrist,
            coexistence_mode: CoexistenceMode::ExclusiveTab,
            external_conflicts: &[],
            hovered_id: None,
            cursor_uv: Some((f32::NAN, f32::INFINITY)),
            cursor_pressing: true,
        });
        assert_eq!(base.rgba.len(), (PANEL_WIDTH * PANEL_HEIGHT * 4) as usize);

        for uv in [
            (f32::NAN, 0.5),
            (0.5, f32::NEG_INFINITY),
            (1e30, -1e30),
            (-5.0, 5.0),
        ] {
            let composed = renderer.compose_with_cursor(&base, Some(uv), true);
            assert_eq!(composed.len(), (PANEL_WIDTH * PANEL_HEIGHT * 4) as usize);
        }
    }

    #[test]
    fn truncate_text_appends_ellipsis_when_exceeding_max_width() {
        // 1 文字幅 10px として 50px 以内に収まる文字はそのまま
        assert_eq!(
            truncate_text_with_ellipsis("ABCDE", 50.0, "…", |_| 10.0),
            "ABCDE"
        );
        // 超過時は末尾に省略記号が付与され幅上限以内に収まる
        let truncated = truncate_text_with_ellipsis("あいうえおかきくけこ", 50.0, "…", |_| 10.0);
        assert_eq!(truncated, "あいうえ…");
        assert!(truncated.ends_with('…'));

        // 実フォントが利用可能なら fontdue メトリクスでも省略記号と幅制限を検証
        let renderer = PanelRenderer::new();
        if let Some(font) = renderer.active_font() {
            let ellipsis = if font.lookup_glyph_index('…') != 0 {
                "…"
            } else {
                "..."
            };
            let max_w = 80.0;
            let fitted = truncate_text_with_ellipsis(
                "非常に長い日本語とEnglishの混在ラベル文字列",
                max_w,
                ellipsis,
                |ch| font.metrics(ch, 18.0).advance_width,
            );
            assert!(fitted.ends_with(ellipsis));
            let rendered_w: f32 = fitted
                .chars()
                .map(|ch| font.metrics(ch, 18.0).advance_width)
                .sum();
            assert!(rendered_w <= max_w + 1e-3);
        }
    }
}
