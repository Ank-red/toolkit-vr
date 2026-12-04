//! ソフトウェア RGBA パネル描画エンジンと PNG プレビューエンコーダ。
//!
//! OS 組み込みの日本語システムフォントを `fontdue` で動的ロードして描画し、
//! フォントが見つからない最小環境でも組み込み 5x7 ASCII ビットマップで安全に動作する。

use std::fs;
use std::path::Path;

use fontdue::{Font, FontSettings};

use crate::error::OverlayError;
use crate::gesture::TouchTarget;
use crate::types::{
    BadgeTone, ButtonStyle, CoexistenceMode, ColorRgba, MountPreset, PanelSpec, PeerInfo,
};

/// オーバーレイパネル横解像度 [px]。
pub const PANEL_WIDTH: u32 = 512;
/// オーバーレイパネル縦解像度 [px]。
pub const PANEL_HEIGHT: u32 = 640;

/// 内部ターゲット ID: ピア切替タブのプレフィックス。
pub const TARGET_PEER_PREFIX: &str = "__machirun_peer:";
/// 内部ターゲット ID: 共存モード（タブ切替 / 並列表示）のトグル。
pub const TARGET_MODE_TOGGLE: &str = "__machirun_mode_toggle";
/// 内部ターゲット ID: 装着プリセットのワンタッチ循環切替。
pub const TARGET_MOUNT_CYCLE: &str = "__machirun_mount_cycle";

/// 描画フレームの入力コンテキスト。
#[derive(Debug, Clone)]
pub struct RenderContext<'a> {
    /// ホストアプリから渡されたパネル定義。
    pub spec: &'a PanelSpec,
    /// 同一手上に検出されている Machirun ピア一覧。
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
    /// 指先カーソルの UV 座標。
    pub cursor_uv: Option<(f32, f32)>,
    /// 指先が押下深度にあるか。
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

/// パネル描画器。
pub struct PanelRenderer {
    font: Option<Font>,
}

