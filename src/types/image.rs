//! パネル内ラスタ画像スロット（[`PanelImage`]）定義と PNG デコード検証。

use std::io::Cursor;

use serde::{Deserialize, Serialize};

use crate::error::OverlayError;

/// パネル内ラスタ画像の各辺最大寸法 [px]。
pub const MAX_PANEL_IMAGE_DIM: u32 = 1024;

/// Raw RGBA フレームの先頭寸法ヘッダ長（`width: u32 LE`, `height: u32 LE`）。
pub const MINIMAP_RAW_HEADER_BYTES: usize = 8;

/// PNG デコーダの最大読み込みバイト上限（展開前バッファ保護）。
const MAX_PNG_DECODE_BYTES: usize = 16 * 1024 * 1024;

/// パネル内に埋め込む RGBA8888 ラスタ画像。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelImage {
    /// 画像横幅 [px]（`1..=1024`）。
    pub width: u32,
    /// 画像縦幅 [px]（`1..=1024`）。
    pub height: u32,
    /// RGBA8888 ピクセル列（`width * height * 4` バイト）。
    pub rgba: Vec<u8>,
    /// 画像上部に重ねる短いキャプション（次案内など、任意）。
    #[serde(default)]
    pub caption: Option<String>,
}

impl PanelImage {
    /// 各辺の最大許可寸法 [px]。
    pub const MAX_DIMENSION: u32 = MAX_PANEL_IMAGE_DIM;

    /// 先頭 8 バイト Little-Endian ヘッダ（`[width: u32, height: u32]`）+ RGBA8888 を検証・構築する。
    pub fn from_raw_le_frame(bytes: &[u8], caption: Option<String>) -> Result<Self, OverlayError> {
        if bytes.len() < MINIMAP_RAW_HEADER_BYTES {
            return Err(OverlayError::Render(format!(
                "Raw RGBA フレームが短すぎます (actual={}, min={MINIMAP_RAW_HEADER_BYTES})",
                bytes.len()
            )));
        }

        let width = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let height = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        validate_dimensions(width, height)?;

        let expected_len = expected_rgba_len(width, height)?;
        let payload = &bytes[MINIMAP_RAW_HEADER_BYTES..];
        if payload.len() != expected_len {
            return Err(OverlayError::Render(format!(
                "Raw RGBA バイト長が寸法と一致しません (actual={}, expected={expected_len})",
                payload.len()
            )));
        }

        Ok(Self {
            width,
            height,
            rgba: payload.to_vec(),
            caption,
        })
    }

    /// PNG バイト列を検証・デコードし、RGBA8888 の [`PanelImage`] を生成する。
    ///
    /// RGB / RGBA / Indexed / Grayscale / GrayscaleAlpha（1〜16bit）を
    /// 8bit RGBA8888 へ正規化し、寸法（`1..=1024`）とバッファ長を検証する。
    pub fn from_png_bytes(png_bytes: &[u8], caption: Option<String>) -> Result<Self, OverlayError> {
        if png_bytes.is_empty() {
            return Err(OverlayError::Render("PNG データが空です".to_string()));
        }

        let limits = png::Limits {
            bytes: MAX_PNG_DECODE_BYTES,
        };
        let mut decoder = png::Decoder::new_with_limits(Cursor::new(png_bytes), limits);
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);

        let mut reader = decoder
            .read_info()
            .map_err(|e| OverlayError::Render(format!("PNG ヘッダ読み込み失敗: {e}")))?;

        let header = reader.info();
        validate_dimensions(header.width, header.height)?;

        let out_buf_size = reader.output_buffer_size();
        let max_expected_buf = (MAX_PANEL_IMAGE_DIM as usize) * (MAX_PANEL_IMAGE_DIM as usize) * 4;
        if out_buf_size == 0 || out_buf_size > max_expected_buf {
            return Err(OverlayError::Render(format!(
                "PNG 展開バッファサイズが不正です: {out_buf_size} バイト"
            )));
        }

        let mut buf = vec![0_u8; out_buf_size];
        let output_info = reader
            .next_frame(&mut buf)
            .map_err(|e| OverlayError::Render(format!("PNG デコード失敗: {e}")))?;

