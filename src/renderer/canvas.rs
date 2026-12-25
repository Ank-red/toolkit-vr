//! 軽量 2D RGBA ソフトウェアキャンバス。

use super::RenderedPanel;
use crate::types::{ColorRgba, PanelImage};

/// 画像スロットの余白領域背景色（`#0b1220`）。
pub(super) const IMAGE_BG_COLOR: ColorRgba = ColorRgba::rgb(11, 18, 32);

/// 軽量 2D RGBA ソフトウェアキャンバス。
pub(super) struct Canvas {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pixels: Vec<u8>,
}

impl Canvas {
    pub(super) fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
        }
    }

    pub(super) fn blend_pixel(&mut self, x: i32, y: i32, src: ColorRgba) {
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

        let sa = f32::from(src.a) / 255.0;
        let da = f32::from(self.pixels[idx + 3]) / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 1e-6 {
            return;
        }
        let blend_ch = |sc: u8, dc: u8| -> u8 {
            let val = (f32::from(sc) * sa + f32::from(dc) * da * (1.0 - sa)) / out_a;
            val.round().clamp(0.0, 255.0) as u8
        };
        self.pixels[idx] = blend_ch(src.r, self.pixels[idx]);
        self.pixels[idx + 1] = blend_ch(src.g, self.pixels[idx + 1]);
        self.pixels[idx + 2] = blend_ch(src.b, self.pixels[idx + 2]);
        self.pixels[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    /// 矩形範囲の画素の不透明度に `factor` (0.0..=1.0) を掛ける。
    pub(super) fn scale_alpha_rect(&mut self, x: i32, y: i32, w: i32, h: i32, factor: f32) {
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
                self.pixels[idx] =
                    (f32::from(self.pixels[idx]) * f).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    /// 別の画像を `(x, y)` を左上として上書きで貼り付ける（はみ出した部分は捨てる）。
    pub(super) fn blit(&mut self, src: &RenderedPanel, x: u32, y: u32) {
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

    pub(super) fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: ColorRgba) {
        for py in y..(y + h) {
            for px in x..(x + w) {
                self.blend_pixel(px, py, color);
            }
        }
    }

    pub(super) fn fill_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        r: i32,
        color: ColorRgba,
    ) {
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
    pub(super) fn stroke_rounded_rect(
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

    pub(super) fn fill_circle(&mut self, cx: i32, cy: i32, radius: i32, color: ColorRgba) {
        let r2 = radius * radius;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy <= r2 {
                    self.blend_pixel(cx.saturating_add(dx), cy.saturating_add(dy), color);
                }
            }
        }
    }

    pub(super) fn stroke_circle(
        &mut self,
        cx: i32,
        cy: i32,
        radius: i32,
        thickness: i32,
        color: ColorRgba,
    ) {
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

    /// 角丸クリップ・背景 `#0b1220`・アスペクト比維持補間・1px 枠線付きでパネル画像を描画する。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_panel_image(
        &mut self,
        img: &PanelImage,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        border_color: ColorRgba,
    ) {
        if w <= 0 || h <= 0 || !img.is_valid() {
            return;
        }
        let clamped_r = radius.min(w / 2).min(h / 2).max(0);
        self.fill_rounded_rect(x, y, w, h, clamped_r, IMAGE_BG_COLOR);

        let src_w = img.width as f32;
        let src_h = img.height as f32;
        let scale = (w as f32 / src_w).min(h as f32 / src_h);
        let draw_w = ((src_w * scale).round() as i32).clamp(1, w);
        let draw_h = ((src_h * scale).round() as i32).clamp(1, h);
        let draw_x = x + (w - draw_w) / 2;
        let draw_y = y + (h - draw_h) / 2;

        let step_x = src_w / draw_w as f32;
        let step_y = src_h / draw_h as f32;
        let use_box_filter = step_x > 1.05 || step_y > 1.05;

        for dy in 0..draw_h {
            let py = draw_y + dy;
            let ly = py - y;
            for dx in 0..draw_w {
                let px = draw_x + dx;
                let lx = px - x;
                if !inside_rounded_rect(lx, ly, w, h, clamped_r) {
                    continue;
                }
                let sample = if use_box_filter {
                    sample_box_area(
                        img,
                        dx as f32 * step_x,
                        dy as f32 * step_y,
                        (dx + 1) as f32 * step_x,
                        (dy + 1) as f32 * step_y,
                    )
                } else {
                    sample_bilinear(
                        img,
                        (dx as f32 + 0.5) * step_x - 0.5,
                        (dy as f32 + 0.5) * step_y - 0.5,
                    )
                };
                self.blend_pixel(px, py, sample);
            }
        }

        self.stroke_rounded_rect(x, y, w, h, clamped_r, 1, border_color);
    }

    /// 角丸矩形の上部帯だけを角丸クリップ付きで塗りつぶす（画像キャプション背景用）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn fill_top_band_rounded(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        band_h: i32,
        color: ColorRgba,
    ) {
        if w <= 0 || h <= 0 || band_h <= 0 {
            return;
        }
        let clamped_r = radius.min(w / 2).min(h / 2).max(0);
        let draw_band_h = band_h.min(h);
        for ly in 0..draw_band_h {
            for lx in 0..w {
                if inside_rounded_rect(lx, ly, w, h, clamped_r) {
                    self.blend_pixel(x + lx, y + ly, color);
                }
            }
        }
    }
}

