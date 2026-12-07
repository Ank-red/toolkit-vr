//! 複数アプリ間の競合調停（ファイルベース共有レジストリ）。
//!
//! `%LOCALAPPDATA%/toolkit-vr/`（または指定ディレクトリ）配下に
//! 各アプリのハートビート JSON と手ごとのアクティブピア JSON を配置し、
//! 複数ツールの同時起動を自動検知してタブ切替／並列表示を調停する。

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::OverlayError;
use crate::types::{AppIdentity, HandSide, MountPreset, PeerInfo};

/// ハートビート更新間隔 [ms]。
pub const HEARTBEAT_INTERVAL_MS: u64 = 1_000;

/// 応答のないピアを自動除去するタイムアウト [ms]。
pub const PEER_STALE_MS: u64 = 5_000;

/// ピアディレクトリ走査の最小キャッシュ更新間隔 [ms]（500ms = 最大 2Hz）。
pub const PEER_SCAN_INTERVAL_MS: u64 = 500;

/// 単一ピア／アクティブピア JSON ファイルの読み込み上限サイズ（64KB）。
const MAX_PEER_FILE_BYTES: u64 = 64 * 1024;

/// 現在の UNIX エポック時刻 [ms] を返す。
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivePeerRecord {
    active_app_id: String,
    updated_at_ms: u64,
}

/// 同一手上のピア調停結果スナップショット。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinationSnapshot {
    /// 同じ手に装着されている稼働中のピア一覧（`app_id` 昇順）。
    pub peers: Vec<PeerInfo>,
    /// 現在この手でアクティブになっているアプリ ID。
    pub active_app_id: Option<String>,
    /// 自アプリがアクティブかどうか。
    pub is_active: bool,
    /// `StackedOffset` モード時の並び順インデックス（0 が手首基準）。
    pub stack_index: usize,
}

/// プロセス間で VR オーバーレイの競合を調停するコーディネータ。
#[derive(Debug)]
pub struct PeerCoordinator {
    root_dir: PathBuf,
    peers_dir: PathBuf,
    identity: AppIdentity,
    safe_id: String,
    last_heartbeat_ms: u64,
    last_preset: Option<MountPreset>,
    scan_interval: Duration,
    last_scan_at: Option<Instant>,
    last_scanned_preset: Option<MountPreset>,
    cached_hand: Option<HandSide>,
    cached_snapshot: Option<CoordinationSnapshot>,
    force_refresh: AtomicBool,
}

enum BoundedRead {
    Content(String),
    NotFound,
    Skipped,
    TransientError,
}

enum ActivePeerRead {
    Found(String),
    Missing,
    Unavailable,
}

impl PeerCoordinator {
    /// 新しいコーディネータを生成する。
    pub fn new(identity: AppIdentity, dir_override: Option<&str>) -> Result<Self, OverlayError> {
        let root_dir = resolve_root_dir(dir_override);
        let peers_dir = root_dir.join("peers");
        fs::create_dir_all(&peers_dir)?;
        let safe_id = sanitize_app_id(&identity.app_id);

        Ok(Self {
            root_dir,
            peers_dir,
            identity,
            safe_id,
            last_heartbeat_ms: 0,
            last_preset: None,
            scan_interval: Duration::from_millis(PEER_SCAN_INTERVAL_MS),
            last_scan_at: None,
            last_scanned_preset: None,
            cached_hand: None,
            cached_snapshot: None,
            force_refresh: AtomicBool::new(false),
        })
    }

    /// 自分のハートビートを更新し、同じ手のピア一覧とアクティブ状態を同期する。
    pub fn sync(&mut self, preset: MountPreset, now_ms: u64) -> CoordinationSnapshot {
        self.sync_at(preset, now_ms, Instant::now())
    }