        validate_dimensions(output_info.width, output_info.height)?;
        if output_info.bit_depth != png::BitDepth::Eight {
            return Err(OverlayError::Render(format!(
                "非対応の PNG ビット深度です: {:?}",
                output_info.bit_depth
            )));
        }

        let raw_len = output_info.buffer_size();
        if raw_len > buf.len() {
            return Err(OverlayError::Render(
                "PNG 展開データ長がバッファ上限を超えています".to_string(),
            ));
        }
        let raw = &buf[..raw_len];
        let rgba = convert_to_rgba8(raw, output_info.color_type)?;

        let expected_len = expected_rgba_len(output_info.width, output_info.height)?;
        if rgba.len() != expected_len {
            return Err(OverlayError::Render(format!(
                "PNG 画素バッファ長が寸法と一致しません (actual={}, expected={expected_len})",
                rgba.len()
            )));
        }

        Ok(Self {
            width: output_info.width,
            height: output_info.height,
            rgba,
            caption,
        })
    }

    /// 寸法（`1..=1024`）と RGBA8888 バッファ長が整合しているかを返す。
    pub(crate) fn is_valid(&self) -> bool {
        if self.width == 0
            || self.height == 0
            || self.width > MAX_PANEL_IMAGE_DIM
            || self.height > MAX_PANEL_IMAGE_DIM
        {
            return false;
        }
        self.width
            .checked_mul(self.height)
            .and_then(|pixels| (pixels as usize).checked_mul(4))
            == Some(self.rgba.len())
    }
}

/// 画像寸法が `1..=1024` の範囲内にあるかを検証する。
fn validate_dimensions(width: u32, height: u32) -> Result<(), OverlayError> {
    if width == 0 || height == 0 || width > MAX_PANEL_IMAGE_DIM || height > MAX_PANEL_IMAGE_DIM {
        return Err(OverlayError::Render(format!(
            "画像寸法が許可範囲 (1..={MAX_PANEL_IMAGE_DIM}) 外です: {width}x{height}"
        )));
    }
    Ok(())
}

/// RGBA8888 バッファの期待バイト数を計算する。
fn expected_rgba_len(width: u32, height: u32) -> Result<usize, OverlayError> {
    width
        .checked_mul(height)
        .and_then(|pixels| (pixels as usize).checked_mul(4))
        .ok_or_else(|| OverlayError::Render("画像バッファ長がオーバーフローしました".to_string()))
}

/// 8bit 正規化済み PNG ピクセル列を RGBA8888 へ変換する。
fn convert_to_rgba8(raw: &[u8], color_type: png::ColorType) -> Result<Vec<u8>, OverlayError> {
    match color_type {
        png::ColorType::Rgba => {
            if !raw.len().is_multiple_of(4) {
                return Err(OverlayError::Render(
                    "RGBA PNG のバイト長が 4 の倍数ではありません".to_string(),
                ));
            }
            Ok(raw.to_vec())
        }
        png::ColorType::Rgb => {
            if !raw.len().is_multiple_of(3) {
                return Err(OverlayError::Render(
                    "RGB PNG のバイト長が 3 の倍数ではありません".to_string(),
                ));
            }
            let mut out = Vec::with_capacity((raw.len() / 3) * 4);
            for &[r, g, b] in raw.as_chunks::<3>().0 {
                out.extend_from_slice(&[r, g, b, 255]);
            }
            Ok(out)
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(raw.len() * 4);
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            Ok(out)
        }
        png::ColorType::GrayscaleAlpha => {
            if !raw.len().is_multiple_of(2) {
                return Err(OverlayError::Render(
                    "GrayscaleAlpha PNG のバイト長が 2 の倍数ではありません".to_string(),
                ));
            }
            let mut out = Vec::with_capacity((raw.len() / 2) * 4);
            for &[g, a] in raw.as_chunks::<2>().0 {
                out.extend_from_slice(&[g, g, g, a]);
            }
            Ok(out)
        }
        png::ColorType::Indexed => Err(OverlayError::Render(
            "Indexed PNG の展開に失敗しました".to_string(),
        )),
    }
}