/// 乗算済みアルファ重み付きで RGBA8888 画素を取得する。
fn fetch_pixel(img: &PanelImage, sx: i32, sy: i32) -> (f32, f32, f32, f32) {
    let cx = sx.clamp(0, img.width as i32 - 1) as u32;
    let cy = sy.clamp(0, img.height as i32 - 1) as u32;
    let idx = ((cy * img.width + cx) * 4) as usize;
    let a = f32::from(img.rgba[idx + 3]) / 255.0;
    (
        f32::from(img.rgba[idx]) * a,
        f32::from(img.rgba[idx + 1]) * a,
        f32::from(img.rgba[idx + 2]) * a,
        a,
    )
}

/// 乗算済みアルファ色合計を `ColorRgba` へ戻す。
fn unpremultiply(r: f32, g: f32, b: f32, a: f32, weight_sum: f32) -> ColorRgba {
    if weight_sum <= 1e-6 {
        return ColorRgba::rgba(0, 0, 0, 0);
    }
    let out_a = (a / weight_sum).clamp(0.0, 1.0);
    if out_a <= 1e-6 {
        return ColorRgba::rgba(0, 0, 0, 0);
    }
    let inv_a = 1.0 / a;
    ColorRgba::rgba(
        (r * inv_a).round().clamp(0.0, 255.0) as u8,
        (g * inv_a).round().clamp(0.0, 255.0) as u8,
        (b * inv_a).round().clamp(0.0, 255.0) as u8,
        (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// 縮小時のエリア（ボックス）平均サンプリング。
fn sample_box_area(img: &PanelImage, sx0: f32, sy0: f32, sx1: f32, sy1: f32) -> ColorRgba {
    let max_x = img.width as i32 - 1;
    let max_y = img.height as i32 - 1;
    let ix0 = (sx0.floor() as i32).clamp(0, max_x);
    let iy0 = (sy0.floor() as i32).clamp(0, max_y);
    let ix1 = ((sx1.ceil() as i32) - 1).clamp(ix0, max_x);
    let iy1 = ((sy1.ceil() as i32) - 1).clamp(iy0, max_y);

    let (mut sr, mut sg, mut sb, mut sa, mut sw) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    for iy in iy0..=iy1 {
        let oy = (sy1.min((iy + 1) as f32) - sy0.max(iy as f32)).max(0.0);
        if oy <= 0.0 {
            continue;
        }
        for ix in ix0..=ix1 {
            let ox = (sx1.min((ix + 1) as f32) - sx0.max(ix as f32)).max(0.0);
            let w = ox * oy;
            if w <= 0.0 {
                continue;
            }
            let (pr, pg, pb, pa) = fetch_pixel(img, ix, iy);
            sr += pr * w;
            sg += pg * w;
            sb += pb * w;
            sa += pa * w;
            sw += w;
        }
    }
    unpremultiply(sr, sg, sb, sa, sw)
}

/// 等倍・拡大時のバイリニア補間サンプリング。
fn sample_bilinear(img: &PanelImage, sx: f32, sy: f32) -> ColorRgba {
    let x0 = sx.floor() as i32;
    let y0 = sy.floor() as i32;
    let fx = sx - x0 as f32;
    let fy = sy - y0 as f32;
    let weights = [
        (0, 0, (1.0 - fx) * (1.0 - fy)),
        (1, 0, fx * (1.0 - fy)),
        (0, 1, (1.0 - fx) * fy),
        (1, 1, fx * fy),
    ];
    let (mut sr, mut sg, mut sb, mut sa) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    for (ox, oy, w) in weights {
        let (pr, pg, pb, pa) = fetch_pixel(img, x0 + ox, y0 + oy);
        sr += pr * w;
        sg += pg * w;
        sb += pb * w;
        sa += pa * w;
    }
    unpremultiply(sr, sg, sb, sa, 1.0)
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
