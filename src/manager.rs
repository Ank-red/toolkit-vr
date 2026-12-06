//! バックグラウンドワーカースレッドで動作する VR オーバーレイマネージャ。
//!
//! 60Hz トラッキング更新、腕時計チラ見判定、物理タッチ判定、ハプティクス通知、
//! 複数アプリ間の競合調停、および SteamVR 自動再接続を一貫管理する。

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::backend::OverlayBackend;
use crate::backend::openvr::OpenVrBackend;
use crate::coordinator::{CoordinationSnapshot, PeerCoordinator, now_unix_ms};
use crate::error::OverlayError;
use crate::gesture::{TouchTarget, TouchTracker, TouchUpdate, WatchVisibilityTracker};
use crate::math::{Vec3, compute_mount_matrix, world_point_to_panel_local};
use crate::renderer::{
    PANEL_HEIGHT, PANEL_WIDTH, PanelRenderer, RenderContext, TARGET_MODE_TOGGLE,
    TARGET_MOUNT_CYCLE, TARGET_PEER_PREFIX,
};
use crate::types::{
    AppIdentity, CoexistenceMode, HandSide, OverlayConfig, OverlayEvent, OverlayRuntimeStatus,
    PanelSpec,
};

/// SteamVR 接続時のフレーム更新間隔（約 60Hz）。
const ACTIVE_TICK: Duration = Duration::from_millis(16);
/// SteamVR 未接続時のコマンド待機間隔。
const IDLE_TICK: Duration = Duration::from_millis(50);
/// SteamVR 再接続リトライ間隔。
const RECONNECT_INTERVAL: Duration = Duration::from_secs(2);
/// 外部オーバーレイ（VRCX-0 等）探索間隔。
const CONFLICT_PROBE_INTERVAL: Duration = Duration::from_secs(3);
/// プレビュー PNG 応答待ちタイムアウト。
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(2);

enum WorkerCommand {
    UpdatePanel(PanelSpec),
    UpdateConfig(OverlayConfig),
    SwitchActivePeer(String),
    RenderPreview(Sender<Result<Vec<u8>, OverlayError>>),
    Stop,
}

/// 稼働中オーバーレイへのスレッドセーフな操作ハンドル。
///
/// `Drop` 時にバックグラウンドスレッドと OpenVR リソースを自動で安全停止する。
pub struct VrOverlayHandle {
    tx: Sender<WorkerCommand>,
    shared_status: Arc<RwLock<OverlayRuntimeStatus>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

fn worker_stopped_err() -> OverlayError {
    OverlayError::Manager("オーバーレイスレッドは停止しています".to_string())
}

impl VrOverlayHandle {
    /// パネル表示内容（タイトル・バッジ・ボタン定義等）を更新する。
    pub fn update_panel(&self, spec: PanelSpec) -> Result<(), OverlayError> {
        self.tx
            .send(WorkerCommand::UpdatePanel(spec))
            .map_err(|_| worker_stopped_err())
    }

    /// 動作設定（装着プリセット・共存モード・チラ見設定等）を更新する。
    pub fn update_config(&self, config: OverlayConfig) -> Result<(), OverlayError> {
        self.tx
            .send(WorkerCommand::UpdateConfig(config))
            .map_err(|_| worker_stopped_err())
    }

    /// 同一手上のアクティブアプリを指定 ID へ切り替える。
    pub fn switch_active_peer(&self, target_app_id: String) -> Result<(), OverlayError> {
        self.tx
            .send(WorkerCommand::SwitchActivePeer(target_app_id))
            .map_err(|_| worker_stopped_err())
    }

    /// 現在のランタイム状態スナップショットを取得する。
    pub fn status(&self) -> OverlayRuntimeStatus {
        match self.shared_status.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// 現在のパネル描画内容を PNG バイト列として取得する（デスクトップ UI プレビュー用）。
    pub fn render_preview_png(&self) -> Result<Vec<u8>, OverlayError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerCommand::RenderPreview(reply_tx))
            .map_err(|_| worker_stopped_err())?;
        reply_rx.recv_timeout(PREVIEW_TIMEOUT).map_err(|_| {
            OverlayError::Manager("プレビュー PNG の生成がタイムアウトしました".to_string())
        })?
    }

