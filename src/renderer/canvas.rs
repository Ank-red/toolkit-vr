//! 軽量 2D RGBA ソフトウェアキャンバス。

use super::RenderedPanel;
use crate::types::ColorRgba;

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
                self.pixels[idx] = (self.pixels[idx] as f32 * f).round().clamp(0.0, 255.0) as u8;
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
