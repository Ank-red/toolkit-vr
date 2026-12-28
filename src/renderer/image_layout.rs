//! パネル内画像スロットおよび手首モード画像付きコンパクトレイアウト描画。

use super::canvas::Canvas;
use super::{
    BOTTOM_BAR_Y, BUTTON_BOTTOM_MARGIN, PanelRenderer, RenderContext, badge_tone_color,
    rect_to_target,
};
use crate::gesture::TouchTarget;
use crate::types::{ColorRgba, OverlayButton, PanelImage};

/// 画像キャプション帯の高さ [px]。
pub(super) const IMAGE_CAPTION_HEIGHT: i32 = 34;
/// 画像キャプション帯の背景色（半透明濃紺）。
const IMAGE_CAPTION_BG: ColorRgba = ColorRgba::rgba(11, 18, 32, 212);
/// 手首モード（画像＋ボタンあり）のミニマップ高さ [px]。
pub(super) const WRIST_COMPACT_MAP_HEIGHT: i32 = 164;
/// 手首モード（画像あり）のミニマップ下余白 [px]。
const WRIST_MAP_BOTTOM_GAP: i32 = 10;
/// 手首モード（画像あり）のヘッダー高さ [px]。
pub(super) const WRIST_COMPACT_HEADER_HEIGHT: i32 = 52;
/// 2 列ボタン時の各ボタン幅 [px]。
pub(super) const GRID_BUTTON_WIDTH: i32 = 226;
/// 2 列ボタン時の列間余白 [px]。
pub(super) const GRID_BUTTON_COL_GAP: i32 = 12;

