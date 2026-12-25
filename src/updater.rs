//! Tauri 自動更新向けの純粋 Rust 共通検証・進捗・署名鍵選択基盤。
//!
//! 公開デスクトップアプリ（Driver / Explorer / Navigator）間で重複していた
//! エンドポイント URL 検証、期待バージョン照合、二重実行防止ロック、
//! ダウンロード進捗スロットリング、および minisign 公開鍵選択ロジックを集約する。

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// ANKRED 共通 minisign 公開鍵（`ankred-tauri-updater.key.pub` / Key ID `FA5C594C87CC6045`）
pub const PRIMARY_COMMON_UPDATER_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEZBNUM1OTRDODdDQzYwNDUKUldSRllNeUhURmxjK3RFbHlRN1N6aitPZE5nR3YrQkpNZkptNjh4QnpDYmRjS291TTJvNzJkbnQK";

/// 更新取得先として許可する GitHub ホスト名
const ALLOWED_GITHUB_HOST: &str = "github.com";

/// 全体サイズ不明時に進捗イベントを送出する既定バイト間隔（256 KiB）
pub const DEFAULT_UNKNOWN_TOTAL_INTERVAL_BYTES: u64 = 256 * 1024;

static GLOBAL_INSTALL_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// 更新適用の多重実行を防ぐ排他ロック
pub struct InstallLock {
    in_progress: AtomicBool,
}

impl InstallLock {
    /// 未ロック状態の新しい `InstallLock` を生成する
    pub const fn new() -> Self {
        Self {
            in_progress: AtomicBool::new(false),
        }
    }

    /// ロックを取得し、Drop 時に自動解放されるガードを返す
    pub fn acquire(&self) -> Result<InstallLockGuard<'_>, String> {
        if self
            .in_progress
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("現在アップデートのダウンロード・適用を実行中です".to_string());
        }
        Ok(InstallLockGuard {
            flag: &self.in_progress,
        })
    }
}

impl Default for InstallLock {
    fn default() -> Self {
        Self::new()
    }
}

/// `InstallLock` 取得成功を表す RAII ガード（スコープ終了時に自動解放）
pub struct InstallLockGuard<'a> {
    flag: &'a AtomicBool,
}

impl Drop for InstallLockGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
    }
}

/// プロセス共通の自動更新排他ロックを取得する
pub fn acquire_global_install_lock() -> Result<InstallLockGuard<'static>, String> {
    if GLOBAL_INSTALL_IN_PROGRESS
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("現在アップデートのダウンロード・適用を実行中です".to_string());
    }
    Ok(InstallLockGuard {
        flag: &GLOBAL_INSTALL_IN_PROGRESS,
    })
}

/// 自動更新チェックの結果情報
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckInfo {
    /// 更新が利用可能かどうか
    pub available: bool,
    /// 現在のアプリバージョン
    pub current_version: String,
    /// 検出された新バージョン文字列
    pub version: Option<String>,
    /// リリースノート本文
    pub body: Option<String>,
    /// リリース公開日時
    pub date: Option<String>,
}

/// 自動更新ダウンロード進捗イベントのペイロード
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressEvent {
    /// ダウンロード済みバイト数
    pub downloaded_bytes: u64,
    /// 全体バイト数（不明時は `None`）
    pub total_bytes: Option<u64>,
    /// 進捗率（0〜100）
    pub percent: u8,
}

/// 自動更新インストール実行後のクライアント側制御情報
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInstallResult {
    /// Windows NSIS ではインストーラ側が終了・置換・再起動を制御するため `false`
    pub should_relaunch: bool,
}

/// ダウンロードチャンクから進捗イベント送出タイミングを判定するスレッドセーフ追跡器
pub struct UpdateProgressTracker {
    downloaded: AtomicU64,
    total_seen: AtomicU64,
    last_emitted_percent: AtomicU64,
    last_emitted_bytes: AtomicU64,
    unknown_total_interval_bytes: u64,
}

