//! バックグラウンドワーカースレッドで動作する VR オーバーレイマネージャ。
//!
//! 60Hz トラッキング更新、腕時計チラ見判定、指してトリガーで押す操作の判定、ハプティクス通知、
//! 複数アプリ間の競合調停、および SteamVR 自動再接続を一貫管理する。

mod diagnostics_log;
mod head_locked;

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::backend::openvr::OpenVrBackend;
use diagnostics_log::append_diagnostics_log;
use head_locked::render_head_locked_preview;

use crate::backend::{
    OverlayBackend, TrackingSnapshot, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION,
    VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS,
};
use crate::coordinator::{CoordinationSnapshot, PeerCoordinator, now_unix_ms};
use crate::error::OverlayError;
use crate::gesture::{
    TouchTarget, TouchTracker, TouchUpdate, TriggerState, WatchGestureMetrics,
    WatchVisibilityTracker, compute_watch_gesture_metrics, is_hit_in_interaction_zone,
};
use crate::math::{Mat34, PanelRayHit, Vec3, compute_mount_matrix, world_ray_to_panel_hit};
use crate::renderer::{
    CURSOR_SPRITE_SIZE, PANEL_HEIGHT, PANEL_WIDTH, PanelRenderer, RenderContext, RenderedPanel,
    TARGET_MODE_TOGGLE, TARGET_MOUNT_CYCLE, TARGET_PEER_PREFIX,
};
use crate::types::{
    AppIdentity, CoexistenceMode, HandSide, MountPreset, OverlayConfig, OverlayDiagnostics,
    OverlayEvent, OverlayRuntimeStatus, PanelPlacement, PanelSpec, PeerInfo, PoseDiagnostics,
    TouchConfig,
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
/// カーソルをパネル画像へ合成する場合の、カーソル移動のみによる画像転送の間隔（最大 20Hz）。
const CURSOR_UPLOAD_INTERVAL: Duration = Duration::from_millis(50);
/// カーソル専用オーバーレイをパネル面から浮かせる距離 [m]（パネルより手前に描くため）。
const CURSOR_LIFT_M: f32 = 0.002;
/// 診断要約更新および診断ログ出力のスロットル間隔（約 5Hz）。
const DIAGNOSTICS_INTERVAL: Duration = Duration::from_millis(200);

/// ワーカースレッド終了・パニック巻き戻し時に `running = false` を確実に設定する RAII ガード。
struct RunningResetGuard {
    shared_status: Arc<RwLock<OverlayRuntimeStatus>>,
    shared_diagnostics: Arc<RwLock<Option<OverlayDiagnostics>>>,
}

impl Drop for RunningResetGuard {
    fn drop(&mut self) {
        let mut status_guard = match self.shared_status.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        status_guard.running = false;
        status_guard.steamvr_connected = false;
        status_guard.visible = false;
        drop(status_guard);

        let mut diag_guard = match self.shared_diagnostics.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *diag_guard = None;
    }
}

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
    shared_diagnostics: Arc<RwLock<Option<OverlayDiagnostics>>>,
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

    /// 実機デバッグ診断モードが有効な場合、最新の詳細診断スナップショットを取得する。
    pub fn diagnostics(&self) -> Option<OverlayDiagnostics> {
        match self.shared_diagnostics.read() {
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
            effective_mount_preset: config.mount_preset,
            auto_evaded: false,
            coexistence_mode: config.coexistence_mode,
            last_error: None,
            diagnostics_summary: None,
        };
        let shared_status = Arc::new(RwLock::new(initial_status.clone()));
        let worker_status = Arc::clone(&shared_status);
        let guard_status = Arc::clone(&shared_status);
        let shared_diagnostics = Arc::new(RwLock::new(None));
        let worker_diagnostics = Arc::clone(&shared_diagnostics);
        let guard_diagnostics = Arc::clone(&shared_diagnostics);
        let initial_mount_preset = config.mount_preset;

        let renderer = PanelRenderer::with_font_path(config.font_path.as_deref());
        let (tx, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name(format!("toolkit-vr-{}", identity.app_id))
            .spawn(move || {
                let _running_guard = RunningResetGuard {
                    shared_status: guard_status,
                    shared_diagnostics: guard_diagnostics,
                };
                let mut worker = OverlayWorker {
                    identity,
                    spec: initial_panel,
                    config,
                    backend,
                    renderer,
                    coordinator,
                    visibility: WatchVisibilityTracker::new(),
                    touch: TouchTracker::new(),
                    trigger: TriggerState::new(),
                    on_event,
                    shared_status: worker_status,
                    shared_diagnostics: worker_diagnostics,
                    last_status: initial_status,
                    last_targets: Vec::new(),
                    panel_dirty: true,
                    cursor_dirty: true,
                    urgent_upload: true,
                    overlay_props_dirty: true,
                    last_applied_sort_order: None,
                    cursor_overlay_ready: false,
                    cursor_appearance_sent: None,
                    last_mount_rel_sent: None,
                    last_effective_mount_preset: initial_mount_preset,
                    last_auto_evaded: false,
                    last_interaction_locked: false,
                    cached_base_panel: None,
                    last_texture_upload: None,
                    last_visible_sent: None,
                    last_cursor_uv: None,
                    last_cursor_pressing: false,
                    last_hovered_id: None,
                    last_reconnect_attempt: None,
                    last_conflict_probe: None,
                    last_diagnostics_emit: None,
                    cached_diagnostics_summary: None,
                    external_conflicts: Vec::new(),
                    last_peer_snapshot: CoordinationSnapshot {
                        peers: Vec::new(),
                        active_app_id: None,
                        is_active: true,
                        stack_index: 0,
                    },
                    last_error: None,
                    hud_active: false,
                    info_overlay_ready: None,
                    info_dirty: true,
                    last_info_pose_sent: None,
                    hud_left_trigger: TriggerState::new(),
                    hud_right_trigger: TriggerState::new(),
                    hud_prev_left_pressed: false,
                    hud_prev_right_pressed: false,
                    hud_pointer_hand: None,
                };
                worker.run(rx);
            })
            .map_err(|e| OverlayError::Manager(format!("スレッド起動失敗: {e}")))?;

        Ok(VrOverlayHandle {
            tx,
            shared_status,
            shared_diagnostics,
            worker: Mutex::new(Some(join)),
        })
    }

    /// オーバーレイ未起動時でも利用可能な静的 PNG プレビューを生成する。
    pub fn render_static_preview(
        spec: &PanelSpec,
        config: &OverlayConfig,
    ) -> Result<Vec<u8>, OverlayError> {
        let renderer = PanelRenderer::with_font_path(config.font_path.as_deref());
        if config.placement == PanelPlacement::HeadLocked {
            let rendered = render_head_locked_preview(&renderer, spec, config, None);
            return renderer.encode_png(&rendered);
        }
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
    trigger: TriggerState,
    on_event: F,
    shared_status: Arc<RwLock<OverlayRuntimeStatus>>,
    shared_diagnostics: Arc<RwLock<Option<OverlayDiagnostics>>>,
    last_status: OverlayRuntimeStatus,
    last_targets: Vec<TouchTarget>,
    panel_dirty: bool,
    cursor_dirty: bool,
    urgent_upload: bool,
    overlay_props_dirty: bool,
    last_applied_sort_order: Option<u32>,
    cursor_overlay_ready: bool,
    cursor_appearance_sent: Option<(bool, u32, u32)>,
    last_mount_rel_sent: Option<(u32, Mat34)>,
    last_effective_mount_preset: MountPreset,
    last_auto_evaded: bool,
    last_interaction_locked: bool,
    cached_base_panel: Option<RenderedPanel>,
    last_texture_upload: Option<Instant>,
    last_visible_sent: Option<bool>,
    last_cursor_uv: Option<(f32, f32)>,
    last_cursor_pressing: bool,
    last_hovered_id: Option<String>,
    last_reconnect_attempt: Option<Instant>,
    last_conflict_probe: Option<Instant>,
    last_diagnostics_emit: Option<Instant>,
    cached_diagnostics_summary: Option<String>,
    external_conflicts: Vec<String>,
    last_peer_snapshot: CoordinationSnapshot,
    last_error: Option<String>,
    /// 前フレームを視界固定で処理したか（手首へ戻したときの後始末に使う）
    hud_active: bool,
    /// 情報欄オーバーレイを作成できたか（`None` は未作成）
    info_overlay_ready: Option<bool>,
    /// 情報欄の画像を送り直す必要があるか
    info_dirty: bool,
    /// 情報欄オーバーレイへ最後に送った HMD 基準姿勢（非表示中は `None`）
    last_info_pose_sent: Option<Mat34>,
    /// 視界固定時の左手トリガー状態
    hud_left_trigger: TriggerState,
    /// 視界固定時の右手トリガー状態
    hud_right_trigger: TriggerState,
    /// 前フレームにおける視界固定時の左手トリガー押下状態
    hud_prev_left_pressed: bool,
    /// 前フレームにおける視界固定時の右手トリガー押下状態
    hud_prev_right_pressed: bool,
    /// 視界固定時に最後にボタン群を指していた手
    hud_pointer_hand: Option<HandSide>,
}

impl<B, F> OverlayWorker<B, F>
where
    B: OverlayBackend,
    F: Fn(OverlayEvent),
{
    fn run(&mut self, rx: Receiver<WorkerCommand>) {
        // 初回ピア登録と初期ヒットボックス構築（視界固定時は手首の取り合いに加わらない）
        if !self.is_head_locked() {
            self.last_peer_snapshot = self
                .coordinator
                .sync(self.config.mount_preset, now_unix_ms());
        }
        let initial_base = self.render_base_panel();
        self.last_targets = initial_base.targets.clone();
        self.cached_base_panel = Some(initial_base);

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
        self.write_shared_diagnostics(None);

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
            effective_mount_preset: self.config.mount_preset,
            auto_evaded: false,
            coexistence_mode: self.config.coexistence_mode,
            last_error: None,
            diagnostics_summary: None,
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
                    self.info_dirty = true;
                }
                true
            }
            WorkerCommand::UpdateConfig(config) => {
                if self.config != config {
                    let font_changed = self.config.font_path != config.font_path;
                    let mount_changed = self.config.mount_preset != config.mount_preset;
                    self.config = config;
                    if mount_changed {
                        self.last_auto_evaded = false;
                        self.last_effective_mount_preset = self.config.mount_preset;
                    }
                    if font_changed {
                        self.renderer =
                            PanelRenderer::with_font_path(self.config.font_path.as_deref());
                    }
                    if !self.config.diagnostics_enabled {
                        self.cached_diagnostics_summary = None;
                        self.write_shared_diagnostics(None);
                    }
                    self.last_diagnostics_emit = None;
                    self.panel_dirty = true;
                    self.info_dirty = true;
                    self.overlay_props_dirty = true;
                }
                true
            }
            WorkerCommand::SwitchActivePeer(target_id) => {
                if self.is_head_locked() {
                    return true;
                }
                let (effective_preset, _, _) =
                    self.effective_mount_state(self.last_interaction_locked);
                let hand = effective_preset.hand_side();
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
                let res = if self.is_head_locked() {
                    let rendered = render_head_locked_preview(
                        &self.renderer,
                        &self.spec,
                        &self.config,
                        self.last_hovered_id.as_deref(),
                    );
                    self.renderer.encode_png(&rendered)
                } else {
                    let rendered = self.render_current_panel();
                    self.last_targets = rendered.targets.clone();
                    self.renderer.encode_png(&rendered)
                };
                let _ = reply.send(res);
                true
            }
            WorkerCommand::Stop => false,
        }
    }

    /// 視界固定で表示する設定かどうかを返す。
    fn is_head_locked(&self) -> bool {
        self.config.placement == PanelPlacement::HeadLocked
    }

    fn effective_mount_state(&self, interaction_locked: bool) -> (MountPreset, bool, u32) {
        let has_conflicts = !self.external_conflicts.is_empty();
        let desired_auto_evaded = self.config.auto_evade_external
            && has_conflicts
            && self.config.mount_preset == MountPreset::LeftInnerWrist;
        // 操作ロック中（反対手でパネルを指している間）は、外部競合検知状態の変化による
        // 自動退避／自動復帰の装着プリセットワープを抑止し直前の退避状態を維持する。
        let auto_evaded = if interaction_locked
            && self.config.auto_evade_external
            && self.config.mount_preset == MountPreset::LeftInnerWrist
        {
            self.last_auto_evaded
        } else {
            desired_auto_evaded
        };
        let effective_preset = if auto_evaded {
            MountPreset::LeftForearm
        } else {
            self.config.mount_preset
        };
        let effective_sort_order = if has_conflicts {
            self.config
                .sort_order
                .saturating_add(self.config.evade_sort_order_boost)
        } else {
            self.config.sort_order
        };
        (effective_preset, auto_evaded, effective_sort_order)
    }

    fn write_shared_diagnostics(&self, value: Option<OverlayDiagnostics>) {
        if let Ok(mut guard) = self.shared_diagnostics.write() {
            *guard = value;
        }
    }

    #[cfg(test)]
    fn latest_diagnostics(&self) -> Option<OverlayDiagnostics> {
        match self.shared_diagnostics.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    fn step_frame(&mut self, now: Instant) {
        // 1. SteamVR 未接続時は一定間隔で自動再接続を試行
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
                                self.cursor_dirty = true;
                                self.urgent_upload = true;
                                self.overlay_props_dirty = true;
                                self.last_applied_sort_order = None;
                                self.last_visible_sent = None;
                                self.last_conflict_probe = None;
                                self.last_mount_rel_sent = None;
                                self.cursor_appearance_sent = None;
                                self.info_overlay_ready = None;
                                self.info_dirty = true;
                                self.last_info_pose_sent = None;
                                // カーソル専用オーバーレイを作れない場合はパネル画像へ合成して表示する
                                let cursor_key = format!("{key}.cursor");
                                let cursor_name = format!("{} cursor", self.identity.display_name);
                                self.cursor_overlay_ready = self
                                    .backend
                                    .ensure_cursor_overlay(&cursor_key, &cursor_name)
                                    .unwrap_or(false);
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

            if !self.backend.is_connected() {
                self.last_interaction_locked = false;
                if !self.is_head_locked() {
                    let prev_peers = self.last_peer_snapshot.peers.clone();
                    let prev_active = self.last_peer_snapshot.active_app_id.clone();
                    let peer_snap = self
                        .coordinator
                        .sync(self.config.mount_preset, now_unix_ms());
                    if peers_differ_visibly(&peer_snap.peers, &prev_peers)
                        || peer_snap.active_app_id != prev_active
                    {
                        self.panel_dirty = true;
                    }
                    self.last_peer_snapshot = peer_snap;
                }

                let (effective_preset, auto_evaded, effective_sort_order) =
                    self.effective_mount_state(false);
                if let Some(diag_err) = self.update_diagnostics(
                    now,
                    DiagnosticsFrameInput {
                        visible: false,
                        effective_mount_preset: effective_preset,
                        auto_evaded,
                        effective_sort_order,
                        tracking: None,
                        panel_world: None,
                        touch_hit: None,
                        watch_metrics: None,
                        interaction_locked: false,
                        trigger_pressed: false,
                        cursor_pressing: false,
                    },
                ) && self.last_error.is_none()
                {
                    self.last_error = Some(diag_err);
                }
                self.sync_status_snapshot(false, effective_preset, auto_evaded);
                return;
            }
        }

        let mut frame_error: Option<String> = None;

        // 2. HMD および両手コントローラ姿勢の取得（タッチ操作ロック先行判定のため先に取得）
        let tracking = match self.backend.poll_tracking() {
            Ok(t) => t,
            Err(e) => {
                self.external_conflicts.clear();
                self.last_applied_sort_order = None;
                self.last_interaction_locked = false;
                self.hud_left_trigger.reset();
                self.hud_right_trigger.reset();
                self.hud_prev_left_pressed = false;
                self.hud_prev_right_pressed = false;
                self.hud_pointer_hand = None;
                self.last_error = Some(e.to_string());
                self.backend.disconnect();
                let _ = self.update_diagnostics(
                    now,
                    DiagnosticsFrameInput {
                        visible: false,
                        effective_mount_preset: self.config.mount_preset,
                        auto_evaded: false,
                        effective_sort_order: self.config.sort_order,
                        tracking: None,
                        panel_world: None,
                        touch_hit: None,
                        watch_metrics: None,
                        interaction_locked: false,
                        trigger_pressed: false,
                        cursor_pressing: false,
                    },
                );
                self.sync_status_snapshot(false, self.config.mount_preset, false);
                return;
            }
        };

        // 3. 定期的な外部オーバーレイ（OVR Toolkit / XSOverlay / VRCX 等）干渉プローブ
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

        // 視界固定の場合は専用の処理へ分岐する
        if self.is_head_locked() {
            self.step_head_locked_frame(now, &tracking);
            return;
        }
        if self.hud_active {
            self.leave_head_locked();
        }

        let safe_width_m = self.config.sanitized_width_m();
        let safe_alpha = self.config.sanitized_alpha();
        let safe_touch = self.config.touch.sanitized();
        let panel_height_m = safe_width_m * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);

        // 4. 操作ロック中（反対手でパネルを指している）かを直前プリセット基準で先行判定し、
        //    操作中の自動退避／自動復帰によるパネルワープを抑止する。
        let precheck_interaction_locked = if self.visibility.is_visible() {
            let prev_preset = self.last_effective_mount_preset;
            let prev_mount_pose = match prev_preset.hand_side() {
                HandSide::Left => tracking.left_pose,
                HandSide::Right => tracking.right_pose,
            };
            let prev_ray = pointer_ray_pose(&tracking, prev_preset.hand_side().opposite());
            if let (Some(m_pose), Some(t_ray)) =
                (prev_mount_pose.filter(Mat34::is_finite), prev_ray)
            {
                let prev_stack_idx = match self.config.coexistence_mode {
                    CoexistenceMode::ExclusiveTab => 0,
                    CoexistenceMode::StackedOffset => self.last_peer_snapshot.stack_index,
                };
                let prev_rel = compute_mount_matrix(
                    prev_preset,
                    &self.config.custom_offset,
                    prev_stack_idx,
                    panel_height_m,
                );
                let prev_panel_world = m_pose.mul_mat(&prev_rel);
                pointer_hit(
                    &t_ray,
                    &prev_panel_world,
                    &safe_touch,
                    safe_width_m,
                    panel_height_m,
                )
                .is_some_and(|hit| is_hit_in_interaction_zone(hit, &safe_touch))
            } else {
                false
            }
        } else {
            false
        };

        // 5. 自動退避を反映した実効マウント位置・描画順とピア調停の同期
        let (effective_mount_preset, auto_evaded, effective_sort_order) =
            self.effective_mount_state(precheck_interaction_locked);
        if effective_mount_preset != self.last_effective_mount_preset
            || auto_evaded != self.last_auto_evaded
        {
            self.panel_dirty = true;
            self.last_effective_mount_preset = effective_mount_preset;
            self.last_auto_evaded = auto_evaded;
        }

        let prev_peers = self.last_peer_snapshot.peers.clone();
        let prev_active = self.last_peer_snapshot.active_app_id.clone();
        let peer_snap = self.coordinator.sync(effective_mount_preset, now_unix_ms());
        if peers_differ_visibly(&peer_snap.peers, &prev_peers)
            || peer_snap.active_app_id != prev_active
        {
            self.panel_dirty = true;
        }
        self.last_peer_snapshot = peer_snap;

        // 6. オーバーレイ基本属性（幅・不透明度・描画順・入力方式・UV 範囲・OpenVR フラグ）の反映
        // 失敗時はエラーを記録し、全項目成功するまで次フレームで自動リトライする。
        if let Some(e) = self.apply_overlay_props(safe_width_m, safe_alpha, effective_sort_order) {
            frame_error = Some(e);
        }

        let mount_hand = effective_mount_preset.hand_side();
        let (mount_idx, mount_pose, touch_idx, touch_pose) = match mount_hand {
            HandSide::Left => (
                tracking.left_controller_index,
                tracking.left_pose.filter(Mat34::is_finite),
                tracking.right_controller_index,
                tracking.right_pose.filter(Mat34::is_finite),
            ),
            HandSide::Right => (
                tracking.right_controller_index,
                tracking.right_pose.filter(Mat34::is_finite),
                tracking.left_controller_index,
                tracking.left_pose.filter(Mat34::is_finite),
            ),
        };
        let valid_hmd = tracking.hmd.filter(Mat34::is_finite);
        let touch_ray = touch_pose.and(pointer_ray_pose(&tracking, mount_hand.opposite()));
        let touch_trigger_value = match mount_hand {
            HandSide::Left => tracking.right_trigger,
            HandSide::Right => tracking.left_trigger,
        };
        let trigger_pressed = if touch_pose.is_some() {
            self.trigger.update(touch_trigger_value)
        } else {
            self.trigger.reset();
            false
        };

        let stack_idx = match self.config.coexistence_mode {
            CoexistenceMode::ExclusiveTab => 0,
            CoexistenceMode::StackedOffset => self.last_peer_snapshot.stack_index,
        };
        let mount_rel = compute_mount_matrix(
            effective_mount_preset,
            &self.config.custom_offset,
            stack_idx,
            panel_height_m,
        );

        let mut visible_now = false;
        let mut touch_update = TouchUpdate::default();
        let mut diag_panel_world: Option<Mat34> = None;
        let mut diag_touch_hit: Option<PanelRayHit> = None;
        let mut diag_watch_metrics: Option<WatchGestureMetrics> = None;
        let mut diag_interaction_locked = false;

        if let (Some(m_idx), Some(m_pose)) = (mount_idx, mount_pose) {
            // 装着位置が変わったとき（および再接続直後）だけ相対姿勢を送り直す
            if self.last_mount_rel_sent != Some((m_idx, mount_rel)) {
                match self
                    .backend
                    .set_overlay_transform_relative(m_idx, &mount_rel)
                {
                    Ok(()) => self.last_mount_rel_sent = Some((m_idx, mount_rel)),
                    Err(e) => {
                        if frame_error.is_none() {
                            frame_error = Some(e.to_string());
                        }
                    }
                }
            }
            let panel_world = m_pose.mul_mat(&mount_rel);
            let valid_panel_world = panel_world.is_finite().then_some(panel_world);
            diag_panel_world = valid_panel_world;

            // 反対手コントローラの光線がパネルに当たる位置を先に算出し、
            // パネルを指している間はチラ見角度ブレによる非表示を一時ロックする。
            let touch_hit = valid_panel_world.and_then(|pw| {
                touch_ray.and_then(|t_ray| {
                    pointer_hit(&t_ray, &pw, &safe_touch, safe_width_m, panel_height_m)
                })
            });
            diag_touch_hit = touch_hit;

            let interaction_locked = self.visibility.is_visible()
                && touch_hit.is_some_and(|hit| is_hit_in_interaction_zone(hit, &safe_touch));
            diag_interaction_locked = interaction_locked;

            if let (Some(hmd), Some(pw)) = (valid_hmd.as_ref(), valid_panel_world.as_ref()) {
                let metrics = compute_watch_gesture_metrics(hmd, pw);
                if metrics.is_finite() {
                    diag_watch_metrics = Some(metrics);
                }
            }

            let watch_ok = if !self.config.watch_gesture.enabled {
                valid_panel_world.is_some()
            } else if let (Some(hmd), Some(pw)) = (valid_hmd.as_ref(), valid_panel_world.as_ref()) {
                self.visibility.update_with_interaction_lock(
                    hmd,
                    pw,
                    &self.config.watch_gesture,
                    interaction_locked,
                )
            } else {
                self.visibility.reset();
                false
            };

            let peer_ok = match self.config.coexistence_mode {
                CoexistenceMode::ExclusiveTab => self.last_peer_snapshot.is_active,
                CoexistenceMode::StackedOffset => true,
            };

            visible_now = watch_ok && peer_ok;

            touch_update = self.touch.update(
                touch_hit,
                trigger_pressed,
                &self.last_targets,
                &safe_touch,
                visible_now,
                now,
            );
        } else {
            // 装着側コントローラがロストした場合はヒステリシス状態をリセットし、
            // 再検出時の誤判定を防ぐ。
            self.visibility.reset();
            self.touch.update(
                None,
                trigger_pressed,
                &self.last_targets,
                &safe_touch,
                false,
                now,
            );
        }
        self.last_interaction_locked = diag_interaction_locked;

        // 7. ボタン押下時のハプティクス & イベント配送
        if let Some(triggered_id) = touch_update.triggered_id.as_deref() {
            if let Some(t_idx) = touch_idx {
                self.backend
                    .trigger_haptic_pulse(t_idx, safe_touch.haptic_pulse_us);
            }
            self.handle_touch_trigger(triggered_id);
            self.urgent_upload = true;
        }

        let (final_effective_preset, final_auto_evaded, final_sort_order) =
            self.effective_mount_state(self.last_interaction_locked);

        // 7. 視覚変化があればベースキャッシュ＋カーソル合成で再描画・転送し、
        // 8. カーソル専用オーバーレイの見た目・位置・表示状態を反映する
        let cursor_device = mount_idx.filter(|_| mount_pose.is_some());
        if let Some(e) = self.present_panel(
            now,
            &touch_update,
            visible_now,
            cursor_device,
            &mount_rel,
            safe_width_m,
            panel_height_m,
            final_sort_order,
        ) && frame_error.is_none()
        {
            frame_error = Some(e);
        }

        // 9. 可視フラグが変わった場合のみ ShowOverlay / HideOverlay を発行
        if self.last_visible_sent != Some(visible_now) {
            if let Err(e) = self.backend.set_overlay_visible(visible_now) {
                if frame_error.is_none() {
                    frame_error = Some(e.to_string());
                }
            } else {
                self.last_visible_sent = Some(visible_now);
            }
        }

        // 10. 実機デバッグ診断モードの更新とログ出力
        if let Some(diag_err) = self.update_diagnostics(
            now,
            DiagnosticsFrameInput {
                visible: visible_now,
                effective_mount_preset: final_effective_preset,
                auto_evaded: final_auto_evaded,
                effective_sort_order: final_sort_order,
                tracking: Some(&tracking),
                panel_world: diag_panel_world,
                touch_hit: diag_touch_hit,
                watch_metrics: diag_watch_metrics,
                interaction_locked: diag_interaction_locked,
                trigger_pressed,
                cursor_pressing: touch_update.cursor_pressing,
            },
        ) && frame_error.is_none()
        {
            frame_error = Some(diag_err);
        }

        self.last_error = frame_error;
        self.sync_status_snapshot(visible_now, final_effective_preset, final_auto_evaded);
    }

    /// オーバーレイ基本属性（幅・不透明度・描画順・入力方式・UV 範囲・OpenVR フラグ）を反映する。
    ///
    /// 失敗時はエラー文を返し、全項目成功するまで次フレームで自動リトライする。
    fn apply_overlay_props(&mut self, width_m: f32, alpha: f32, sort_order: u32) -> Option<String> {
        if self.overlay_props_dirty {
            let props_res = self
                .backend
                .set_overlay_width_meters(width_m)
                .and_then(|()| self.backend.set_overlay_alpha(alpha))
                .and_then(|()| self.backend.set_overlay_sort_order(sort_order))
                .and_then(|()| self.backend.set_overlay_input_method_none())
                .and_then(|()| self.backend.set_overlay_texture_bounds(0.0, 0.0, 1.0, 1.0))
                .and_then(|()| {
                    self.backend
                        .set_overlay_flag(VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS as i32, true)
                })
                .and_then(|()| {
                    self.backend
                        .set_overlay_flag(VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION as i32, true)
                });
            match props_res {
                Ok(()) => {
                    self.overlay_props_dirty = false;
                    self.last_applied_sort_order = Some(sort_order);
                    None
                }
                Err(e) => Some(e.to_string()),
            }
        } else if self.last_applied_sort_order != Some(sort_order) {
            match self.backend.set_overlay_sort_order(sort_order) {
                Ok(()) => {
                    self.last_applied_sort_order = Some(sort_order);
                    None
                }
                Err(e) => Some(e.to_string()),
            }
        } else {
            None
        }
    }

    /// 視覚変化があればベースキャッシュ＋カーソル合成で再描画・転送し、
    /// カーソル専用オーバーレイの見た目・位置・表示状態を反映する。
    ///
    /// `cursor_device` / `panel_rel` はパネルを置いているデバイス番号とその相対姿勢。
    /// 失敗した場合は最初のエラー文を返す。
    #[allow(clippy::too_many_arguments)]
    fn present_panel(
        &mut self,
        now: Instant,
        touch_update: &TouchUpdate,
        visible_now: bool,
        cursor_device: Option<u32>,
        panel_rel: &Mat34,
        panel_width_m: f32,
        panel_height_m: f32,
        sort_order: u32,
    ) -> Option<String> {
        let mut frame_error: Option<String> = None;
        let hover_changed = self.last_hovered_id != touch_update.hovered_id;
        let press_changed = self.last_cursor_pressing != touch_update.cursor_pressing;
        let cursor_presence_changed =
            self.last_cursor_uv.is_some() != touch_update.cursor_uv.is_some();
        let cursor_changed = cursor_moved_enough(self.last_cursor_uv, touch_update.cursor_uv);

        if hover_changed {
            self.last_hovered_id = touch_update.hovered_id.clone();
            self.panel_dirty = true;
            self.urgent_upload = true;
        }
        // カーソル専用オーバーレイがある場合、カーソルの移動ではパネル画像を送り直さない
        let cursor_in_panel = !self.cursor_overlay_ready;
        if press_changed || cursor_presence_changed {
            self.last_cursor_pressing = touch_update.cursor_pressing;
            self.last_cursor_uv = touch_update.cursor_uv;
            if cursor_in_panel {
                self.cursor_dirty = true;
                self.urgent_upload = true;
            }
        } else if cursor_changed {
            self.last_cursor_uv = touch_update.cursor_uv;
            if cursor_in_panel {
                self.cursor_dirty = true;
            }
        }

        if self.panel_dirty || self.cached_base_panel.is_none() {
            let base = self.render_base_panel();
            self.last_targets = base.targets.clone();
            self.cached_base_panel = Some(base);
            self.panel_dirty = false;
            self.cursor_dirty = true;
            self.urgent_upload = true;
        }

        let throttle_elapsed = self
            .last_texture_upload
            .is_none_or(|prev| now.duration_since(prev) >= CURSOR_UPLOAD_INTERVAL);
        if self.cursor_dirty
            && (self.urgent_upload || throttle_elapsed)
            && let Some(base) = self.cached_base_panel.as_ref()
        {
            let composed_cursor = self.last_cursor_uv.filter(|_| cursor_in_panel);
            let upload = if let Some((u, v)) = composed_cursor {
                let composed = self.renderer.compose_with_cursor(
                    base,
                    Some((u, v)),
                    self.last_cursor_pressing,
                );
                self.backend
                    .upload_rgba_texture(base.width, base.height, &composed)
            } else {
                self.backend
                    .upload_rgba_texture(base.width, base.height, &base.rgba)
            };
            match upload {
                Ok(()) => {
                    self.cursor_dirty = false;
                    self.urgent_upload = false;
                    self.last_texture_upload = Some(now);
                }
                Err(e) => {
                    if frame_error.is_none() {
                        frame_error = Some(e.to_string());
                    }
                    self.urgent_upload = true;
                }
            }
        }

        // カーソル専用オーバーレイの見た目・位置・表示状態の反映
        if self.cursor_overlay_ready {
            let cursor_uv = touch_update.cursor_uv.filter(|_| visible_now);
            if let Err(e) = self.sync_cursor_overlay(
                cursor_uv,
                touch_update.cursor_pressing,
                cursor_device,
                panel_rel,
                panel_width_m,
                panel_height_m,
                sort_order,
            ) && frame_error.is_none()
            {
                frame_error = Some(e.to_string());
            }
        }

        frame_error
    }

    /// カーソル専用オーバーレイの見た目（押下中の色・描画順・大きさ）と位置を反映する。
    ///
    /// 見た目は変化したときだけ送り、位置はパネル上にカーソルがある間フレームごとに送る。
    #[allow(clippy::too_many_arguments)]
    fn sync_cursor_overlay(
        &mut self,
        cursor_uv: Option<(f32, f32)>,
        pressing: bool,
        device_index: Option<u32>,
        mount_rel: &Mat34,
        panel_width_m: f32,
        panel_height_m: f32,
        panel_sort_order: u32,
    ) -> Result<(), OverlayError> {
        let (Some((u, v)), Some(idx)) = (cursor_uv, device_index) else {
            return self.backend.set_cursor_pose(0, None);
        };
        let cursor_width_m = panel_width_m * (CURSOR_SPRITE_SIZE as f32 / PANEL_WIDTH as f32);
        let cursor_sort_order = panel_sort_order.saturating_add(1);
        let appearance = (pressing, cursor_sort_order, cursor_width_m.to_bits());
        if self.cursor_appearance_sent != Some(appearance) {
            let sprite = self.renderer.render_cursor_sprite(pressing);
            self.backend.set_cursor_appearance(
                CURSOR_SPRITE_SIZE,
                CURSOR_SPRITE_SIZE,
                &sprite,
                cursor_width_m,
                cursor_sort_order,
            )?;
            self.cursor_appearance_sent = Some(appearance);
        }
        let x = (u.clamp(0.0, 1.0) - 0.5) * panel_width_m;
        let y = (0.5 - v.clamp(0.0, 1.0)) * panel_height_m;
        let cursor_rel = mount_rel.mul_mat(&Mat34::from_translation(x, y, CURSOR_LIFT_M));
        self.backend.set_cursor_pose(idx, Some(&cursor_rel))
    }

    fn handle_touch_trigger(&mut self, target_id: &str) {
        if let Some(peer_id) = target_id.strip_prefix(TARGET_PEER_PREFIX) {
            let (effective_preset, _, _) = self.effective_mount_state(self.last_interaction_locked);
            let hand = effective_preset.hand_side();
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
            let (current_effective, _, _) =
                self.effective_mount_state(self.last_interaction_locked);
            let next_preset = current_effective.next();
            self.config.mount_preset = next_preset;
            self.last_effective_mount_preset = next_preset;
            self.last_auto_evaded = false;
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

    /// カーソルを除いた静的部分（背景・タブ・バッジ・ボタン・フッター）を描画する。
    fn render_base_panel(&self) -> RenderedPanel {
        if self.is_head_locked() {
            let hud = self.config.head_locked.sanitized();
            return self.renderer.render_hud_buttons(
                &self.spec,
                self.last_hovered_id.as_deref(),
                hud.idle_alpha,
            );
        }
        let (effective_preset, _, _) = self.effective_mount_state(self.last_interaction_locked);
        let ctx = RenderContext {
            spec: &self.spec,
            peers: &self.last_peer_snapshot.peers,
            active_peer_id: self.last_peer_snapshot.active_app_id.as_deref(),
            mount_preset: effective_preset,
            coexistence_mode: self.config.coexistence_mode,
            external_conflicts: &self.external_conflicts,
            hovered_id: self.last_hovered_id.as_deref(),
            cursor_uv: None,
            cursor_pressing: false,
        };
        self.renderer.render(&ctx)
    }

    fn render_current_panel(&self) -> RenderedPanel {
        let (effective_preset, _, _) = self.effective_mount_state(self.last_interaction_locked);
        let ctx = RenderContext {
            spec: &self.spec,
            peers: &self.last_peer_snapshot.peers,
            active_peer_id: self.last_peer_snapshot.active_app_id.as_deref(),
            mount_preset: effective_preset,
            coexistence_mode: self.config.coexistence_mode,
            external_conflicts: &self.external_conflicts,
            hovered_id: self.last_hovered_id.as_deref(),
            cursor_uv: self.last_cursor_uv,
            cursor_pressing: self.last_cursor_pressing,
        };
        self.renderer.render(&ctx)
    }

    fn update_diagnostics(
        &mut self,
        now: Instant,
        input: DiagnosticsFrameInput<'_>,
    ) -> Option<String> {
        if !self.config.diagnostics_enabled {
            self.cached_diagnostics_summary = None;
            self.last_diagnostics_emit = None;
            self.write_shared_diagnostics(None);
            return None;
        }

        let mut diag = OverlayDiagnostics {
            timestamp_unix_ms: now_unix_ms(),
            steamvr_connected: self.backend.is_connected(),
            backend_name: self.backend.backend_name(),
            visible: input.visible,
            configured_mount_preset: self.config.mount_preset,
            effective_mount_preset: input.effective_mount_preset,
            auto_evaded: input.auto_evaded,
            effective_sort_order: input.effective_sort_order,
            hmd_pose: input.tracking.and_then(|t| {
                t.hmd
                    .filter(Mat34::is_finite)
                    .map(|m| PoseDiagnostics::from_matrix(m.m))
            }),
            left_controller_index: input.tracking.and_then(|t| t.left_controller_index),
            right_controller_index: input.tracking.and_then(|t| t.right_controller_index),
            left_controller_pose: input.tracking.and_then(|t| {
                t.left_pose
                    .filter(Mat34::is_finite)
                    .map(|m| PoseDiagnostics::from_matrix(m.m))
            }),
            right_controller_pose: input.tracking.and_then(|t| {
                t.right_pose
                    .filter(Mat34::is_finite)
                    .map(|m| PoseDiagnostics::from_matrix(m.m))
            }),
            panel_world_pose: input
                .panel_world
                .filter(Mat34::is_finite)
                .map(|m| PoseDiagnostics::from_matrix(m.m)),
            touch_local_u: input.touch_hit.map(|hit| hit.u),
            touch_local_v: input.touch_hit.map(|hit| hit.v),
            pointer_distance_m: input.touch_hit.map(|hit| hit.distance_m),
            trigger_pressed: input.trigger_pressed,
            interaction_locked: input.interaction_locked,
            cursor_pressing: input.cursor_pressing,
            hovered_button_id: self.last_hovered_id.clone(),
            watch_distance_m: input.watch_metrics.map(|m| m.distance_m),
            watch_normal_angle_deg: input.watch_metrics.map(|m| m.normal_angle_deg),
            watch_gaze_angle_deg: input.watch_metrics.map(|m| m.gaze_angle_deg),
            external_conflicts: self.external_conflicts.clone(),
            peers: self.last_peer_snapshot.peers.clone(),
            is_active_peer: self.last_peer_snapshot.is_active,
            active_peer_id: self.last_peer_snapshot.active_app_id.clone(),
            stack_index: self.last_peer_snapshot.stack_index,
            summary: String::new(),
        };
        diag.summary = diag.format_summary();
        self.write_shared_diagnostics(Some(diag.clone()));

        let state_changed = self.last_status.visible != input.visible
            || self.last_status.auto_evaded != input.auto_evaded
            || self.last_status.effective_mount_preset != input.effective_mount_preset
            || self.last_status.external_conflicts != self.external_conflicts;
        let interval_elapsed = self
            .last_diagnostics_emit
            .is_none_or(|prev| now.duration_since(prev) >= DIAGNOSTICS_INTERVAL);

        if state_changed || interval_elapsed {
            self.cached_diagnostics_summary = Some(diag.summary.clone());
            self.last_diagnostics_emit = Some(now);
            if let Some(raw_path) = self.config.diagnostics_log_path.as_deref()
                && let Err(e) = append_diagnostics_log(raw_path, &diag)
            {
                return Some(e.to_string());
            }
        }
        None
    }

    fn sync_status_snapshot(
        &mut self,
        visible: bool,
        effective_mount_preset: MountPreset,
        auto_evaded: bool,
    ) {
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
            effective_mount_preset,
            auto_evaded,
            coexistence_mode: self.config.coexistence_mode,
            last_error: self.last_error.clone(),
            diagnostics_summary: self.cached_diagnostics_summary.clone(),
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

struct DiagnosticsFrameInput<'a> {
    visible: bool,
    effective_mount_preset: MountPreset,
    auto_evaded: bool,
    effective_sort_order: u32,
    tracking: Option<&'a crate::backend::TrackingSnapshot>,
    panel_world: Option<Mat34>,
    touch_hit: Option<PanelRayHit>,
    watch_metrics: Option<WatchGestureMetrics>,
    interaction_locked: bool,
    trigger_pressed: bool,
    cursor_pressing: bool,
}

/// 光線の起点となる姿勢と、その姿勢に加える起点オフセットを使うかどうか。
#[derive(Debug, Clone, Copy)]
struct PointerRay {
    pose: Mat34,
    /// コントローラ先端部品の姿勢を取得できず、本体姿勢に設定のオフセットを足して使う
    apply_offset: bool,
}

/// 指定した手のコントローラから光線を出す姿勢を選ぶ。
///
/// SteamVR のレーザーと同じくコントローラ先端部品（`tip`）の姿勢を優先し、
/// 取得できない機種では本体姿勢と `pointer_offset_m` を使う。
fn pointer_ray_pose(tracking: &TrackingSnapshot, hand: HandSide) -> Option<PointerRay> {
    let (tip, body) = match hand {
        HandSide::Left => (tracking.left_pointer_pose, tracking.left_pose),
        HandSide::Right => (tracking.right_pointer_pose, tracking.right_pose),
    };
    if let Some(pose) = tip.filter(Mat34::is_finite) {
        return Some(PointerRay {
            pose,
            apply_offset: false,
        });
    }
    body.filter(Mat34::is_finite).map(|pose| PointerRay {
        pose,
        apply_offset: true,
    })
}

/// 反対手コントローラの先端から前方へ伸ばした光線がパネルに当たる位置を求める。
fn pointer_hit(
    ray: &PointerRay,
    panel_world: &Mat34,
    touch: &TouchConfig,
    panel_width_m: f32,
    panel_height_m: f32,
) -> Option<PanelRayHit> {
    let o = if ray.apply_offset {
        touch.pointer_offset_m
    } else {
        [0.0, 0.0, 0.0]
    };
    let origin = ray.pose.transform_point(Vec3::new(o[0], o[1], o[2]));
    let dir = ray.pose.forward_neg_z();
    world_ray_to_panel_hit(panel_world, origin, dir, panel_width_m, panel_height_m)
}

/// パネルの見た目に関わるピア情報（生存確認の時刻以外）が変わったかどうかを返す。
fn peers_differ_visibly(a: &[PeerInfo], b: &[PeerInfo]) -> bool {
    a.len() != b.len()
        || a.iter().zip(b).any(|(x, y)| {
            x.app_id != y.app_id
                || x.display_name != y.display_name
                || x.short_label != y.short_label
                || x.accent_hex != y.accent_hex
                || x.hand != y.hand
                || x.mount_preset != y.mount_preset
        })
}

fn cursor_moved_enough(prev: Option<(f32, f32)>, next: Option<(f32, f32)>) -> bool {
    match (prev, next) {
        (None, None) => false,
        (Some((pu, pv)), Some((nu, nv))) => {
            if !pu.is_finite() || !pv.is_finite() || !nu.is_finite() || !nv.is_finite() {
                return false;
            }
            (pu - nu).abs() > 0.008 || (pv - nv).abs() > 0.008
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests;