    /// 指定時刻 `now_instant` を用いてピア走査キャッシュ間隔を制御しつつ同期する。
    fn sync_at(
        &mut self,
        preset: MountPreset,
        now_ms: u64,
        now_instant: Instant,
    ) -> CoordinationSnapshot {
        let preset_changed = self.last_preset != Some(preset);
        let needs_heartbeat = preset_changed
            || now_ms.saturating_sub(self.last_heartbeat_ms) >= HEARTBEAT_INTERVAL_MS;

        if needs_heartbeat {
            let self_info = self.build_self_peer_info(preset, now_ms);
            if write_json_safe(&self.self_peer_path(), &self_info).is_ok() {
                self.last_heartbeat_ms = now_ms;
                self.last_preset = Some(preset);
            }
        }

        let hand = preset.hand_side();
        let forced = self.force_refresh.swap(false, Ordering::AcqRel);
        let scan_preset_changed = self.last_scanned_preset != Some(preset);
        let interval_elapsed = self
            .last_scan_at
            .is_none_or(|prev| now_instant.saturating_duration_since(prev) >= self.scan_interval);

        if !forced
            && !scan_preset_changed
            && !interval_elapsed
            && let Some(cached) = self.cached_snapshot.as_ref()
        {
            return cached.clone();
        }

        let same_hand_cache = self
            .cached_snapshot
            .as_ref()
            .filter(|_| self.cached_hand == Some(hand));
        let prev_peers: &[PeerInfo] = same_hand_cache.map_or(&[], |s| s.peers.as_slice());
        let prev_active: Option<&str> = same_hand_cache.and_then(|s| s.active_app_id.as_deref());

        let mut peers = match self.scan_and_prune_peers(hand, now_ms, prev_peers) {
            Ok(scanned) => scanned,
            Err(_) => {
                // 一時的な read_dir 失敗時は既存のピア一覧および選択中アクティブタブを保護する。
                self.last_scan_at = Some(now_instant);
                self.last_scanned_preset = Some(preset);
                if let Some(cached) = same_hand_cache {
                    return cached.clone();
                }
                let fallback_peers = vec![self.build_self_peer_info(preset, now_ms)];
                let active_app_id = match self.read_active_peer(hand) {
                    ActivePeerRead::Found(id) => Some(id),
                    ActivePeerRead::Missing | ActivePeerRead::Unavailable => {
                        Some(self.identity.app_id.clone())
                    }
                };
                let is_active = active_app_id.as_deref() == Some(self.identity.app_id.as_str());
                let snapshot = CoordinationSnapshot {
                    peers: fallback_peers,
                    active_app_id,
                    is_active,
                    stack_index: 0,
                };
                self.cached_hand = Some(hand);
                self.cached_snapshot = Some(snapshot.clone());
                return snapshot;
            }
        };

        if !peers.iter().any(|p| p.app_id == self.identity.app_id) {
            peers.push(self.build_self_peer_info(preset, now_ms));
        }
        peers.sort_by(|a, b| a.app_id.cmp(&b.app_id));

        let active_app_id = match self.read_active_peer(hand) {
            ActivePeerRead::Found(id) if peers.iter().any(|p| p.app_id == id) => Some(id),
            ActivePeerRead::Found(_) | ActivePeerRead::Missing => {
                let chosen = peers.first().map(|p| p.app_id.clone());
                if let Some(ref id) = chosen {
                    let _ = self.write_active_peer(hand, id, now_ms);
                }
                chosen
            }
            ActivePeerRead::Unavailable => {
                // active_peer ファイルの一時読込失敗時は直前の選択中タブを維持し上書きしない。
                if let Some(prev_id) = prev_active
                    && peers.iter().any(|p| p.app_id == prev_id)
                {
                    Some(prev_id.to_string())
                } else {
                    peers.first().map(|p| p.app_id.clone())
                }
            }
        };

        let is_active = active_app_id.as_deref() == Some(self.identity.app_id.as_str());
        let stack_index = peers
            .iter()
            .position(|p| p.app_id == self.identity.app_id)
            .unwrap_or(0);

        let snapshot = CoordinationSnapshot {
            peers,
            active_app_id,
            is_active,
            stack_index,
        };
        self.last_scan_at = Some(now_instant);
        self.last_scanned_preset = Some(preset);
        self.cached_hand = Some(hand);
        self.cached_snapshot = Some(snapshot.clone());
        snapshot
    }