impl UpdateProgressTracker {
    /// 全体サイズ不明時の通知間隔（バイト単位）を指定して追跡器を生成する
    pub const fn new(unknown_total_interval_bytes: u64) -> Self {
        Self {
            downloaded: AtomicU64::new(0),
            total_seen: AtomicU64::new(0),
            last_emitted_percent: AtomicU64::new(u64::MAX),
            last_emitted_bytes: AtomicU64::new(0),
            unknown_total_interval_bytes,
        }
    }

    /// チャンク受信を記録し、通知すべきタイミングであれば進捗ペイロードを返す
    pub fn on_chunk(
        &self,
        chunk_len: usize,
        content_len: Option<u64>,
    ) -> Option<UpdateProgressEvent> {
        let current = self
            .downloaded
            .fetch_add(chunk_len as u64, Ordering::SeqCst)
            .saturating_add(chunk_len as u64);
        let valid_total = content_len.filter(|&t| t > 0);
        if let Some(total) = valid_total {
            self.total_seen.store(total, Ordering::SeqCst);
            let percent = (current.saturating_mul(100) / total).min(100);
            let prev = self.last_emitted_percent.swap(percent, Ordering::SeqCst);
            if prev == percent {
                return None;
            }
            return Some(UpdateProgressEvent {
                downloaded_bytes: current,
                total_bytes: Some(total),
                percent: percent as u8,
            });
        }

        let prev = self.last_emitted_bytes.load(Ordering::SeqCst);
        if prev == 0 || current.saturating_sub(prev) >= self.unknown_total_interval_bytes {
            self.last_emitted_bytes.store(current, Ordering::SeqCst);
            return Some(UpdateProgressEvent {
                downloaded_bytes: current,
                total_bytes: None,
                percent: 0,
            });
        }

        None
    }

    /// ダウンロード完了時の最終進捗ペイロード（100%）を生成する
    pub fn on_finish(&self) -> UpdateProgressEvent {
        let total = self.total_seen.load(Ordering::SeqCst);
        let final_bytes = self.downloaded.load(Ordering::SeqCst).max(total);
        UpdateProgressEvent {
            downloaded_bytes: final_bytes,
            total_bytes: (total > 0).then_some(total),
            percent: 100,
        }
    }
}

impl Default for UpdateProgressTracker {
    fn default() -> Self {
        Self::new(DEFAULT_UNKNOWN_TOTAL_INTERVAL_BYTES)
    }
}

/// 現在の OS でインストール完了後にフロントエンド側の `relaunch()` が必要かを返す
pub const fn should_relaunch_after_install() -> bool {
    !cfg!(target_os = "windows")
}

/// バージョン比較用に前後の空白および先頭 `v` / `V` を除去する
pub fn normalize_version_str(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

/// 承認済みバージョンと取得した更新バージョンが一致するか照合する
pub fn verify_expected_version(expected: &str, actual: &str) -> Result<(), String> {
    let norm_expected = normalize_version_str(expected);
    let norm_actual = normalize_version_str(actual);
    if norm_expected.is_empty() {
        return Err("適用対象バージョンの指定が空です".to_string());
    }
    if norm_expected != norm_actual {
        return Err(format!(
            "確認済みのバージョン (v{norm_expected}) と取得した更新バージョン (v{norm_actual}) が一致しません。再度更新を確認してください"
        ));
    }
    Ok(())
}

/// 不正な `%` エスケープを拒否しながら 1 パスのパーセントデコードを行う
pub fn decode_percent_strict(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("更新エンドポイント URL のエスケープが不正です".to_string());
            }
            let hi = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| "更新エンドポイント URL のエスケープが不正です".to_string())?;
            let lo = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| "更新エンドポイント URL のエスケープが不正です".to_string())?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out)
        .map_err(|_| "更新エンドポイント URL に不正な文字エンコーディングが含まれます".to_string())
}

