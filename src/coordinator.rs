//! Machirun ファミリー間の複数アプリ競合調停（ファイルベース共有レジストリ）。
//!
//! `%LOCALAPPDATA%/machirun-vr-overlay/`（または指定ディレクトリ）配下に
//! 各アプリのハートビート JSON と手ごとのアクティブピア JSON を配置し、
//! Beluga・Machirun Driver 等の同時起動を自動検知してタブ切替／並列表示を調停する。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::OverlayError;
use crate::types::{AppIdentity, HandSide, MountPreset, PeerInfo};

/// ハートビート更新間隔 [ms]。
pub const HEARTBEAT_INTERVAL_MS: u64 = 1_000;

/// 応答のないピアを自動除去するタイムアウト [ms]。
pub const PEER_STALE_MS: u64 = 5_000;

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
    /// 同じ手に装着されている稼働中の Machirun ピア一覧（`app_id` 昇順）。
    pub peers: Vec<PeerInfo>,
    /// 現在この手でアクティブになっているアプリ ID。
    pub active_app_id: Option<String>,
    /// 自アプリがアクティブかどうか。
    pub is_active: bool,
    /// `StackedOffset` モード時の並び順インデックス（0 が手首基準）。
    pub stack_index: usize,
}

/// プロセス間で Machirun オーバーレイの競合を調停するコーディネータ。
#[derive(Debug)]
pub struct PeerCoordinator {
    root_dir: PathBuf,
    peers_dir: PathBuf,
    identity: AppIdentity,
    safe_id: String,
    last_heartbeat_ms: u64,
    last_preset: Option<MountPreset>,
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
        })
    }

    /// 自分のハートビートを更新し、同じ手のピア一覧とアクティブ状態を同期する。
    pub fn sync(&mut self, preset: MountPreset, now_ms: u64) -> CoordinationSnapshot {
        let needs_heartbeat = self.last_preset != Some(preset)
            || now_ms.saturating_sub(self.last_heartbeat_ms) >= HEARTBEAT_INTERVAL_MS;

        if needs_heartbeat {
            let self_info = PeerInfo {
                app_id: self.identity.app_id.clone(),
                display_name: self.identity.display_name.clone(),
                short_label: self.identity.short_label.clone(),
                accent_hex: self.identity.accent_hex.clone(),
                hand: preset.hand_side(),
                mount_preset: preset,
                pid: std::process::id(),
                updated_at_ms: now_ms,
            };
            if write_json_safe(&self.self_peer_path(), &self_info).is_ok() {
                self.last_heartbeat_ms = now_ms;
                self.last_preset = Some(preset);
            }
        }

        let hand = preset.hand_side();
        let mut peers = self.scan_and_prune_peers(hand, now_ms);
        if !peers.iter().any(|p| p.app_id == self.identity.app_id) {
            peers.push(PeerInfo {
                app_id: self.identity.app_id.clone(),
                display_name: self.identity.display_name.clone(),
                short_label: self.identity.short_label.clone(),
                accent_hex: self.identity.accent_hex.clone(),
                hand,
                mount_preset: preset,
                pid: std::process::id(),
                updated_at_ms: now_ms,
            });
        }
        peers.sort_by(|a, b| a.app_id.cmp(&b.app_id));

        let stored_active = self.read_active_peer(hand);
        let active_app_id = match stored_active {
            Some(ref id) if peers.iter().any(|p| p.app_id == *id) => Some(id.clone()),
            _ => {
                let chosen = peers.first().map(|p| p.app_id.clone());
                if let Some(ref id) = chosen {
                    let _ = self.set_active_peer(hand, id, now_ms);
                }
                chosen
            }
        };

        let is_active = active_app_id.as_deref() == Some(self.identity.app_id.as_str());
        let stack_index = peers
            .iter()
            .position(|p| p.app_id == self.identity.app_id)
            .unwrap_or(0);

        CoordinationSnapshot {
            peers,
            active_app_id,
            is_active,
            stack_index,
        }
    }

    /// 指定した手のアクティブアプリを切り替える。
    pub fn set_active_peer(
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

    /// 終了時に自分のピア登録ファイルを削除する。
    pub fn cleanup(&self) {
        let _ = fs::remove_file(self.self_peer_path());
    }

    fn self_peer_path(&self) -> PathBuf {
        self.peers_dir.join(format!("{}.json", self.safe_id))
    }

    fn active_peer_path(&self, hand: HandSide) -> PathBuf {
        self.root_dir
            .join(format!("active_peer_{}.json", hand.slug()))
    }

    fn read_active_peer(&self, hand: HandSide) -> Option<String> {
        let raw = fs::read_to_string(self.active_peer_path(hand)).ok()?;
        let rec: ActivePeerRecord = serde_json::from_str(&raw).ok()?;
        Some(rec.active_app_id)
    }

    fn scan_and_prune_peers(&self, hand: HandSide, now_ms: u64) -> Vec<PeerInfo> {
        let Ok(entries) = fs::read_dir(&self.peers_dir) else {
            return Vec::new();
        };

        let mut alive = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(info) = serde_json::from_str::<PeerInfo>(&raw) else {
                continue;
            };

            let is_stale = now_ms.saturating_sub(info.updated_at_ms) > PEER_STALE_MS;
            if is_stale && info.app_id != self.identity.app_id {
                let _ = fs::remove_file(&path);
                continue;
            }
            if info.hand == hand {
                alive.push(info);
            }
        }
        alive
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
        return PathBuf::from(local_app_data).join("machirun-vr-overlay");
    }

    if let Ok(xdg_state) = std::env::var("XDG_STATE_HOME")
        && !xdg_state.trim().is_empty()
    {
        return PathBuf::from(xdg_state).join("machirun-vr-overlay");
    }

    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("machirun-vr-overlay");
    }

    std::env::temp_dir().join("machirun-vr-overlay")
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