    /// 指定した手のアクティブアプリを切り替える。
    pub fn set_active_peer(
        &self,
        hand: HandSide,
        target_app_id: &str,
        now_ms: u64,
    ) -> Result<(), OverlayError> {
        self.write_active_peer(hand, target_app_id, now_ms)?;
        self.force_refresh.store(true, Ordering::Release);
        Ok(())
    }

    /// 終了時に自分のピア登録ファイルを削除する。
    pub fn cleanup(&self) {
        let _ = fs::remove_file(self.self_peer_path());
    }

    #[cfg(test)]
    fn set_scan_interval(&mut self, interval: Duration) {
        self.scan_interval = interval;
    }

    #[cfg(test)]
    fn invalidate_cache(&self) {
        self.force_refresh.store(true, Ordering::Release);
    }

    fn build_self_peer_info(&self, preset: MountPreset, now_ms: u64) -> PeerInfo {
        PeerInfo {
            app_id: self.identity.app_id.clone(),
            display_name: self.identity.display_name.clone(),
            short_label: self.identity.short_label.clone(),
            accent_hex: self.identity.accent_hex.clone(),
            hand: preset.hand_side(),
            mount_preset: preset,
            pid: std::process::id(),
            updated_at_ms: now_ms,
        }
    }

    fn write_active_peer(
        &self,
        hand: HandSide,
        target_app_id: &str,
        now_ms: u64,
    ) -> Result<(), OverlayError> {
        let record = ActivePeerRecord {
            active_app_id: target_app_id.to_string(),
            updated_at_ms: now_ms,
        };
        write_json_safe(&self.active_peer_path(hand), &record)
    }

    fn self_peer_path(&self) -> PathBuf {
        self.peers_dir.join(format!("{}.json", self.safe_id))
    }

    fn active_peer_path(&self, hand: HandSide) -> PathBuf {
        self.root_dir
            .join(format!("active_peer_{}.json", hand.slug()))
    }

    fn read_active_peer(&self, hand: HandSide) -> ActivePeerRead {
        let raw = match read_bounded_file(&self.active_peer_path(hand)) {
            BoundedRead::Content(text) => text,
            BoundedRead::NotFound => return ActivePeerRead::Missing,
            BoundedRead::Skipped | BoundedRead::TransientError => {
                return ActivePeerRead::Unavailable;
            }
        };
        match serde_json::from_str::<ActivePeerRecord>(&raw) {
            Ok(rec) => ActivePeerRead::Found(rec.active_app_id),
            Err(_) => ActivePeerRead::Unavailable,
        }
    }

    fn scan_and_prune_peers(
        &self,
        hand: HandSide,
        now_ms: u64,
        cached_peers: &[PeerInfo],
    ) -> Result<Vec<PeerInfo>, io::Error> {
        let entries = fs::read_dir(&self.peers_dir)?;

        let mut alive = Vec::new();
        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }

            let raw = match read_bounded_file(&path) {
                BoundedRead::Content(text) => text,
                BoundedRead::NotFound | BoundedRead::Skipped => continue,
                BoundedRead::TransientError => {
                    if let Some(prev) = find_fresh_cached_peer(&path, cached_peers, hand, now_ms)
                        && !alive.iter().any(|p: &PeerInfo| p.app_id == prev.app_id)
                    {
                        alive.push(prev);
                    }
                    continue;
                }
            };

            let Ok(info) = serde_json::from_str::<PeerInfo>(&raw) else {
                // 他プロセスが更新途中で一時的に不完全な JSON だった場合は期限内キャッシュを維持する。
                if let Some(prev) = find_fresh_cached_peer(&path, cached_peers, hand, now_ms)
                    && !alive.iter().any(|p: &PeerInfo| p.app_id == prev.app_id)
                {
                    alive.push(prev);
                }
                continue;
            };