fn contains_forbidden_path_tokens(raw: &str) -> bool {
    raw.contains("..") || raw.contains('\\') || raw.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// 指定エンドポイント URL を厳格検査し、対象リポジトリの GitHub Releases `latest.json` のみ許可する
///
/// `allowed_repo_slug` には `"Ank-red/machirun-navigator"` のような `"owner/repo"` 形式を指定する。
pub fn validate_github_release_update_url(
    endpoint: &str,
    allowed_repo_slug: &str,
) -> Result<String, String> {
    let slug = allowed_repo_slug
        .trim()
        .trim_matches('/')
        .to_ascii_lowercase();
    if slug.is_empty() || !slug.contains('/') || slug.split('/').count() != 2 {
        return Err("許可リポジトリ識別子の形式が不正です".to_string());
    }
    let expected_prefix = format!("/{slug}/releases/");

    let trimmed = endpoint.trim();
    if contains_forbidden_path_tokens(trimmed) {
        return Err(
            "更新エンドポイント URL に禁止された文字または相対参照が含まれています".to_string(),
        );
    }
    let decoded = decode_percent_strict(trimmed)?;
    if contains_forbidden_path_tokens(&decoded) {
        return Err(
            "更新エンドポイント URL に禁止されたエスケープ参照が含まれています".to_string(),
        );
    }

    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err("更新エンドポイントは HTTPS である必要があります".to_string());
    };

    if rest.contains('?') || rest.contains('#') {
        return Err(
            "更新エンドポイントに不要なクエリまたはフラグメントが含まれています".to_string(),
        );
    }

    let Some(path_start) = rest.find('/') else {
        return Err("更新エンドポイント URL のパスが不正です".to_string());
    };
    let authority = &rest[..path_start];
    let path = &rest[path_start..];

    if authority.contains('@')
        || authority.contains(':')
        || !authority.eq_ignore_ascii_case(ALLOWED_GITHUB_HOST)
    {
        return Err("許可されていない更新ホストが指定されました".to_string());
    }

    let lower_path = path.to_ascii_lowercase();
    if !lower_path.starts_with(&expected_prefix) || !lower_path.ends_with("/latest.json") {
        return Err(
            "公式リポジトリの latest.json 以外のエンドポイントは許可されていません".to_string(),
        );
    }

    Ok(trimmed.to_string())
}

fn decode_base64_value(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// 外部クレート非依存の厳格な標準 Base64 デコーダ（ASCII 空白のみ無視）
fn decode_base64_standard(input: &str) -> Result<Vec<u8>, String> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .collect();
    if cleaned.is_empty() || !cleaned.len().is_multiple_of(4) {
        return Err("Base64 データの長さが不正です".to_string());
    }

    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    let (chunks, _) = cleaned.as_chunks::<4>();
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_last = idx + 1 == chunks.len();
        let a = decode_base64_value(chunk[0])
            .ok_or_else(|| "Base64 データに不正な文字が含まれます".to_string())?;
        let b = decode_base64_value(chunk[1])
            .ok_or_else(|| "Base64 データに不正な文字が含まれます".to_string())?;

        match (chunk[2], chunk[3]) {
            (b'=', b'=') if is_last => {
                out.push((a << 2) | (b >> 4));
            }
            (c_byte, b'=') if is_last => {
                let c = decode_base64_value(c_byte)
                    .ok_or_else(|| "Base64 データに不正な文字が含まれます".to_string())?;
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
            }
            (c_byte, d_byte) => {
                let c = decode_base64_value(c_byte)
                    .ok_or_else(|| "Base64 データに不正な文字が含まれます".to_string())?;
                let d = decode_base64_value(d_byte)
                    .ok_or_else(|| "Base64 データに不正な文字が含まれます".to_string())?;
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
        }
    }

    Ok(out)
}

