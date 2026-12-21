//! 視界固定（HeadLocked HUD）モード向けのボタン群・情報欄・プレビュー描画。

use super::canvas::Canvas;
use super::{PanelRenderer, RenderedPanel, badge_tone_color, button_style_color, mix_color};
use crate::gesture::TouchTarget;
use crate::types::{ColorRgba, HudInfoPosition, PanelSpec, ScreenSide};

/// 視界固定時のボタン群・情報欄の画像横幅 [px]。
pub const HUD_WIDTH: u32 = 512;
/// 視界固定時に並べるボタンの最大数。
pub const HUD_MAX_BUTTONS: usize = 6;
/// 視界固定時のボタン 1 個の高さ [px]。
pub(super) const HUD_BUTTON_HEIGHT: i32 = 112;
/// 視界固定時のボタン間の余白 [px]。
pub(super) const HUD_BUTTON_GAP: i32 = 12;
/// 視界固定時の情報欄に並べるバッジの最大数。
pub const HUD_MAX_BADGES: usize = 6;

/// 視界固定時の情報欄の外側余白 [px]。
const HUD_INFO_PAD: i32 = 20;
/// 視界固定時の情報欄のバッジ 1 行の高さ [px]。
const HUD_INFO_ROW_HEIGHT: i32 = 80;
/// 視界固定時の情報欄のバッジ行間の余白 [px]。
const HUD_INFO_ROW_GAP: i32 = 10;
/// 視界固定時の情報欄の各セクション間の余白 [px]。
const HUD_INFO_SECTION_GAP: i32 = 14;
/// 視界固定時の情報欄に表示する画像の横幅 [px]。
pub(super) const HUD_INFO_IMAGE_WIDTH: i32 = 472;
/// 視界固定時の情報欄に表示する画像の最小高さ [px]。
pub(super) const HUD_INFO_IMAGE_MIN_HEIGHT: i32 = 220;
/// 視界固定時の情報欄に表示する画像の最大高さ [px]。
pub(super) const HUD_INFO_IMAGE_MAX_HEIGHT: i32 = 360;
/// 視界固定時の情報欄に表示するフッター補足行の高さ [px]。
const HUD_INFO_FOOTER_HEIGHT: i32 = 34;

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

/// 視界固定時の情報欄に埋め込む画像枠の高さ [px]（アスペクト比から `220..=360` へ制限）。
fn hud_info_image_height(spec: &PanelSpec) -> i32 {
    let Some(image) = spec.image.as_ref().filter(|img| img.is_valid()) else {
        return 0;
    };
    let scaled = (HUD_INFO_IMAGE_WIDTH as f32 * image.height as f32 / image.width as f32).round();
    if !scaled.is_finite() {
        return HUD_INFO_IMAGE_MIN_HEIGHT;
    }
    (scaled as i32).clamp(HUD_INFO_IMAGE_MIN_HEIGHT, HUD_INFO_IMAGE_MAX_HEIGHT)
}

/// 視界固定時の情報欄に表示するフッター補足文字列を返す。
fn hud_info_footer_text(spec: &PanelSpec) -> Option<&str> {
    spec.footer_note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// 視界固定時の情報欄画像の高さ [px] を返す。
pub fn hud_info_height(spec: &PanelSpec) -> u32 {
    let rows = spec.badges.len().min(HUD_MAX_BADGES).div_ceil(2) as i32;
    let badges_h = if rows > 0 {
        HUD_INFO_SECTION_GAP + rows * HUD_INFO_ROW_HEIGHT + (rows - 1) * HUD_INFO_ROW_GAP
    } else {
        0
    };
    let img_h = hud_info_image_height(spec);
    let image_section_h = if img_h > 0 {
        HUD_INFO_SECTION_GAP + img_h
    } else {
        0
    };
    let footer_section_h = if hud_info_footer_text(spec).is_some() {
        HUD_INFO_SECTION_GAP + HUD_INFO_FOOTER_HEIGHT
    } else {
        0
    };
    (HUD_INFO_PAD * 2
        + hud_info_header_height(spec)
        + badges_h
        + image_section_h
        + footer_section_h) as u32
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

impl PanelRenderer {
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

    /// 視界固定時の情報欄（タイトル・サブタイトル・ステータスバッジ・画像・フッター）を描画する。
    ///
    /// 画像の高さはバッジ・画像・フッターの有無に合わせて決まり（横幅は [`HUD_WIDTH`]）、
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

        let mut cursor_y = pad + header_h;
        if count > 0 {
            cursor_y += HUD_INFO_SECTION_GAP;
            let col_w = (width - pad * 2 - 10) / 2;
            for (i, badge) in spec.badges.iter().take(count).enumerate() {
                let col = (i % 2) as i32;
                let row = (i / 2) as i32;
                let x = pad + col * (col_w + 10);
                let y = cursor_y + row * (row_h + row_gap);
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
            let rows = count.div_ceil(2) as i32;
            cursor_y += rows * row_h + (rows - 1) * row_gap;
        }

        if let Some(image) = spec.image.as_ref().filter(|img| img.is_valid()) {
            let img_h = hud_info_image_height(spec);
            if img_h > 0 {
                cursor_y += HUD_INFO_SECTION_GAP;
                let border_col = ColorRgba::rgba(accent.r, accent.g, accent.b, 170);
                self.draw_panel_image_slot(
                    &mut canvas,
                    image,
                    pad,
                    cursor_y,
                    HUD_INFO_IMAGE_WIDTH,
                    img_h,
                    14,
                    border_col,
                    18.0,
                );
                cursor_y += img_h;
            }
        }

        if let Some(footer) = hud_info_footer_text(spec) {
            cursor_y += HUD_INFO_SECTION_GAP;
            canvas.fill_rounded_rect(
                pad,
                cursor_y,
                HUD_INFO_IMAGE_WIDTH,
                HUD_INFO_FOOTER_HEIGHT,
                10,
                ColorRgba::rgba(24, 34, 52, 220),
            );
            self.draw_text(
                &mut canvas,
                footer,
                pad + 12,
                cursor_y + 8,
                17.0,
                (HUD_INFO_IMAGE_WIDTH - 24) as f32,
                ColorRgba::rgb(226, 232, 240),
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
    /// ボタン群が空（ターゲット 0 件）かつ情報欄がある場合は情報欄単体を返す。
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
        if buttons.targets.is_empty() {
            return RenderedPanel {
                width: info.width,
                height: info.height,
                rgba: info.rgba.clone(),
                targets: Vec::new(),
            };
        }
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
}