            let is_stale = now_ms.saturating_sub(info.updated_at_ms) > PEER_STALE_MS;
            if is_stale && info.app_id != self.identity.app_id {
                let _ = fs::remove_file(&path);
                continue;
            }
            if info.hand == hand && !alive.iter().any(|p| p.app_id == info.app_id) {
                alive.push(info);
            }
        }
        Ok(alive)
    }
}

impl Drop for PeerCoordinator {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn resolve_root_dir(dir_override: Option<&str>) -> PathBuf {
    if let Some(custom) = dir_override {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
        && !local_app_data.trim().is_empty()
    {
        return PathBuf::from(local_app_data).join("toolkit-vr");
    }

    if let Ok(xdg_state) = std::env::var("XDG_STATE_HOME")
        && !xdg_state.trim().is_empty()
    {
        return PathBuf::from(xdg_state).join("toolkit-vr");
    }

    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("toolkit-vr");
    }

    std::env::temp_dir().join("toolkit-vr")
}

fn sanitize_app_id(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "app".to_string()
    } else {
        cleaned
    }
}

/// シンボリックリンク・非通常ファイル・64KB 超過ファイルを除外して安全に読み込む。
fn read_bounded_file(path: &Path) -> BoundedRead {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return BoundedRead::NotFound,
        Err(_) => return BoundedRead::TransientError,
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return BoundedRead::Skipped;
    }
    if meta.len() > MAX_PEER_FILE_BYTES {
        return BoundedRead::Skipped;
    }

    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return BoundedRead::NotFound,
        Err(_) => return BoundedRead::TransientError,
    };
    let mut buf = Vec::with_capacity(meta.len() as usize);
    if file
        .take(MAX_PEER_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .is_err()
    {
        return BoundedRead::TransientError;
    }
    if buf.len() as u64 > MAX_PEER_FILE_BYTES {
        return BoundedRead::Skipped;
    }
    match String::from_utf8(buf) {
        Ok(text) => BoundedRead::Content(text),
        Err(_) => BoundedRead::TransientError,
    }
}

fn find_fresh_cached_peer(
    path: &Path,
    cached_peers: &[PeerInfo],
    hand: HandSide,
    now_ms: u64,
) -> Option<PeerInfo> {
    let stem = path.file_stem().and_then(|s| s.to_str())?;
    cached_peers
        .iter()
        .find(|p| {
            p.hand == hand
                && sanitize_app_id(&p.app_id) == stem
                && now_ms.saturating_sub(p.updated_at_ms) <= PEER_STALE_MS
        })
        .cloned()
}