fn write_json_safe<T: Serialize>(path: &Path, value: &T) -> Result<(), OverlayError> {
    let payload = serde_json::to_vec_pretty(value)?;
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
        let dir_name = format!("machirun_overlay_coord_test_{}", std::process::id());
        let dir = std::env::temp_dir().join(dir_name);
        let _ = fs::remove_dir_all(&dir);
        let dir_str = dir.to_string_lossy().to_string();

        let mut beluga = PeerCoordinator::new(
            test_identity("machirun-beluga", "Beluga"),
            Some(&dir_str),
        )
        .expect("beluga coordinator init");
        let mut driver = PeerCoordinator::new(
            test_identity("machirun-driver", "Driver"),
            Some(&dir_str),
        )
        .expect("driver coordinator init");

        let t0 = 100_000;
        let _ = beluga.sync(MountPreset::LeftInnerWrist, t0);
        let snap_d = driver.sync(MountPreset::LeftInnerWrist, t0);
        let snap_b = beluga.sync(MountPreset::LeftInnerWrist, t0 + 10);

        assert_eq!(snap_b.peers.len(), 2);
        assert_eq!(snap_d.peers.len(), 2);
        assert_eq!(snap_b.active_app_id.as_deref(), Some("machirun-beluga"));
        assert!(snap_b.is_active);
        assert!(!snap_d.is_active);

        // Driver へタブ切替
        beluga
            .set_active_peer(HandSide::Left, "machirun-driver", t0 + 50)
            .expect("switch active peer");
        let snap_b2 = beluga.sync(MountPreset::LeftInnerWrist, t0 + 60);
        let snap_d2 = driver.sync(MountPreset::LeftInnerWrist, t0 + 60);
        assert!(!snap_b2.is_active);
        assert!(snap_d2.is_active);

        // Driver を右手へ移すと左手競合が解消される
        let snap_d_right = driver.sync(MountPreset::RightInnerWrist, t0 + 100);
        let snap_b_alone = beluga.sync(MountPreset::LeftInnerWrist, t0 + 100);
        assert_eq!(snap_d_right.peers.len(), 1);
        assert_eq!(snap_b_alone.peers.len(), 1);
        assert!(snap_b_alone.is_active);

        // 古いピアが 5 秒超で自動削除されることを確認
        let _ = driver.sync(MountPreset::LeftInnerWrist, t0 + 200);
        let expired_t = t0 + 200 + PEER_STALE_MS + 100;
        let after_stale = beluga.sync(MountPreset::LeftInnerWrist, expired_t);
        assert_eq!(after_stale.peers.len(), 1);

        drop(beluga);
        drop(driver);
        let _ = fs::remove_dir_all(&dir);
    }
}