impl Default for PanelRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl PanelRenderer {
    /// システムの日本語対応フォントを探して描画器を初期化する。
    pub fn new() -> Self {
        Self {
            font: load_system_font(),
        }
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

        // 1. 同一手に複数 Machirun ピアがある場合は上部アプリ切替タブバーを表示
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
        let bottom_bar_y = 564;
        let available_h = (bottom_bar_y - 12 - cursor_y).max(60);
        self.draw_buttons(
            &mut canvas,
            ctx,
            accent,
            cursor_y,
            available_h,
            &mut targets,
        );

        // 5. 下部システムバー（装着プリセット切替 + 外部競合/状態表示）
        self.draw_bottom_bar(&mut canvas, ctx, bottom_bar_y, &mut targets);

        // 6. 指先カーソルレティクル（最前面）
        if let Some((u, v)) = ctx.cursor_uv {
            let cx = (u * PANEL_WIDTH as f32).round() as i32;
            let cy = (v * PANEL_HEIGHT as f32).round() as i32;
            let (ring_r, ring_col, core_col) = if ctx.cursor_pressing {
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

        RenderedPanel {
            width: PANEL_WIDTH,
            height: PANEL_HEIGHT,
            rgba: canvas.pixels,
            targets,
        }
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
    fn draw_header(
        &self,
        canvas: &mut Canvas,
        ctx: &RenderContext<'_>,
        accent: ColorRgba,
        y: i32,
    ) {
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

    /// 物理タッチ対応ボタン群を縦積み描画し、タッチ領域を登録する。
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
        if buttons.is_empty() {
            return;
        }
        let count = buttons.len().min(5);
        let gap = 10;
        let raw_h = (available_h - gap * (count as i32 - 1)) / count as i32;
        let btn_h = raw_h.clamp(52, 82);
        let btn_w = 464;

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

            canvas.fill_rounded_rect(x, y, btn_w, btn_h, 14, bg);

            let border = if is_hovered {
                ColorRgba::rgb(224, 242, 254)
            } else if btn.active {
                ColorRgba::rgba(255, 255, 255, 190)
            } else {
                ColorRgba::rgba(255, 255, 255, 55)
            };
            let border_w = if is_hovered { 3 } else { 1 };
            canvas.stroke_rounded_rect(x, y, btn_w, btn_h, 14, border_w, border);

            // 左側の状態インジケータドット
            let indicator_col = if !btn.enabled {
                ColorRgba::rgba(100, 116, 139, 180)
            } else if btn.active {
                ColorRgba::rgb(134, 239, 172)
            } else {
                ColorRgba::rgba(226, 232, 240, 170)
            };
            canvas.fill_circle(x + 22, y + btn_h / 2, 6, indicator_col);

            let text_col = if btn.enabled {
                ColorRgba::rgb(248, 250, 252)
            } else {
                ColorRgba::rgb(148, 163, 184)
            };

            if let Some(sub) = btn.sub_label.as_deref() {
                let top_pad = ((btn_h - 42) / 2).max(6);
                self.draw_text(
                    canvas,
                    &btn.label,
                    x + 40,
                    y + top_pad,
                    20.0,
                    (btn_w - 56) as f32,
                    text_col,
                );
                self.draw_text(
                    canvas,
                    sub,
                    x + 40,
                    y + top_pad + 24,
                    14.0,
                    (btn_w - 56) as f32,
                    ColorRgba::rgba(226, 232, 240, 210),
                );
            } else {
                let top_pad = ((btn_h - 22) / 2).max(10);
                self.draw_text(
                    canvas,
                    &btn.label,
                    x + 40,
                    y + top_pad,
                    21.0,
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
            "物理タッチ待機中".to_string()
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
        if let Some(font) = &self.font {
            draw_text_fontdue(canvas, font, text, x, y, px, max_width, color);
        } else {
            let scale = (px / 9.0).round().max(1.0) as i32;
            draw_text_fallback_ascii(canvas, text, x, y, scale, color);
        }
    }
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

/// 2 色を比率 `t` で補間する。
fn mix_color(a: ColorRgba, b: ColorRgba, t: f32, alpha: u8) -> ColorRgba {
    let k = t.clamp(0.0, 1.0);
    let blend = |c1: u8, c2: u8| -> u8 {
        ((c1 as f32) * (1.0 - k) + (c2 as f32) * k).round().clamp(0.0, 255.0) as u8
    };
    ColorRgba::rgba(blend(a.r, b.r), blend(a.g, b.g), blend(a.b, b.b), alpha)
}

/// OS 標準の日本語対応システムフォントを検索してロードする。
fn load_system_font() -> Option<Font> {
    let candidates: &[&str] = &[
        // Windows 日本語ゴシック系
        r"C:\Windows\Fonts\YuGothM.ttc",
        r"C:\Windows\Fonts\YuGothB.ttc",
        r"C:\Windows\Fonts\meiryo.ttc",
        r"C:\Windows\Fonts\BIZ-UDGothicR.ttc",
        r"C:\Windows\Fonts\msgothic.ttc",
        r"C:\Windows\Fonts\segoeui.ttf",
        // Linux / SteamOS 日本語・汎用フォント
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansJP-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        // macOS
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/System/Library/Fonts/Helvetica.ttc",
    ];

    for path in candidates {
        if !Path::new(path).exists() {
            continue;
        }
        if let Ok(bytes) = fs::read(path)
            && let Ok(font) = Font::from_bytes(bytes, FontSettings::default())
        {
            return Some(font);
        }
    }
    None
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
    let ascent = font
        .horizontal_line_metrics(px)
        .map(|m| m.ascent)
        .unwrap_or(px * 0.82);
    let baseline_y = y as f32 + ascent;
    let mut pen_x = x as f32;
    let right_limit = x as f32 + max_width;

    for ch in text.chars() {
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
                    gx + col as i32,
                    gy + row as i32,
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
    color: ColorRgba,
) {
    let step = (scale * 6).max(6);
    for (idx, ch) in text.chars().take(24).enumerate() {
        if ch.is_whitespace() {
            continue;
        }
        let cx = x + idx as i32 * step;
        canvas.fill_rect(cx, y + scale, (scale * 4).max(3), (scale * 5).max(4), color);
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
                    self.blend_pixel(cx + dx, cy + dy, color);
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
                    self.blend_pixel(cx + dx, cy + dy, color);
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
            title: "Machirun Beluga".to_string(),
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
                app_id: "machirun-beluga".to_string(),
                display_name: "Machirun Beluga".to_string(),
                short_label: "Beluga".to_string(),
                accent_hex: "#006494".to_string(),
                hand: HandSide::Left,
                mount_preset: MountPreset::LeftInnerWrist,
                pid: 100,
                updated_at_ms: 1,
            },
            PeerInfo {
                app_id: "machirun-driver".to_string(),
                display_name: "Machirun Driver".to_string(),
                short_label: "Driver".to_string(),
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
            active_peer_id: Some("machirun-beluga"),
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
        let driver_tab = format!("{TARGET_PEER_PREFIX}machirun-driver");
        assert!(panel.targets.iter().any(|t| t.id == driver_tab));

        let png = renderer.encode_png(&panel).expect("png encode");
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    }
}
