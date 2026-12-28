//! ソフトウェア RGBA パネル描画エンジンと PNG プレビューエンコーダ。
//!
//! 同梱の Noto Sans JP（WOFF2）を `wuff` で実行時展開して `fontdue` で描画する。
//! 同梱フォント無効時や未配置時は OS フォント（Noto Sans JP 優先）へフォールバックし、
//! フォントが見つからない最小環境でも安全に動作する。

mod canvas;
mod font;
mod hud;
mod image_layout;

pub use hud::{HUD_MAX_BADGES, HUD_MAX_BUTTONS, HUD_WIDTH, hud_buttons_height, hud_info_height};
pub use image_layout::{recommended_minimap_size, recommended_minimap_size_with_badges};

use std::path::Path;
use std::sync::OnceLock;

use fontdue::Font;

use canvas::Canvas;
#[cfg(test)]
use font::truncate_text_with_ellipsis;
use font::{draw_text_fallback_ascii, draw_text_fontdue, load_default_font, load_font_file};
#[cfg(test)]
use hud::HUD_BUTTON_GAP;

use crate::error::OverlayError;
use crate::gesture::TouchTarget;
use crate::types::{
    BadgeTone, ButtonStyle, CoexistenceMode, ColorRgba, MountPreset, OverlayButton, PanelSpec,
    PeerInfo,
};

/// オーバーレイパネル横解像度 [px]。
pub const PANEL_WIDTH: u32 = 512;
/// オーバーレイパネル縦解像度 [px]。
pub const PANEL_HEIGHT: u32 = 640;
/// カーソル専用オーバーレイ画像の一辺 [px]（パネル画像と同じ縮尺）。
pub const CURSOR_SPRITE_SIZE: u32 = 40;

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

        // 2. 画像スロット有効時はコンパクトヘッダー・ミニマップ優先レイアウトへ切り替え
        if let Some(image) = ctx.spec.image.as_ref().filter(|img| img.is_valid()) {
            self.render_wrist_with_image(&mut canvas, ctx, accent, image, cursor_y, &mut targets);
        } else {
            // ヘッダー帯
            self.draw_header(&mut canvas, ctx, accent, cursor_y);
            cursor_y += 66;

            // 区切り線
            canvas.fill_rect(24, cursor_y, 464, 1, ColorRgba::rgba(148, 163, 184, 55));
            cursor_y += 12;

            // ステータスバッジグリッド（2 列構成、最大 6 件）
            if !ctx.spec.badges.is_empty() {
                let rows = self.draw_badges(&mut canvas, ctx, cursor_y);
                cursor_y += rows * 56 + 6;
            }

            // アクションボタン群（下部システムバー上端まで均等配置）
            let available_h = (BOTTOM_BAR_Y - BUTTON_BOTTOM_MARGIN - cursor_y).max(0);
            self.draw_buttons(
                &mut canvas,
                ctx,
                accent,
                cursor_y,
                available_h,
                &mut targets,
            );
        }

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
        let gap = image_layout::choose_button_gap(available_h, count_i32, gaps);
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
            let (bg, border_w, border, indicator_col, text_col) =
                button_card_palette(btn, accent, is_hovered);

            canvas.fill_rounded_rect(x, y, btn_w, btn_h, radius, bg);
            canvas.stroke_rounded_rect(x, y, btn_w, btn_h, radius, border_w, border);
            // 左側の状態インジケータドット
            canvas.fill_circle(x + 22, y + btn_h / 2, dot_r, indicator_col);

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

/// ボタンスタイルと状態に応じた背景色・枠線・ドット色・文字色を返す。
pub(super) fn button_card_palette(
    btn: &OverlayButton,
    accent: ColorRgba,
    is_hovered: bool,
) -> (ColorRgba, i32, ColorRgba, ColorRgba, ColorRgba) {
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
    let border = if is_hovered {
        ColorRgba::rgb(224, 242, 254)
    } else if btn.active {
        ColorRgba::rgba(255, 255, 255, 190)
    } else {
        ColorRgba::rgba(255, 255, 255, 55)
    };
    let border_w = if is_hovered { 3 } else { 1 };
    let indicator_col = if !btn.enabled {
        ColorRgba::rgba(100, 116, 139, 180)
    } else if btn.active {
        ColorRgba::rgb(134, 239, 172)
    } else {
        ColorRgba::rgba(226, 232, 240, 170)
    };
    let text_col = if btn.enabled {
        ColorRgba::rgb(248, 250, 252)
    } else {
        ColorRgba::rgb(148, 163, 184)
    };
    (bg, border_w, border, indicator_col, text_col)
}

/// 2 色を比率 `t` で補間する。
fn mix_color(a: ColorRgba, b: ColorRgba, t: f32, alpha: u8) -> ColorRgba {
    let k = t.clamp(0.0, 1.0);
    let blend = |c1: u8, c2: u8| -> u8 {
        (f32::from(c1) * (1.0 - k) + f32::from(c2) * k)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    ColorRgba::rgba(blend(a.r, b.r), blend(a.g, b.g), blend(a.b, b.b), alpha)
}

#[cfg(test)]
mod tests;