/// Base64 エンコードされた minisign 公開鍵または署名ボックスから 8 バイトの Key ID を抽出する
pub fn extract_minisign_key_id(encoded_box: &str) -> Result<[u8; 8], String> {
    let decoded_outer = decode_base64_standard(encoded_box.trim())
        .map_err(|_| "minisign データの Base64 デコードに失敗しました".to_string())?;
    let text = String::from_utf8(decoded_outer)
        .map_err(|_| "minisign データが有効な UTF-8 ではありません".to_string())?;
    let key_line = text
        .lines()
        .nth(1)
        .map(str::trim)
        .ok_or_else(|| "minisign データに署名・公開鍵本体行が存在しません".to_string())?;
    let decoded_body = decode_base64_standard(key_line)
        .map_err(|_| "minisign 本体行の Base64 デコードに失敗しました".to_string())?;

    if decoded_body.len() < 10 {
        return Err("minisign 本体データの長さが不足しています".to_string());
    }

    let algo = &decoded_body[0..2];
    if algo != b"Ed" && algo != b"ED" {
        return Err("未対応の minisign 署名アルゴリズムです".to_string());
    }

    let mut key_id = [0u8; 8];
    key_id.copy_from_slice(&decoded_body[2..10]);
    Ok(key_id)
}

/// 更新署名の Key ID に対応する信頼済み公開鍵を選択する（未知の鍵は Fail-Closed で遮断）
pub fn select_trusted_pubkey_for_signature<'a>(
    release_signature: &str,
    trusted_pubkeys: &[&'a str],
) -> Result<&'a str, String> {
    let sig_key_id = extract_minisign_key_id(release_signature)?;

    for pubkey in trusted_pubkeys {
        if let Ok(pub_key_id) = extract_minisign_key_id(pubkey)
            && pub_key_id == sig_key_id
        {
            return Ok(pubkey);
        }
    }

    Err("信頼されていない署名鍵で署名された更新パッケージのため遮断しました".to_string())
}