fn write_json_safe<T: Serialize>(path: &Path, value: &T) -> Result<(), OverlayError> {
    let payload = serde_json::to_vec_pretty(value)?;
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(OverlayError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "シンボリックリンクへの書き込みは禁止されています",
        )));
    }
    let tmp_name = format!(
        "{}.tmp.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("state"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);

    if fs::write(&tmp_path, &payload).is_ok() {
        if fs::rename(&tmp_path, path).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&tmp_path);
    }
    fs::write(path, payload)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_identity(id: &str, label: &str) -> AppIdentity {
        AppIdentity {
            app_id: id.to_string(),
            display_name: label.to_string(),
            short_label: label.to_string(),
            accent_hex: "#006494".to_string(),
        }
    }

    #[test]
    fn two_peers_discover_switch_and_prune_stale() {
        let dir_name = format!("toolkit_vr_coord_test_{}", std::process::id());
        let dir = std::env::temp_dir().join(dir_name);
        let _ = fs::remove_dir_all(&dir);
        let dir_str = dir.to_string_lossy().to_string();

        let id_a = test_identity("app-alpha", "Alpha");
        let id_b = test_identity("app-beta", "Beta");
        let mut peer_a = PeerCoordinator::new(id_a, Some(&dir_str)).expect("init");
        let mut peer_b = PeerCoordinator::new(id_b, Some(&dir_str)).expect("init");
        peer_a.set_scan_interval(Duration::ZERO);
        peer_b.set_scan_interval(Duration::ZERO);

        let t0 = 100_000;
        let _ = peer_a.sync(MountPreset::LeftInnerWrist, t0);
        let snap_b = peer_b.sync(MountPreset::LeftInnerWrist, t0);
        let snap_a = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 10);

        assert_eq!(snap_a.peers.len(), 2);
        assert_eq!(snap_b.peers.len(), 2);
        assert_eq!(snap_a.active_app_id.as_deref(), Some("app-alpha"));
        assert!(snap_a.is_active);
        assert!(!snap_b.is_active);

        // Beta へタブ切替
        peer_a
            .set_active_peer(HandSide::Left, "app-beta", t0 + 50)
            .expect("switch active peer");
        let snap_a2 = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 60);
        let snap_b2 = peer_b.sync(MountPreset::LeftInnerWrist, t0 + 60);
        assert!(!snap_a2.is_active);
        assert!(snap_b2.is_active);

        // Beta を右手へ移すと左手競合が解消される
        let snap_b_right = peer_b.sync(MountPreset::RightInnerWrist, t0 + 100);
        let snap_a_alone = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 100);
        assert_eq!(snap_b_right.peers.len(), 1);
        assert_eq!(snap_a_alone.peers.len(), 1);
        assert!(snap_a_alone.is_active);

        // 古いピアが 5 秒超で自動削除されることを確認
        let _ = peer_b.sync(MountPreset::LeftInnerWrist, t0 + 200);
        let expired_t = t0 + 200 + PEER_STALE_MS + 100;
        let after_stale = peer_a.sync(MountPreset::LeftInnerWrist, expired_t);
        assert_eq!(after_stale.peers.len(), 1);

        drop(peer_a);
        drop(peer_b);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_cache_throttles_to_500ms_and_refreshes_on_preset_or_active_change() {
        let dir = std::env::temp_dir().join(format!(
            "toolkit_vr_coord_cache_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let dir_str = dir.to_string_lossy().to_string();

        let mut peer_a =
            PeerCoordinator::new(test_identity("app-alpha", "Alpha"), Some(&dir_str)).expect("a");
        let mut peer_b =
            PeerCoordinator::new(test_identity("app-beta", "Beta"), Some(&dir_str)).expect("b");

        let t0_ms = 200_000;
        let inst0 = Instant::now();

        // 1. 初回 sync は即座に走査される
        let snap0 = peer_a.sync_at(MountPreset::LeftInnerWrist, t0_ms, inst0);
        assert_eq!(snap0.peers.len(), 1);

        // 2. peer_b が登録されても 500ms 未満（+499ms）では peer_a はキャッシュを返す
        let _ = peer_b.sync_at(MountPreset::LeftInnerWrist, t0_ms + 10, inst0);
        let snap_cached = peer_a.sync_at(
            MountPreset::LeftInnerWrist,
            t0_ms + 499,
            inst0 + Duration::from_millis(499),
        );
        assert_eq!(snap_cached.peers.len(), 1);

        // 3. 500ms 経過で再走査され peer_b を検知する
        let snap_refreshed = peer_a.sync_at(
            MountPreset::LeftInnerWrist,
            t0_ms + 500,
            inst0 + Duration::from_millis(500),
        );
        assert_eq!(snap_refreshed.peers.len(), 2);

        // 4. set_active_peer 呼び出し時は 500ms 未満でも即時反映される
        peer_a
            .set_active_peer(HandSide::Left, "app-beta", t0_ms + 520)
            .expect("set active");
        let snap_switched = peer_a.sync_at(
            MountPreset::LeftInnerWrist,
            t0_ms + 530,
            inst0 + Duration::from_millis(530),
        );
        assert_eq!(snap_switched.active_app_id.as_deref(), Some("app-beta"));
        assert!(!snap_switched.is_active);

        // 5. プリセット変更時は 500ms 未満でも即時再走査される
        let mut peer_c =
            PeerCoordinator::new(test_identity("app-gamma", "Gamma"), Some(&dir_str)).expect("c");
        let _ = peer_c.sync_at(MountPreset::LeftInnerWrist, t0_ms + 540, inst0);
        let snap_preset_change = peer_a.sync_at(
            MountPreset::LeftForearm,
            t0_ms + 550,
            inst0 + Duration::from_millis(550),
        );
        assert_eq!(snap_preset_change.peers.len(), 3);

        // 6. 明示的な invalidate_cache でも 500ms 未満で即時再走査される
        peer_c.cleanup();
        peer_a.invalidate_cache();
        let snap_invalidated = peer_a.sync_at(
            MountPreset::LeftForearm,
            t0_ms + 560,
            inst0 + Duration::from_millis(560),
        );
        assert_eq!(snap_invalidated.peers.len(), 2);

        drop(peer_a);
        drop(peer_b);
        drop(peer_c);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_peer_file_over_64kb_is_rejected_and_exact_limit_is_accepted() {
        let dir =
            std::env::temp_dir().join(format!("toolkit_vr_coord_size_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let dir_str = dir.to_string_lossy().to_string();

        let mut peer_a =
            PeerCoordinator::new(test_identity("app-alpha", "Alpha"), Some(&dir_str)).expect("a");
        peer_a.set_scan_interval(Duration::ZERO);

        let t0 = 300_000;
        let peers_dir = dir.join("peers");

        // 64KB + 1 バイトの有効な JSON（空白パディング）は読み込まずスキップされること
        let oversized_info = PeerInfo {
            app_id: "app-oversized".to_string(),
            display_name: "Oversized".to_string(),
            short_label: "Big".to_string(),
            accent_hex: "#ff0000".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 9999,
            updated_at_ms: t0,
        };
        let mut oversized_json = serde_json::to_string(&oversized_info).expect("serialize");
        let pad_over = (MAX_PEER_FILE_BYTES as usize + 1).saturating_sub(oversized_json.len());
        oversized_json.push_str(&" ".repeat(pad_over));
        assert_eq!(oversized_json.len() as u64, MAX_PEER_FILE_BYTES + 1);
        fs::write(peers_dir.join("app-oversized.json"), oversized_json).expect("write oversized");

        // ちょうど 64KB の有効な JSON は境界値として許容されること
        let boundary_info = PeerInfo {
            app_id: "app-boundary".to_string(),
            display_name: "Boundary".to_string(),
            short_label: "Exact".to_string(),
            accent_hex: "#00ff00".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 9998,
            updated_at_ms: t0,
        };
        let mut boundary_json = serde_json::to_string(&boundary_info).expect("serialize");
        let pad_exact = (MAX_PEER_FILE_BYTES as usize).saturating_sub(boundary_json.len());
        boundary_json.push_str(&" ".repeat(pad_exact));
        assert_eq!(boundary_json.len() as u64, MAX_PEER_FILE_BYTES);
        fs::write(peers_dir.join("app-boundary.json"), boundary_json).expect("write boundary");

        let snap = peer_a.sync(MountPreset::LeftInnerWrist, t0);
        let ids: Vec<&str> = snap.peers.iter().map(|p| p.app_id.as_str()).collect();
        assert!(ids.contains(&"app-alpha"));
        assert!(ids.contains(&"app-boundary"));
        assert!(
            !ids.contains(&"app-oversized"),
            "64KB 超のピアファイルは拒否されること"
        );

        drop(peer_a);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn symlink_peer_file_is_skipped() {
        let dir = std::env::temp_dir().join(format!(
            "toolkit_vr_coord_symlink_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let dir_str = dir.to_string_lossy().to_string();

        let mut peer_a =
            PeerCoordinator::new(test_identity("app-alpha", "Alpha"), Some(&dir_str)).expect("a");
        peer_a.set_scan_interval(Duration::ZERO);

        let t0 = 350_000;
        let external_file = dir.join("outside_peer.json");
        let linked_info = PeerInfo {
            app_id: "app-symlink".to_string(),
            display_name: "Symlink".to_string(),
            short_label: "Link".to_string(),
            accent_hex: "#123456".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 8888,
            updated_at_ms: t0,
        };
        fs::write(
            &external_file,
            serde_json::to_string(&linked_info).expect("serialize"),
        )
        .expect("write target");

        let link_path = dir.join("peers").join("app-symlink.json");
        #[cfg(target_os = "windows")]
        let link_res = std::os::windows::fs::symlink_file(&external_file, &link_path);
        #[cfg(not(target_os = "windows"))]
        let link_res = std::os::unix::fs::symlink(&external_file, &link_path);

        if link_res.is_ok() {
            assert!(matches!(
                read_bounded_file(&link_path),
                BoundedRead::Skipped
            ));
            let snap = peer_a.sync(MountPreset::LeftInnerWrist, t0);
            assert!(
                !snap.peers.iter().any(|p| p.app_id == "app-symlink"),
                "シンボリックリンクのピアファイルはスキップされること"
            );
        }

        drop(peer_a);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn transient_read_failures_preserve_existing_peers_and_active_tab() {
        let dir = std::env::temp_dir().join(format!(
            "toolkit_vr_coord_transient_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let dir_str = dir.to_string_lossy().to_string();

        let mut peer_a =
            PeerCoordinator::new(test_identity("app-alpha", "Alpha"), Some(&dir_str)).expect("a");
        let mut peer_b =
            PeerCoordinator::new(test_identity("app-beta", "Beta"), Some(&dir_str)).expect("b");
        peer_a.set_scan_interval(Duration::ZERO);
        peer_b.set_scan_interval(Duration::ZERO);

        let t0 = 400_000;
        let _ = peer_a.sync(MountPreset::LeftInnerWrist, t0);
        let _ = peer_b.sync(MountPreset::LeftInnerWrist, t0);
        peer_a
            .set_active_peer(HandSide::Left, "app-beta", t0 + 10)
            .expect("switch to beta");
        let initial = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 20);
        assert_eq!(initial.peers.len(), 2);
        assert_eq!(initial.active_app_id.as_deref(), Some("app-beta"));
        assert!(!initial.is_active);

        // 1. 一時的な read_dir 失敗（peers ディレクトリを一時退避）でもピア一覧とアクティブタブが維持される
        let peers_dir = dir.join("peers");
        let peers_bak = dir.join("peers_backup");
        fs::rename(&peers_dir, &peers_bak).expect("hide peers dir");
        let during_dir_err = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 100);
        assert_eq!(during_dir_err.peers.len(), 2);
        assert_eq!(during_dir_err.active_app_id.as_deref(), Some("app-beta"));
        assert!(!during_dir_err.is_active);
        // active_peer_left.json も勝手に alpha へ書き戻されていないこと
        let active_raw = fs::read_to_string(dir.join("active_peer_left.json")).expect("active raw");
        assert!(active_raw.contains("app-beta"));
        fs::rename(&peers_bak, &peers_dir).expect("restore peers dir");

        // 2. 個別ピアファイルが一時的に破損（書き込み途中模擬）しても期限内なら既存ピア＆タブを維持する
        let beta_path = peers_dir.join("app-beta.json");
        let beta_valid = fs::read_to_string(&beta_path).expect("read beta");
        fs::write(&beta_path, "{partial").expect("corrupt beta temporarily");
        let during_peer_err = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 200);
        assert_eq!(during_peer_err.peers.len(), 2);
        assert_eq!(during_peer_err.active_app_id.as_deref(), Some("app-beta"));
        fs::write(&beta_path, beta_valid).expect("restore beta");

        // 3. active_peer_left.json が一時的に読取不可（破損）になっても選択中タブを維持し上書きしない
        let active_path = dir.join("active_peer_left.json");
        fs::write(&active_path, "{truncated").expect("corrupt active temporarily");
        let during_active_err = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 300);
        assert_eq!(during_active_err.peers.len(), 2);
        assert_eq!(during_active_err.active_app_id.as_deref(), Some("app-beta"));
        assert_eq!(
            fs::read_to_string(&active_path).expect("still untouched"),
            "{truncated"
        );

        drop(peer_a);
        drop(peer_b);
        let _ = fs::remove_dir_all(&dir);
    }
}