impl PanelRenderer {
    /// 画像スロット（角丸・アスペクト比維持・キャプション帯・1px 枠線）を描画する。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_panel_image_slot(
        &self,
        canvas: &mut Canvas,
        image: &PanelImage,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        border_color: ColorRgba,
        caption_px: f32,
    ) {
        if w <= 0 || h <= 0 || !image.is_valid() {
            return;
        }
        canvas.draw_panel_image(image, x, y, w, h, radius, border_color);

        if let Some(caption) = image
            .caption
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let band_h = IMAGE_CAPTION_HEIGHT.min(h);
            canvas.fill_top_band_rounded(x, y, w, h, radius, band_h, IMAGE_CAPTION_BG);
            let text_y = y + ((band_h - caption_px.round() as i32) / 2).max(2);
            self.draw_text(
                canvas,
                caption,
                x + 12,
                text_y,
                caption_px,
                (w - 24).max(16) as f32,
                ColorRgba::rgb(248, 250, 252),
            );
            // キャプション帯と上部角の継ぎ目を整えるため 1px 枠線を上描きする
            let clamped_r = radius.min(w / 2).min(h / 2).max(0);
            canvas.stroke_rounded_rect(x, y, w, h, clamped_r, 1, border_color);
        }
    }

    /// 手首モード（画像あり）の本体レイアウト（ヘッダー・バッジ・ミニマップ・ボタン群）を描画する。
    pub(super) fn render_wrist_with_image(
        &self,
        canvas: &mut Canvas,
        ctx: &RenderContext<'_>,
        accent: ColorRgba,
        image: &PanelImage,
        start_y: i32,
        targets: &mut Vec<TouchTarget>,
    ) {
        let mut cursor_y = start_y;

        // コンパクトヘッダー（52px）
        self.draw_compact_header(canvas, ctx, accent, cursor_y);
        cursor_y += WRIST_COMPACT_HEADER_HEIGHT;

        // 区切り線
        canvas.fill_rect(24, cursor_y, 464, 1, ColorRgba::rgba(148, 163, 184, 55));
        cursor_y += 7;

        // コンパクトバッジ（存在時のみ、1 行あたり 44px）
        if !ctx.spec.badges.is_empty() {
            let rows = self.draw_compact_badges(canvas, ctx, cursor_y);
            cursor_y += rows * 44;
        }

        let border_col = ColorRgba::rgba(accent.r, accent.g, accent.b, 160);
        let bottom_limit = BOTTOM_BAR_Y - BUTTON_BOTTOM_MARGIN;

        if ctx.spec.buttons.is_empty() {
            // ボタンなし構成: 残り領域全体を使った大型ミニマップ枠
            let map_h = (bottom_limit - cursor_y).max(0);
            self.draw_panel_image_slot(
                canvas, image, 24, cursor_y, 464, map_h, 14, border_col, 16.0,
            );
            return;
        }

        // ボタン併用構成: 464x164px ミニマップ + 残り領域にボタン（3件以上は 2 列グリッド最大 2x2）
        let map_h = WRIST_COMPACT_MAP_HEIGHT.min((bottom_limit - cursor_y).max(0));
        self.draw_panel_image_slot(
            canvas, image, 24, cursor_y, 464, map_h, 12, border_col, 15.0,
        );
        cursor_y += map_h + WRIST_MAP_BOTTOM_GAP;

        let available_h = (bottom_limit - cursor_y).max(0);
        if ctx.spec.buttons.len() >= 3 {
            self.draw_buttons_grid_2col(canvas, ctx, accent, cursor_y, available_h, targets);
        } else {
            self.draw_buttons(canvas, ctx, accent, cursor_y, available_h, targets);
        }
    }

    /// コンパクトヘッダー（高さ `52px`）を描画する。
    fn draw_compact_header(
        &self,
        canvas: &mut Canvas,
        ctx: &RenderContext<'_>,
        accent: ColorRgba,
        y: i32,
    ) {
        canvas.fill_rounded_rect(24, y + 2, 6, 44, 3, accent);
        let max_title_w = if ctx.external_conflicts.is_empty() {
            448.0
        } else {
            330.0
        };
        self.draw_text(
            canvas,
            &ctx.spec.title,
            40,
            y + 2,
            21.0,
            max_title_w,
            ColorRgba::rgb(248, 250, 252),
        );
        self.draw_text(
            canvas,
            &ctx.spec.subtitle,
            40,
            y + 28,
            14.0,
            max_title_w,
            ColorRgba::rgb(148, 163, 184),
        );

        if !ctx.external_conflicts.is_empty() {
            canvas.fill_rounded_rect(382, y + 8, 106, 28, 14, ColorRgba::rgba(180, 83, 9, 220));
            self.draw_text(
                canvas,
                "外部競合",
                398,
                y + 14,
                13.0,
                84.0,
                ColorRgba::rgb(254, 243, 199),
            );
        }
    }

    /// コンパクトバッジ（1 行 `38px` + 行間 `6px` = `44px`）を 2 列で描画し、消費行数を返す。
    fn draw_compact_badges(
        &self,
        canvas: &mut Canvas,
        ctx: &RenderContext<'_>,
        start_y: i32,
    ) -> i32 {
        let count = ctx.spec.badges.len().min(6);
        let col_w = 228;
        let row_h = 38;
        let gap = 6;
        let col_gap = 8;

        for (i, badge) in ctx.spec.badges.iter().take(count).enumerate() {
            let col = (i % 2) as i32;
            let row = (i / 2) as i32;
            let x = 24 + col * (col_w + col_gap);
            let y = start_y + row * (row_h + gap);

            canvas.fill_rounded_rect(x, y, col_w, row_h, 8, ColorRgba::rgba(24, 34, 52, 225));
            canvas.stroke_rounded_rect(x, y, col_w, row_h, 8, 1, ColorRgba::rgba(71, 85, 105, 140));

            let dot_col = badge_tone_color(badge.tone);
            canvas.fill_circle(x + 12, y + 12, 3, dot_col);
            self.draw_text(
                canvas,
                &badge.label,
                x + 21,
                y + 4,
                12.0,
                (col_w - 29) as f32,
                ColorRgba::rgb(148, 163, 184),
            );
            self.draw_text(
                canvas,
                &badge.value,
                x + 12,
                y + 19,
                15.0,
                (col_w - 20) as f32,
                ColorRgba::rgb(241, 245, 249),
            );
        }

        count.div_ceil(2) as i32
    }

    /// 3 件以上のボタンを 2 列グリッド（最大 2x2、幅 `226px`・隙間 `12px`）で描画する。
    fn draw_buttons_grid_2col(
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
        let count = buttons.len().min(4);
        let rows = count.div_ceil(2) as i32;
        let gaps = rows - 1;
        let row_gap = choose_button_gap(available_h, rows, gaps);
        let btn_h = ((available_h - row_gap * gaps) / rows).min(82);
        if btn_h <= 0 {
            return;
        }

        for (i, btn) in buttons.iter().take(count).enumerate() {
            let col = (i % 2) as i32;
            let row = (i / 2) as i32;
            let x = 24 + col * (GRID_BUTTON_WIDTH + GRID_BUTTON_COL_GAP);
            let y = start_y + row * (btn_h + row_gap);
            let is_hovered = btn.enabled && ctx.hovered_id == Some(btn.id.as_str());
            self.draw_compact_button_card(canvas, btn, accent, x, y, btn_h, is_hovered);
            targets.push(rect_to_target(
                btn.id.clone(),
                x,
                y,
                GRID_BUTTON_WIDTH,
                btn_h,
                btn.enabled,
            ));
        }
    }

    /// 2 列グリッド用のコンパクトボタン 1 個を描画する。
    #[allow(clippy::too_many_arguments)]
    fn draw_compact_button_card(
        &self,
        canvas: &mut Canvas,
        btn: &OverlayButton,
        accent: ColorRgba,
        x: i32,
        y: i32,
        btn_h: i32,
        is_hovered: bool,
    ) {
        let radius = if btn_h >= 48 {
            12
        } else {
            (btn_h / 4).clamp(6, 12)
        };
        let dot_r = 5;
        let (bg, border_w, border, indicator_col, text_col) =
            super::button_card_palette(btn, accent, is_hovered);

        canvas.fill_rounded_rect(x, y, GRID_BUTTON_WIDTH, btn_h, radius, bg);
        canvas.stroke_rounded_rect(x, y, GRID_BUTTON_WIDTH, btn_h, radius, border_w, border);
        canvas.fill_circle(x + 15, y + btn_h / 2, dot_r, indicator_col);

        let text_x = x + 27;
        let text_w = (GRID_BUTTON_WIDTH - 36) as f32;
        if let Some(sub) = btn.sub_label.as_deref()
            && btn_h >= 38
        {
            let (label_px, sub_px, line_gap, block_h) = if btn_h >= 58 {
                (17.0, 12.0, 21, 36)
            } else {
                (14.0, 11.0, 16, 28)
            };
            let top_pad = ((btn_h - block_h) / 2).max(3);
            self.draw_text(
                canvas,
                &btn.label,
                text_x,
                y + top_pad,
                label_px,
                text_w,
                text_col,
            );
            self.draw_text(
                canvas,
                sub,
                text_x,
                y + top_pad + line_gap,
                sub_px,
                text_w,
                ColorRgba::rgba(226, 232, 240, 210),
            );
        } else {
            let label_px = if btn_h >= 54 {
                18.0
            } else {
                (btn_h as f32 * 0.36).clamp(12.0, 17.0)
            };
            let top_pad = ((btn_h - label_px.round() as i32) / 2).max(3);
            self.draw_text(
                canvas,
                &btn.label,
                text_x,
                y + top_pad,
                label_px,
                text_w,
                text_col,
            );
        }
    }
}