    /// オーバーレイを停止し、バックグラウンドスレッドの終了を待機する。
    pub fn stop(&self) {
        let _ = self.tx.send(WorkerCommand::Stop);
        if let Ok(mut guard) = self.worker.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for VrOverlayHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// VR オーバーレイマネージャの起動エントリポイント。
pub struct VrOverlayManager;

impl VrOverlayManager {
    /// 標準の `OpenVrBackend` を使ってオーバーレイワーカースレッドを起動する。
    pub fn start<F>(
        identity: AppIdentity,
        initial_panel: PanelSpec,
        config: OverlayConfig,
        on_event: F,
    ) -> Result<VrOverlayHandle, OverlayError>
    where
        F: Fn(OverlayEvent) + Send + 'static,
    {
        Self::start_with_backend(
            identity,
            initial_panel,
            config,
            OpenVrBackend::new(),
            on_event,
        )
    }

    /// 任意のバックエンド（テスト用 `NullBackend` 等）を注入して起動する。
    pub fn start_with_backend<B, F>(
        identity: AppIdentity,
        initial_panel: PanelSpec,
        config: OverlayConfig,
        backend: B,
        on_event: F,
    ) -> Result<VrOverlayHandle, OverlayError>
    where
        B: OverlayBackend + 'static,
        F: Fn(OverlayEvent) + Send + 'static,
    {
        let coordinator = PeerCoordinator::new(identity.clone(), config.peer_dir.as_deref())?;
        let initial_status = OverlayRuntimeStatus {
            running: true,
            steamvr_connected: false,
            backend_name: backend.backend_name(),
            visible: false,
            is_active_peer: true,
            active_peer_id: Some(identity.app_id.clone()),
            peers: Vec::new(),
            external_conflicts: Vec::new(),
            hovered_button_id: None,
            mount_preset: config.mount_preset,
            coexistence_mode: config.coexistence_mode,
            last_error: None,
        };
        let shared_status = Arc::new(RwLock::new(initial_status.clone()));
        let worker_status = Arc::clone(&shared_status);

        let renderer = PanelRenderer::with_font_path(config.font_path.as_deref());
        let (tx, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name(format!("toolkit-vr-{}", identity.app_id))
            .spawn(move || {
                let mut worker = OverlayWorker {
                    identity,
                    spec: initial_panel,
                    config,
                    backend,
                    renderer,
                    coordinator,
                    visibility: WatchVisibilityTracker::new(),
                    touch: TouchTracker::new(),
                    on_event,
                    shared_status: worker_status,
                    last_status: initial_status,
                    last_targets: Vec::new(),
                    panel_dirty: true,
                    overlay_props_dirty: true,
                    last_visible_sent: None,
                    last_cursor_uv: None,
                    last_cursor_pressing: false,
                    last_hovered_id: None,
                    last_reconnect_attempt: None,
                    last_conflict_probe: None,
                    external_conflicts: Vec::new(),
                    last_peer_snapshot: CoordinationSnapshot {
                        peers: Vec::new(),
                        active_app_id: None,
                        is_active: true,
                        stack_index: 0,
                    },
                    last_error: None,
                };
                worker.run(rx);
            })
            .map_err(|e| OverlayError::Manager(format!("スレッド起動失敗: {e}")))?;

        Ok(VrOverlayHandle {
            tx,
            shared_status,
            worker: Mutex::new(Some(join)),
        })
    }

    /// オーバーレイ未起動時でも利用可能な静的 PNG プレビューを生成する。
    pub fn render_static_preview(
        spec: &PanelSpec,
        config: &OverlayConfig,
    ) -> Result<Vec<u8>, OverlayError> {
        let renderer = PanelRenderer::with_font_path(config.font_path.as_deref());
        let ctx = RenderContext {
            spec,
            peers: &[],
            active_peer_id: None,
            mount_preset: config.mount_preset,
            coexistence_mode: config.coexistence_mode,
            external_conflicts: &[],
            hovered_id: None,
            cursor_uv: None,
            cursor_pressing: false,
        };
        let rendered = renderer.render(&ctx);
        renderer.encode_png(&rendered)
    }
}

struct OverlayWorker<B, F> {
    identity: AppIdentity,
    spec: PanelSpec,
    config: OverlayConfig,
    backend: B,
    renderer: PanelRenderer,
    coordinator: PeerCoordinator,
    visibility: WatchVisibilityTracker,
    touch: TouchTracker,
    on_event: F,
    shared_status: Arc<RwLock<OverlayRuntimeStatus>>,
    last_status: OverlayRuntimeStatus,
    last_targets: Vec<TouchTarget>,
    panel_dirty: bool,
    overlay_props_dirty: bool,
    last_visible_sent: Option<bool>,
    last_cursor_uv: Option<(f32, f32)>,
    last_cursor_pressing: bool,
    last_hovered_id: Option<String>,
    last_reconnect_attempt: Option<Instant>,
    last_conflict_probe: Option<Instant>,
    external_conflicts: Vec<String>,
    last_peer_snapshot: CoordinationSnapshot,
    last_error: Option<String>,
}

impl<B, F> OverlayWorker<B, F>
where
    B: OverlayBackend,
    F: Fn(OverlayEvent),
{
    fn run(&mut self, rx: Receiver<WorkerCommand>) {
        // 初回ピア登録と初期ヒットボックス構築
        self.last_peer_snapshot = self
            .coordinator
            .sync(self.config.mount_preset, now_unix_ms());
        let initial_panel = self.render_current_panel();
        self.last_targets = initial_panel.targets;

        let mut running = true;
        while running {
            if !self.drain_commands(&rx) {
                break;
            }

            let now = Instant::now();
            self.step_frame(now);

            let wait = if self.backend.is_connected() {
                ACTIVE_TICK
            } else {
                IDLE_TICK
            };
            match rx.recv_timeout(wait) {
                Ok(cmd) => {
                    if !self.handle_command(cmd) {
                        running = false;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    running = false;
                }
            }
        }

        // 終了時の安全なリソース後始末
        self.backend.disconnect();
        self.coordinator.cleanup();

        let stopped_status = OverlayRuntimeStatus {
            running: false,
            steamvr_connected: false,
            backend_name: self.backend.backend_name(),
            visible: false,
            is_active_peer: false,
            active_peer_id: self.last_peer_snapshot.active_app_id.clone(),
            peers: Vec::new(),
            external_conflicts: Vec::new(),
            hovered_button_id: None,
            mount_preset: self.config.mount_preset,
            coexistence_mode: self.config.coexistence_mode,
            last_error: None,
        };
        self.publish_status(stopped_status);
    }

    fn drain_commands(&mut self, rx: &Receiver<WorkerCommand>) -> bool {
        while let Ok(cmd) = rx.try_recv() {
            if !self.handle_command(cmd) {
                return false;
            }
        }
        true
    }

    fn handle_command(&mut self, cmd: WorkerCommand) -> bool {
        match cmd {
            WorkerCommand::UpdatePanel(spec) => {
                if self.spec != spec {
                    self.spec = spec;
                    self.panel_dirty = true;
                }
                true
            }
            WorkerCommand::UpdateConfig(config) => {
                if self.config != config {
                    let font_changed = self.config.font_path != config.font_path;
                    self.config = config;
                    if font_changed {
                        self.renderer =
                            PanelRenderer::with_font_path(self.config.font_path.as_deref());
                    }
                    self.panel_dirty = true;
                    self.overlay_props_dirty = true;
                }
                true
            }
            WorkerCommand::SwitchActivePeer(target_id) => {
                let hand = self.config.mount_preset.hand_side();
                let res = self
                    .coordinator
                    .set_active_peer(hand, &target_id, now_unix_ms());
                if res.is_ok() {
                    self.panel_dirty = true;
                    (self.on_event)(OverlayEvent::ActivePeerChanged {
                        active_app_id: target_id,
                    });
                }
                true
            }
            WorkerCommand::RenderPreview(reply) => {
                let rendered = self.render_current_panel();
                self.last_targets = rendered.targets.clone();
                let res = self.renderer.encode_png(&rendered);
                let _ = reply.send(res);
                true
            }
            WorkerCommand::Stop => false,
        }
    }

    fn step_frame(&mut self, now: Instant) {
        // 1. 複数アプリ間のピア調停同期
        let prev_peers = self.last_peer_snapshot.peers.clone();
        let prev_active = self.last_peer_snapshot.active_app_id.clone();
        let peer_snap = self
            .coordinator
            .sync(self.config.mount_preset, now_unix_ms());
        if peer_snap.peers != prev_peers || peer_snap.active_app_id != prev_active {
            self.panel_dirty = true;
        }
        self.last_peer_snapshot = peer_snap;

        // 2. SteamVR 未接続時は一定間隔で自動再接続を試行
        if !self.backend.is_connected() {
            let should_retry = self
                .last_reconnect_attempt
                .is_none_or(|t| now.duration_since(t) >= RECONNECT_INTERVAL);
            if should_retry {
                self.last_reconnect_attempt = Some(now);
                match self
                    .backend
                    .try_connect(self.config.openvr_dll_path.as_deref())
                {
                    Ok(()) => {
                        let key = format!("toolkit-vr.{}", self.identity.app_id);
                        match self
                            .backend
                            .ensure_overlay(&key, &self.identity.display_name)
                        {
                            Ok(()) => {
                                self.last_error = None;
                                self.panel_dirty = true;
                                self.overlay_props_dirty = true;
                                self.last_visible_sent = None;
                                self.last_conflict_probe = None;
                            }
                            Err(e) => {
                                self.last_error = Some(e.to_string());
                                self.backend.disconnect();
                            }
                        }
                    }
                    Err(e) => {
                        self.last_error = Some(e.to_string());
                    }
                }
            }
            self.sync_status_snapshot(false);
            return;
        }

        // 3. オーバーレイ基本属性（幅・不透明度・描画順）の反映
        if self.overlay_props_dirty {
            let _ = self.backend.set_overlay_width_meters(self.config.width_m);
            let _ = self.backend.set_overlay_alpha(self.config.alpha);
            let _ = self.backend.set_overlay_sort_order(self.config.sort_order);
            self.overlay_props_dirty = false;
        }

        // 4. 定期的な外部オーバーレイ（VRCX-0 等）干渉プローブ
        let should_probe = self
            .last_conflict_probe
            .is_none_or(|t| now.duration_since(t) >= CONFLICT_PROBE_INTERVAL);
        if should_probe {
            self.last_conflict_probe = Some(now);
            let conflicts = self
                .backend
                .detect_external_overlays(&self.config.extra_external_keys);
            if conflicts != self.external_conflicts {
                self.external_conflicts = conflicts;
                self.panel_dirty = true;
            }
        }

        // 5. HMD および両手コントローラ姿勢の取得
        let tracking = match self.backend.poll_tracking() {
            Ok(t) => t,
            Err(e) => {
                self.last_error = Some(e.to_string());
                self.backend.disconnect();
                self.sync_status_snapshot(false);
                return;
            }
        };

        let mount_hand = self.config.mount_preset.hand_side();
        let (mount_idx, mount_pose, touch_idx, touch_pose) = match mount_hand {
            HandSide::Left => (
                tracking.left_controller_index,
                tracking.left_pose,
                tracking.right_controller_index,
                tracking.right_pose,
            ),
            HandSide::Right => (
                tracking.right_controller_index,
                tracking.right_pose,
                tracking.left_controller_index,
                tracking.left_pose,
            ),
        };

        let panel_height_m = self.config.width_m * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
        let stack_idx = match self.config.coexistence_mode {
            CoexistenceMode::ExclusiveTab => 0,
            CoexistenceMode::StackedOffset => self.last_peer_snapshot.stack_index,
        };
        let mount_rel = compute_mount_matrix(
            self.config.mount_preset,
            &self.config.custom_offset,
            stack_idx,
            panel_height_m,
        );

        let mut visible_now = false;
        let mut touch_update = TouchUpdate::default();

        if let (Some(m_idx), Some(m_pose)) = (mount_idx, mount_pose) {
            let _ = self
                .backend
                .set_overlay_transform_relative(m_idx, &mount_rel);
            let panel_world = m_pose.mul_mat(&mount_rel);

            let watch_ok = if !self.config.watch_gesture.enabled {
                true
            } else if let Some(hmd) = tracking.hmd.as_ref() {
                self.visibility
                    .update(hmd, &panel_world, &self.config.watch_gesture)
            } else {
                false
            };

            let peer_ok = match self.config.coexistence_mode {
                CoexistenceMode::ExclusiveTab => self.last_peer_snapshot.is_active,
                CoexistenceMode::StackedOffset => true,
            };

            visible_now = watch_ok && peer_ok;

            if visible_now && let Some(t_pose) = touch_pose {
                let tip_cfg = self.config.touch.fingertip_offset_m;
                let tip_world =
                    t_pose.transform_point(Vec3::new(tip_cfg[0], tip_cfg[1], tip_cfg[2]));
                let local_pt = world_point_to_panel_local(
                    &panel_world,
                    tip_world,
                    self.config.width_m,
                    panel_height_m,
                );
                touch_update = self.touch.update(
                    Some(local_pt),
                    &self.last_targets,
                    &self.config.touch,
                    true,
                    now,
                );
            } else {
                touch_update =
                    self.touch
                        .update(None, &self.last_targets, &self.config.touch, false, now);
            }
        } else {
            self.touch
                .update(None, &self.last_targets, &self.config.touch, false, now);
        }

        // 6. 物理タッチ発火時のハプティクス & イベント配送
        if let Some(triggered_id) = touch_update.triggered_id.as_deref() {
            if let Some(t_idx) = touch_idx {
                self.backend
                    .trigger_haptic_pulse(t_idx, self.config.touch.haptic_pulse_us);
            }
            self.handle_touch_trigger(triggered_id);
        }

        // 7. 視覚変化があれば再描画してテクスチャ転送
        let hover_changed = self.last_hovered_id != touch_update.hovered_id;
        let press_changed = self.last_cursor_pressing != touch_update.cursor_pressing;
        let cursor_changed = cursor_moved_enough(self.last_cursor_uv, touch_update.cursor_uv);

        if hover_changed || press_changed || cursor_changed {
            self.last_hovered_id = touch_update.hovered_id.clone();
            self.last_cursor_uv = touch_update.cursor_uv;
            self.last_cursor_pressing = touch_update.cursor_pressing;
            self.panel_dirty = true;
        }

        if self.panel_dirty {
            let rendered = self.render_current_panel();
            self.last_targets = rendered.targets;
            let upload =
                self.backend
                    .upload_rgba_texture(rendered.width, rendered.height, &rendered.rgba);
            if let Err(e) = upload {
                self.last_error = Some(e.to_string());
            } else {
                self.panel_dirty = false;
            }
        }

        // 8. 可視フラグが変わった場合のみ ShowOverlay / HideOverlay を発行
        if self.last_visible_sent != Some(visible_now) {
            if let Err(e) = self.backend.set_overlay_visible(visible_now) {
                self.last_error = Some(e.to_string());
            } else {
                self.last_visible_sent = Some(visible_now);
            }
        }

        self.sync_status_snapshot(visible_now);
    }

    fn handle_touch_trigger(&mut self, target_id: &str) {
        if let Some(peer_id) = target_id.strip_prefix(TARGET_PEER_PREFIX) {
            let hand = self.config.mount_preset.hand_side();
            let res = self
                .coordinator
                .set_active_peer(hand, peer_id, now_unix_ms());
            if res.is_ok() {
                self.panel_dirty = true;
                (self.on_event)(OverlayEvent::ActivePeerChanged {
                    active_app_id: peer_id.to_string(),
                });
            }
            return;
        }

        if target_id == TARGET_MODE_TOGGLE {
            let next_mode = self.config.coexistence_mode.toggled();
            self.config.coexistence_mode = next_mode;
            self.panel_dirty = true;
            (self.on_event)(OverlayEvent::CoexistenceModeChanged { mode: next_mode });
            return;
        }

        if target_id == TARGET_MOUNT_CYCLE {
            let next_preset = self.config.mount_preset.next();
            self.config.mount_preset = next_preset;
            self.panel_dirty = true;
            (self.on_event)(OverlayEvent::MountPresetChanged {
                preset: next_preset,
            });
            return;
        }

        (self.on_event)(OverlayEvent::ButtonPressed {
            button_id: target_id.to_string(),
        });
    }

    fn render_current_panel(&self) -> crate::renderer::RenderedPanel {
        let ctx = RenderContext {
            spec: &self.spec,
            peers: &self.last_peer_snapshot.peers,
            active_peer_id: self.last_peer_snapshot.active_app_id.as_deref(),
            mount_preset: self.config.mount_preset,
            coexistence_mode: self.config.coexistence_mode,
            external_conflicts: &self.external_conflicts,
            hovered_id: self.last_hovered_id.as_deref(),
            cursor_uv: self.last_cursor_uv,
            cursor_pressing: self.last_cursor_pressing,
        };
        self.renderer.render(&ctx)
    }

    fn sync_status_snapshot(&mut self, visible: bool) {
        let next = OverlayRuntimeStatus {
            running: true,
            steamvr_connected: self.backend.is_connected(),
            backend_name: self.backend.backend_name(),
            visible,
            is_active_peer: self.last_peer_snapshot.is_active,
            active_peer_id: self.last_peer_snapshot.active_app_id.clone(),
            peers: self.last_peer_snapshot.peers.clone(),
            external_conflicts: self.external_conflicts.clone(),
            hovered_button_id: self.last_hovered_id.clone(),
            mount_preset: self.config.mount_preset,
            coexistence_mode: self.config.coexistence_mode,
            last_error: self.last_error.clone(),
        };
        if next != self.last_status {
            self.publish_status(next);
        }
    }

    fn publish_status(&mut self, next: OverlayRuntimeStatus) {
        if let Ok(mut guard) = self.shared_status.write() {
            *guard = next.clone();
        }
        self.last_status = next.clone();
        (self.on_event)(OverlayEvent::StatusChanged(next));
    }
}

fn cursor_moved_enough(prev: Option<(f32, f32)>, next: Option<(f32, f32)>) -> bool {
    match (prev, next) {
        (None, None) => false,
        (Some((pu, pv)), Some((nu, nv))) => (pu - nu).abs() > 0.008 || (pv - nv).abs() > 0.008,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{NullBackend, TrackingSnapshot};
    use crate::math::Mat34;
    use crate::types::{ButtonStyle, MountPreset, OverlayButton, StatusBadge};

    #[test]
    fn manager_triggers_button_event_and_renders_preview() {
        let dir_name = format!("toolkit_vr_mgr_test_{}", std::process::id());
        let test_dir = std::env::temp_dir().join(dir_name);
        let _ = std::fs::remove_dir_all(&test_dir);

        let identity = AppIdentity {
            app_id: "test-app".to_string(),
            display_name: "Test App".to_string(),
            short_label: "Test".to_string(),
            accent_hex: "#006494".to_string(),
        };
        let spec = PanelSpec {
            title: "Test Panel".to_string(),
            subtitle: "Session 01".to_string(),
            accent_hex: "#006494".to_string(),
            badges: vec![StatusBadge {
                label: "OSC".to_string(),
                value: "OK".to_string(),
                tone: crate::types::BadgeTone::Success,
            }],
            buttons: vec![OverlayButton {
                id: "record_point".to_string(),
                label: "Record".to_string(),
                sub_label: None,
                style: ButtonStyle::Primary,
                active: false,
                enabled: true,
            }],
            footer_note: None,
        };

        let mut config = OverlayConfig {
            peer_dir: Some(test_dir.to_string_lossy().to_string()),
            ..OverlayConfig::default()
        };
        config.watch_gesture.enabled = false;
        config.touch.fingertip_offset_m = [0.0, 0.0, 0.0];

        // 左コントローラ基準のパネル中央を算出し、右手コントローラをその 5mm 手前に配置
        let left_pose = Mat34::from_translation(0.0, 1.2, -0.4);
        let panel_h = config.width_m * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
        let mount_rel = compute_mount_matrix(
            MountPreset::LeftInnerWrist,
            &config.custom_offset,
            0,
            panel_h,
        );
        let panel_world = left_pose.mul_mat(&mount_rel);

        // 単一ボタンの中央（u=0.5, v≈0.34）付近を指で押す
        let renderer = PanelRenderer::new();
        let preview = renderer.render(&RenderContext {
            spec: &spec,
            peers: &[],
            active_peer_id: None,
            mount_preset: config.mount_preset,
            coexistence_mode: config.coexistence_mode,
            external_conflicts: &[],
            hovered_id: None,
            cursor_uv: None,
            cursor_pressing: false,
        });
        let btn_target = preview
            .targets
            .iter()
            .find(|t| t.id == "record_point")
            .expect("record_point target");
        let mid_u = (btn_target.u_min + btn_target.u_max) * 0.5;
        let mid_v = (btn_target.v_min + btn_target.v_max) * 0.5;
        let local_x = (mid_u - 0.5) * config.width_m;
        let local_y = (0.5 - mid_v) * panel_h;
        let touch_world = panel_world.transform_point(Vec3::new(local_x, local_y, 0.005));

        let tracking = TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.5, 0.0)),
            left_controller_index: Some(1),
            right_controller_index: Some(2),
            left_pose: Some(left_pose),
            right_pose: Some(Mat34::from_translation(
                touch_world.x,
                touch_world.y,
                touch_world.z,
            )),
        };
        let backend = NullBackend::with_tracking(tracking);

        let (ev_tx, ev_rx) = mpsc::channel();
        let handle =
            VrOverlayManager::start_with_backend(identity, spec, config, backend, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .expect("manager start");

        // ButtonPressed イベントが届くことを確認
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut pressed = false;
        while Instant::now() < deadline {
            if let Ok(OverlayEvent::ButtonPressed { button_id }) =
                ev_rx.recv_timeout(Duration::from_millis(50))
                && button_id == "record_point"
            {
                pressed = true;
                break;
            }
        }
        assert!(pressed, "expected record_point physical touch trigger");

        let png = handle.render_preview_png().expect("preview png");
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);

        handle.stop();
        let _ = std::fs::remove_dir_all(&test_dir);
    }
}