/// バックグラウンド停止後の更新インストール失敗メッセージを整形する
pub fn format_install_failure_error(err: impl std::fmt::Display) -> String {
    format!(
        "アップデートの適用に失敗しました（VR オーバーレイまたは OSC 共有受信を利用していた場合は再開してください）: {err}"
    )
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_UNKNOWN_TOTAL_INTERVAL_BYTES, InstallLock, PRIMARY_COMMON_UPDATER_PUBKEY,
        UpdateProgressTracker, acquire_global_install_lock, decode_percent_strict,
        extract_minisign_key_id, format_install_failure_error, normalize_version_str,
        select_trusted_pubkey_for_signature, should_relaunch_after_install,
        validate_github_release_update_url, verify_expected_version,
    };

    const LEGACY_DRIVER_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDVBNUI5N0EzQkZEMDMyNEMKUldSTU10Qy9vNWRiV3YzKzVyUjh2aTEwZFhSYmVKVWdycTFhWTlrUW11SkhDWHVVZG9zcHdjNk0K";

    #[test]
    fn relaunch_policy_and_version_verification() {
        assert_eq!(
            should_relaunch_after_install(),
            !cfg!(target_os = "windows")
        );
        assert_eq!(normalize_version_str(" v1.2.3 "), "1.2.3");
        assert!(verify_expected_version("v1.2.3", "1.2.3").is_ok());
        assert!(verify_expected_version("1.2.3-pre.1", "v1.2.3-pre.1").is_ok());
        assert!(verify_expected_version("1.2.3", "2.0.0").is_err());
        assert!(verify_expected_version("", "1.2.3").is_err());
    }

    #[test]
    fn url_validation_allows_official_and_blocks_attacks() {
        let slug = "Ank-red/machirun-navigator";
        assert!(
            validate_github_release_update_url(
                "https://github.com/Ank-red/machirun-navigator/releases/latest/download/latest.json",
                slug,
            )
            .is_ok()
        );
        assert!(
            validate_github_release_update_url(
                "https://github.com/Ank-red/machirun-navigator/releases/download/v1.0.0-pre.1/latest.json",
                slug,
            )
            .is_ok()
        );

        let rejected = [
            "http://github.com/Ank-red/machirun-navigator/releases/latest/download/latest.json",
            "https://github.com/Ank-red/machirun-driver/releases/latest/download/latest.json",
            "https://github.com/Ank-red/machirun-navigator/releases/../../../evil/repo/releases/latest/download/latest.json",
            "https://github.com/Ank-red/machirun-navigator/releases/%2e%2e/evil/latest.json",
            "https://github.com/Ank-red/machirun-navigator/releases/download/v1%5cfoo/latest.json",
            "https://github.com/Ank-red/machirun-navigator/releases/download/v1%ZZ/latest.json",
            "https://github.com:443/Ank-red/machirun-navigator/releases/latest/download/latest.json",
            "https://user@github.com/Ank-red/machirun-navigator/releases/latest/download/latest.json",
            "https://github.com/Ank-red/machirun-navigator/releases/latest/download/latest.json?x=1",
            "https://github.com/Ank-red/machirun-navigator/releases/latest/download/latest.json#frag",
        ];
        for bad in rejected {
            assert!(
                validate_github_release_update_url(bad, slug).is_err(),
                "should reject: {bad}"
            );
        }
        assert!(decode_percent_strict("ok%20value").is_ok());
        assert!(decode_percent_strict("bad%2").is_err());
    }

    #[test]
    fn minisign_key_id_selection_and_fail_closed() -> Result<(), String> {
        let primary_id = extract_minisign_key_id(PRIMARY_COMMON_UPDATER_PUBKEY)?;
        let legacy_id = extract_minisign_key_id(LEGACY_DRIVER_PUBKEY)?;
        assert_ne!(primary_id, legacy_id);

        let trusted = [PRIMARY_COMMON_UPDATER_PUBKEY, LEGACY_DRIVER_PUBKEY];
        assert_eq!(
            select_trusted_pubkey_for_signature(PRIMARY_COMMON_UPDATER_PUBKEY, &trusted)?,
            PRIMARY_COMMON_UPDATER_PUBKEY
        );
        assert_eq!(
            select_trusted_pubkey_for_signature(LEGACY_DRIVER_PUBKEY, &trusted)?,
            LEGACY_DRIVER_PUBKEY
        );
        assert!(
            select_trusted_pubkey_for_signature(
                LEGACY_DRIVER_PUBKEY,
                &[PRIMARY_COMMON_UPDATER_PUBKEY]
            )
            .is_err()
        );
        assert!(extract_minisign_key_id("invalid!!!").is_err());
        Ok(())
    }

    #[test]
    fn install_lock_and_progress_tracker() -> Result<(), String> {
        let lock = InstallLock::new();
        let guard = lock.acquire()?;
        assert!(lock.acquire().is_err());
        drop(guard);
        assert!(lock.acquire().is_ok());

        let global_guard = acquire_global_install_lock()?;
        assert!(acquire_global_install_lock().is_err());
        drop(global_guard);

        let tracker = UpdateProgressTracker::default();
        assert!(
            tracker
                .on_chunk(50, Some(100))
                .is_some_and(|e| e.percent == 50)
        );
        assert!(tracker.on_chunk(0, Some(100)).is_none());
        assert!(
            tracker
                .on_chunk(50, Some(100))
                .is_some_and(|e| e.percent == 100)
        );
        assert_eq!(tracker.on_finish().percent, 100);

        let unknown = UpdateProgressTracker::new(DEFAULT_UNKNOWN_TOTAL_INTERVAL_BYTES);
        assert!(
            unknown
                .on_chunk(1024, None)
                .is_some_and(|e| e.total_bytes.is_none())
        );
        assert!(unknown.on_chunk(1024, None).is_none());
        assert!(
            unknown
                .on_chunk(DEFAULT_UNKNOWN_TOTAL_INTERVAL_BYTES as usize, None)
                .is_some()
        );

        let msg = format_install_failure_error("code 1");
        assert!(msg.contains("再開してください"));
        assert!(msg.contains("code 1"));
        Ok(())
    }
}