/// パネル配置・共存ピア数・ボタン有無・バッジ件数に応じたミニマップ推奨描画サイズ `(width, height)` [px] を返す。
pub const fn recommended_minimap_size_with_badges(
    placement: crate::types::PanelPlacement,
    peer_count: usize,
    has_buttons: bool,
    badge_count: usize,
) -> (u32, u32) {
    match placement {
        crate::types::PanelPlacement::HeadLocked => (472, 340),
        crate::types::PanelPlacement::Wrist if has_buttons => {
            (464, WRIST_COMPACT_MAP_HEIGHT as u32)
        }
        crate::types::PanelPlacement::Wrist => {
            let base_h: u32 = if peer_count >= 2 { 417 } else { 471 };
            let clamped_badges = if badge_count > 4 { 4 } else { badge_count };
            let badge_rows = clamped_badges.div_ceil(2) as u32;
            let adjusted_h = base_h.saturating_sub(badge_rows * 44);
            (464, if adjusted_h < 96 { 96 } else { adjusted_h })
        }
    }
}

/// パネル配置・共存ピア数・ボタン有無に応じたミニマップ推奨描画サイズ `(width, height)` [px] を返す。
pub const fn recommended_minimap_size(
    placement: crate::types::PanelPlacement,
    peer_count: usize,
    has_buttons: bool,
) -> (u32, u32) {
    recommended_minimap_size_with_badges(placement, peer_count, has_buttons, 0)
}

/// 利用可能縦幅と行数から安全なボタン行間余白 [px] を算出する。
pub(super) fn choose_button_gap(available_h: i32, rows: i32, gaps: i32) -> i32 {
    if gaps <= 0 || rows <= 0 {
        return 0;
    }
    let mut gap = 10;
    for (candidate_gap, min_btn_h) in [(10, 48), (6, 36), (4, 24), (2, 12), (0, 1)] {
        gap = candidate_gap;
        let h = (available_h - candidate_gap * gaps) / rows;
        if h >= min_btn_h {
            break;
        }
    }
    while gap > 0 && gap * gaps >= available_h {
        gap -= 1;
    }
    gap
}
