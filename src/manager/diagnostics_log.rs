//! 実機デバッグ診断ログ出力と安全検証・ローテーション保護。

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, Prefix};

use crate::error::OverlayError;
use crate::types::OverlayDiagnostics;

/// 診断ログファイルの単一ファイル上限サイズ（10MB）。
pub(super) const MAX_DIAGNOSTICS_LOG_BYTES: u64 = 10 * 1024 * 1024;
/// 診断ログローテーション時のヘッダ検証で先頭から読み取る最大バイト数。
const DIAGNOSTICS_HEADER_PROBE_BYTES: u64 = 512;

pub(super) fn append_diagnostics_log(
    raw_path: &str,
    diag: &OverlayDiagnostics,
) -> Result<(), OverlayError> {
    append_diagnostics_log_with_limit(raw_path, diag, MAX_DIAGNOSTICS_LOG_BYTES)
}

pub(super) fn append_diagnostics_log_with_limit(
    raw_path: &str,
    diag: &OverlayDiagnostics,
    max_bytes: u64,
) -> Result<(), OverlayError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if trimmed.contains('\0') {
        return Err(OverlayError::Manager(
            "診断ログパスに NUL 文字は使用できません".to_string(),
        ));
    }
    if is_unc_path(trimmed) {
        return Err(OverlayError::Manager(
            "診断ログパスに UNC ネットワークパスは使用できません".to_string(),
        ));
    }

    let path = Path::new(trimmed);
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(OverlayError::Manager(
            "診断ログパスに '..' を含めることはできません".to_string(),
        ));
    }

    let ext = path.extension().and_then(|e| e.to_str());
    let is_jsonl = ext.is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
    let is_log = ext.is_some_and(|e| e.eq_ignore_ascii_case("log"));
    if !is_jsonl && !is_log {
        return Err(OverlayError::Manager(
            "診断ログパスの拡張子は .log または .jsonl のみ許可されています".to_string(),
        ));
    }

    // 既存対象が存在する場合、シンボリックリンクおよび非通常ファイルを拒否する
    let existing_meta = match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(OverlayError::Manager(
                    "診断ログパスにシンボリックリンクは使用できません".to_string(),
                ));
            }
            if !meta.file_type().is_file() {
                return Err(OverlayError::Manager(
                    "診断ログパスは通常ファイルである必要があります".to_string(),
                ));
            }
            Some(meta)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(OverlayError::Io(e)),
    };

    if let Some(meta) = existing_meta
        && meta.len() >= max_bytes
    {
        // ローテーション／切り詰め前に先頭行を検査し、無関係ファイル破壊を完全防止する
        if !is_toolkit_vr_diagnostics_log_file(path, is_jsonl) {
            return Err(OverlayError::Manager(
                "既存のログファイルが toolkit-vr の診断ログ形式ではないためローテーションおよび書込をスキップしました".to_string(),
            ));
        }

        let backup = Path::new(&format!("{trimmed}.old")).to_path_buf();
        if let Ok(backup_meta) = fs::symlink_metadata(&backup)
            && backup_meta.file_type().is_symlink()
        {
            return Err(OverlayError::Manager(
                "診断ログのローテーション先（.old）がシンボリックリンクのため処理を中止しました"
                    .to_string(),
            ));
        }
        if fs::rename(path, &backup).is_err() {
            let _ = OpenOptions::new().write(true).truncate(true).open(path);
        }
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let line = if is_jsonl {
        serde_json::to_string(diag)?
    } else {
        format!("[{}] {}", diag.timestamp_unix_ms, diag.summary)
    };

    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")?;
    Ok(())
}

/// パス文字列が UNC パス（`\\` / `//` / `\\?\UNC\` 等）かどうかを判定する。
fn is_unc_path(trimmed: &str) -> bool {
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return true;
    }
    Path::new(trimmed).components().any(|c| {
        matches!(
            c,
            Component::Prefix(prefix)
                if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
        )
    })
}

/// 既存ファイルの先頭 1 行（先頭 512 バイト以内）が `toolkit-vr` の診断ログ形式か検証する。
fn is_toolkit_vr_diagnostics_log_file(path: &Path, is_jsonl: bool) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut buf = Vec::with_capacity(DIAGNOSTICS_HEADER_PROBE_BYTES as usize);
    if file
        .take(DIAGNOSTICS_HEADER_PROBE_BYTES)
        .read_to_end(&mut buf)
        .is_err()
    {
        return false;
    }
    let line_end = buf
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
        .unwrap_or(buf.len());
    let Ok(first_line) = std::str::from_utf8(&buf[..line_end]) else {
        return false;
    };
    is_toolkit_vr_diagnostics_header_line(first_line, is_jsonl)
}

fn is_toolkit_vr_diagnostics_header_line(first_line: &str, is_jsonl: bool) -> bool {
    let line = first_line.trim_start_matches('\u{feff}').trim();
    if line.is_empty() {
        return false;
    }
    if looks_like_toolkit_vr_jsonl(line) {
        return true;
    }
    !is_jsonl && looks_like_toolkit_vr_text_log(line)
}

fn looks_like_toolkit_vr_jsonl(line: &str) -> bool {
    if !line.starts_with('{') {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    let has_timestamp = lower.contains("\"timestamp");
    let has_diag_key = lower.contains("\"diagnostics")
        || lower.contains("pose\"")
        || lower.contains("\"pose")
        || lower.contains("\"steamvrconnected\"")
        || lower.contains("\"effectivemountpreset\"")
        || lower.contains("\"configuredmountpreset\"")
        || lower.contains("\"watchdistancem\"")
        || lower.contains("\"autoevaded\"");
    has_timestamp && has_diag_key
}

fn looks_like_toolkit_vr_text_log(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('[') else {
        return false;
    };
    let Some((ts, body)) = rest.split_once("] ") else {
        return false;
    };
    !ts.is_empty()
        && ts.bytes().all(|b| b.is_ascii_digit())
        && body.contains("conn=")
        && body.contains("mount=")
}
