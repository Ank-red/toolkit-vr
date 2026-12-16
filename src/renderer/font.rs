//! フォント読み込み・WOFF2/WOFF1 展開・テキスト省略および文字描画ヘルパー。

use std::fs;
use std::path::{Path, PathBuf};

use fontdue::{Font, FontSettings};

use super::canvas::Canvas;
use crate::types::ColorRgba;

/// 同梱フォント（WOFF2 優先）または OS フォントを読み込む。
pub(super) fn load_default_font() -> Option<Font> {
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
pub(super) fn load_font_file(path: &Path) -> Option<Font> {
    if !path.is_file() {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    decode_and_parse_font(&bytes)
}

/// WOFF2 / WOFF1 / TTF / OTF / TTC の生バイト列を `fontdue::Font` へ変換する。
pub(super) fn decode_and_parse_font(raw: &[u8]) -> Option<Font> {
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
pub(super) fn truncate_text_with_ellipsis<F>(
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
pub(super) fn draw_text_fontdue(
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
pub(super) fn draw_text_fallback_ascii(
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
