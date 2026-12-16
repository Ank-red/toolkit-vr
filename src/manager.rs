//! バックグラウンドワーカースレッドで動作する VR オーバーレイマネージャ。
//!
//! 60Hz トラッキング更新、腕時計チラ見判定、指してトリガーで押す操作の判定、ハプティクス通知、
//! 複数アプリ間の競合調停、および SteamVR 自動再接続を一貫管理する。

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, Prefix};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::backend::openvr::OpenVrBackend;
use crate::backend::{
    HMD_DEVICE_INDEX, OverlayBackend, TrackingSnapshot, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION,
    VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS,
};
use crate::coordinator::{CoordinationSnapshot, PeerCoordinator, now_unix_ms};
use crate::error::OverlayError;
use crate::gesture::{
    TouchTarget, TouchTracker, TouchUpdate, TriggerState, WatchGestureMetrics,
    WatchVisibilityTracker, compute_watch_gesture_metrics, is_hit_in_interaction_zone,
};
use crate::math::{
    Mat34, PanelRayHit, Vec3, compute_head_locked_layout, compute_mount_matrix,
    world_ray_to_panel_hit,
};
use crate::renderer::{
    CURSOR_SPRITE_SIZE, HUD_WIDTH, PANEL_HEIGHT, PANEL_WIDTH, PanelRenderer, RenderContext,
    RenderedPanel, TARGET_MODE_TOGGLE, TARGET_MOUNT_CYCLE, TARGET_PEER_PREFIX, hud_buttons_height,
    hud_info_height,
};
use crate::types::{
    AppIdentity, CoexistenceMode, HandSide, HudInfoPosition, MountPreset, OverlayConfig,
    OverlayDiagnostics, OverlayEvent, OverlayRuntimeStatus, PanelPlacement, PanelSpec, PeerInfo,
    PoseDiagnostics, TouchConfig,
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
/// 診断ログファイルの単一ファイル上限サイズ（10MB）。
const MAX_DIAGNOSTICS_LOG_BYTES: u64 = 10 * 1024 * 1024;
/// 診断ログローテーション時のヘッダ検証で先頭から読み取る最大バイト数。
const DIAGNOSTICS_HEADER_PROBE_BYTES: u64 = 512;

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

    /// 視界固定（HMD 基準）でパネルを置く 1 フレーム分の処理。
    ///
    /// 手首の取り合い（ピア調停・外部オーバーレイ退避・チラ見判定）には加わらず、常に表示する。
    /// ボタン群は設定で許可した手のうち光線が当たっている手で指し、その手のトリガーで押す。
    fn step_head_locked_frame(&mut self, now: Instant, tracking: &TrackingSnapshot) {
        if !self.hud_active {
            self.enter_head_locked();
        }
        let mut frame_error: Option<String> = None;

        let hud = self.config.head_locked.sanitized();
        let sort_order = self.config.sort_order;
        let buttons_width_m = hud.buttons_width_m;
        let buttons_height_m =
            buttons_width_m * (hud_buttons_height(&self.spec) as f32 / HUD_WIDTH as f32);
        let info_height_m =
            hud.info_width_m * (hud_info_height(&self.spec) as f32 / HUD_WIDTH as f32);
        let layout = compute_head_locked_layout(&hud, buttons_height_m, info_height_m);

        if let Some(e) = self.apply_overlay_props(buttons_width_m, 1.0, sort_order) {
            frame_error = Some(e);
        }

        // ボタン群の置き場所が変わったとき（および再接続直後）だけ相対姿勢を送り直す
        if self.last_mount_rel_sent != Some((HMD_DEVICE_INDEX, layout.buttons)) {
            match self
                .backend
                .set_overlay_transform_relative(HMD_DEVICE_INDEX, &layout.buttons)
            {
                Ok(()) => self.last_mount_rel_sent = Some((HMD_DEVICE_INDEX, layout.buttons)),
                Err(e) => {
                    if frame_error.is_none() {
                        frame_error = Some(e.to_string());
                    }
                }
            }
        }

        // 光線の当たり判定は、HMD の現在姿勢からボタン群のワールド姿勢を求めて行う
        let panel_world = tracking
            .hmd
            .filter(Mat34::is_finite)
            .map(|hmd| hmd.mul_mat(&layout.buttons))
            .filter(Mat34::is_finite);
        let mut touch = self.config.touch.sanitized();
        touch.ray_max_distance_m = hud.ray_max_distance_m;

        let left_pressed = if tracking.left_pose.is_some_and(|p| p.is_finite()) {
            self.hud_left_trigger.update(tracking.left_trigger)
        } else {
            self.hud_left_trigger.reset();
            false
        };
        let right_pressed = if tracking.right_pose.is_some_and(|p| p.is_finite()) {
            self.hud_right_trigger.update(tracking.right_trigger)
        } else {
            self.hud_right_trigger.reset();
            false
        };

        let hit_for = |hand: HandSide| -> Option<PanelRayHit> {
            if !hud.pointer_hand.allows(hand) {
                return None;
            }
            let pw = panel_world?;
            let ray = pointer_ray_pose(tracking, hand)?;
            pointer_hit(&ray, &pw, &touch, buttons_width_m, buttons_height_m)
                .filter(|hit| is_hit_in_interaction_zone(*hit, &touch))
        };
        let left_hit = hit_for(HandSide::Left);
        let right_hit = hit_for(HandSide::Right);

        // 両手とも当たっている場合は直前に指していた手を優先する
        let pointing_hand = match (left_hit, right_hit) {
            (Some(_), Some(_)) => Some(self.hud_pointer_hand.unwrap_or(HandSide::Right)),
            (Some(_), None) => Some(HandSide::Left),
            (None, Some(_)) => Some(HandSide::Right),
            (None, None) => None,
        };
        let prev_hand = self.hud_pointer_hand;
        if let Some(hand) = pointing_hand {
            if prev_hand != Some(hand) {
                // 操作手が切り替わった直後は、新しい手の前フレーム押下状態を TouchTracker へ同期する。
                // これにより、片手でトリガーを押し続けたまま反対手で初押しする操作が 1 回目で反応し、
                // かつパネル外からトリガーを握ったまま掃き入れた誤押下も防止できる。
                let prev_pressed = match hand {
                    HandSide::Left => self.hud_prev_left_pressed,
                    HandSide::Right => self.hud_prev_right_pressed,
                };
                self.touch.sync_trigger_pressed(prev_pressed);
            }
            self.hud_pointer_hand = Some(hand);
        }
        let hit = match pointing_hand {
            Some(HandSide::Left) => left_hit,
            Some(HandSide::Right) => right_hit,
            None => None,
        };
        let trigger_hand = pointing_hand.or(self.hud_pointer_hand);
        let trigger_pressed = match trigger_hand {
            Some(HandSide::Left) => left_pressed,
            Some(HandSide::Right) => right_pressed,
            None => false,
        };

        let visible_now = true;
        let touch_update = self.touch.update(
            hit,
            trigger_pressed,
            &self.last_targets,
            &touch,
            visible_now,
            now,
        );
        self.hud_prev_left_pressed = left_pressed;
        self.hud_prev_right_pressed = right_pressed;

        if let Some(triggered_id) = touch_update.triggered_id.as_deref() {
            let haptic_device = match trigger_hand {
                Some(HandSide::Left) => tracking.left_controller_index,
                Some(HandSide::Right) => tracking.right_controller_index,
                None => None,
            };
            if let Some(idx) = haptic_device {
                self.backend
                    .trigger_haptic_pulse(idx, touch.haptic_pulse_us);
            }
            self.handle_touch_trigger(triggered_id);
            self.urgent_upload = true;
        }

        if let Some(e) = self.present_panel(
            now,
            &touch_update,
            visible_now,
            Some(HMD_DEVICE_INDEX),
            &layout.buttons,
            buttons_width_m,
            buttons_height_m,
            sort_order,
        ) && frame_error.is_none()
        {
            frame_error = Some(e);
        }

        if let Some(e) = self.sync_info_overlay(layout.info, hud.info_width_m, hud.info_alpha)
            && frame_error.is_none()
        {
            frame_error = Some(e);
        }

        if self.last_visible_sent != Some(visible_now) {
            if let Err(e) = self.backend.set_overlay_visible(visible_now) {
                if frame_error.is_none() {
                    frame_error = Some(e.to_string());
                }
            } else {
                self.last_visible_sent = Some(visible_now);
            }
        }

        self.last_interaction_locked = false;
        if let Some(diag_err) = self.update_diagnostics(
            now,
            DiagnosticsFrameInput {
                visible: visible_now,
                effective_mount_preset: self.config.mount_preset,
                auto_evaded: false,
                effective_sort_order: sort_order,
                tracking: Some(tracking),
                panel_world,
                touch_hit: hit,
                watch_metrics: None,
                interaction_locked: hit.is_some(),
                trigger_pressed,
                cursor_pressing: touch_update.cursor_pressing,
            },
        ) && frame_error.is_none()
        {
            frame_error = Some(diag_err);
        }

        self.last_error = frame_error;
        self.sync_status_snapshot(visible_now, self.config.mount_preset, false);
    }

    /// 視界固定へ切り替えたときの初期化。手首の取り合い（ピア登録）から抜ける。
    fn enter_head_locked(&mut self) {
        self.coordinator.cleanup();
        self.last_peer_snapshot = CoordinationSnapshot {
            peers: Vec::new(),
            active_app_id: None,
            is_active: true,
            stack_index: 0,
        };
        self.visibility.reset();
        self.touch = TouchTracker::new();
        self.trigger.reset();
        self.hud_left_trigger.reset();
        self.hud_right_trigger.reset();
        self.hud_prev_left_pressed = false;
        self.hud_prev_right_pressed = false;
        self.hud_pointer_hand = None;
        self.last_interaction_locked = false;
        self.last_auto_evaded = false;
        self.last_effective_mount_preset = self.config.mount_preset;
        self.last_mount_rel_sent = None;
        self.overlay_props_dirty = true;
        self.panel_dirty = true;
        self.info_dirty = true;
        self.hud_active = true;
    }

    /// 視界固定から手首へ戻したときの後始末。情報欄を隠し、手首用の設定を送り直させる。
    fn leave_head_locked(&mut self) {
        if self.last_info_pose_sent.is_some() {
            match self.backend.set_info_pose(HMD_DEVICE_INDEX, None) {
                Ok(()) => self.last_info_pose_sent = None,
                Err(e) => self.last_error = Some(e.to_string()),
            }
        }
        self.touch = TouchTracker::new();
        self.hud_left_trigger.reset();
        self.hud_right_trigger.reset();
        self.hud_prev_left_pressed = false;
        self.hud_prev_right_pressed = false;
        self.hud_pointer_hand = None;
        self.last_mount_rel_sent = None;
        self.overlay_props_dirty = true;
        self.panel_dirty = true;
        self.hud_active = false;
    }

    /// 視界固定時の情報欄オーバーレイを作成し、画像と HMD 基準姿勢を反映する。
    ///
    /// `rel` が `None`（情報欄を表示しない設定）の場合は非表示にする。
    fn sync_info_overlay(
        &mut self,
        rel: Option<Mat34>,
        width_m: f32,
        alpha: f32,
    ) -> Option<String> {
        let mut error = None;
        if self.info_overlay_ready.is_none() {
            let key = format!("toolkit-vr.{}.info", self.identity.app_id);
            let name = format!("{} info", self.identity.display_name);
            let ready = match self.backend.ensure_info_overlay(&key, &name) {
                Ok(ready) => ready,
                Err(e) => {
                    error = Some(e.to_string());
                    false
                }
            };
            self.info_overlay_ready = Some(ready);
        }
        if self.info_overlay_ready != Some(true) {
            return error;
        }

        let Some(rel) = rel else {
            if self.last_info_pose_sent.is_some() {
                match self.backend.set_info_pose(HMD_DEVICE_INDEX, None) {
                    Ok(()) => self.last_info_pose_sent = None,
                    Err(e) => return Some(e.to_string()),
                }
            }
            return error;
        };

        if self.info_dirty {
            let info = self.renderer.render_hud_info(&self.spec, alpha);
            match self.backend.set_info_appearance(
                info.width,
                info.height,
                &info.rgba,
                width_m,
                self.config.sort_order,
            ) {
                Ok(()) => self.info_dirty = false,
                Err(e) => return Some(e.to_string()),
            }
        }
        if self.last_info_pose_sent != Some(rel) {
            match self.backend.set_info_pose(HMD_DEVICE_INDEX, Some(&rel)) {
                Ok(()) => self.last_info_pose_sent = Some(rel),
                Err(e) => return Some(e.to_string()),
            }
        }
        error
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

/// 視界固定時のボタン群と情報欄を、設定した位置関係どおりに並べたプレビュー画像を描く。
fn render_head_locked_preview(
    renderer: &PanelRenderer,
    spec: &PanelSpec,
    config: &OverlayConfig,
    hovered_id: Option<&str>,
) -> RenderedPanel {
    let hud = config.head_locked.sanitized();
    let buttons = renderer.render_hud_buttons(spec, hovered_id, hud.idle_alpha);
    let info = (hud.info_position != HudInfoPosition::Hidden)
        .then(|| renderer.render_hud_info(spec, hud.info_alpha));
    renderer.compose_hud_preview(&buttons, info.as_ref(), hud.side, hud.info_position)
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

fn append_diagnostics_log(raw_path: &str, diag: &OverlayDiagnostics) -> Result<(), OverlayError> {
    append_diagnostics_log_with_limit(raw_path, diag, MAX_DIAGNOSTICS_LOG_BYTES)
}

fn append_diagnostics_log_with_limit(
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
mod tests {
    use super::*;
    use crate::backend::{NullBackend, TrackingSnapshot};
    use crate::math::Mat34;
    use crate::types::{ButtonStyle, CustomOffset, MountPreset, OverlayButton, StatusBadge};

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
        config.touch.pointer_offset_m = [0.0, 0.0, 0.0];

        // 左コントローラ基準のパネルを算出し、右手コントローラを 10cm 手前からボタンへ向ける
        let left_pose = Mat34::from_translation(0.0, 1.2, -0.4);
        let panel_h = config.width_m * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
        let mount_rel = compute_mount_matrix(
            MountPreset::LeftInnerWrist,
            &config.custom_offset,
            0,
            panel_h,
        );
        let panel_world = left_pose.mul_mat(&mount_rel);

        // 単一ボタンの中央（u=0.5, v≈0.34）付近を指してトリガーを引く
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
        let pointer_pose = panel_world.mul_mat(&Mat34::from_translation(local_x, local_y, 0.10));

        let tracking = TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.5, 0.0)),
            left_controller_index: Some(1),
            right_controller_index: Some(2),
            left_pose: Some(left_pose),
            right_pose: Some(pointer_pose),
            right_trigger: 1.0,
            ..TrackingSnapshot::default()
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
        assert!(pressed, "expected record_point trigger press");

        let png = handle.render_preview_png().expect("preview png");
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);

        handle.stop();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    /// 決定論的フレーム検証用の可変モックバックエンド。
    struct MockBackend {
        connected: bool,
        tracking: TrackingSnapshot,
        external_conflicts: Vec<String>,
        fail_props_remaining: u32,
        props_calls: u32,
        upload_calls: u32,
        applied_sort_orders: Vec<u32>,
        applied_flags: Vec<(i32, bool)>,
        last_transform: Option<Mat34>,
        transform_calls: u32,
        haptic_calls: u32,
        cursor_appearance_calls: u32,
        cursor_visible: bool,
        last_transform_device: Option<u32>,
        haptic_devices: Vec<u32>,
        info_supported: bool,
        info_appearance_calls: u32,
        info_pose: Option<Mat34>,
        last_alpha: Option<f32>,
    }

    impl MockBackend {
        fn new(tracking: TrackingSnapshot) -> Self {
            Self {
                connected: true,
                tracking,
                external_conflicts: Vec::new(),
                fail_props_remaining: 0,
                props_calls: 0,
                upload_calls: 0,
                applied_sort_orders: Vec::new(),
                applied_flags: Vec::new(),
                last_transform: None,
                transform_calls: 0,
                haptic_calls: 0,
                cursor_appearance_calls: 0,
                cursor_visible: false,
                last_transform_device: None,
                haptic_devices: Vec::new(),
                info_supported: true,
                info_appearance_calls: 0,
                info_pose: None,
                last_alpha: None,
            }
        }
    }

    impl OverlayBackend for MockBackend {
        fn backend_name(&self) -> String {
            "MockBackend".to_string()
        }

        fn is_connected(&self) -> bool {
            self.connected
        }

        fn try_connect(&mut self, _dll_override: Option<&str>) -> Result<(), OverlayError> {
            self.connected = true;
            Ok(())
        }

        fn disconnect(&mut self) {
            self.connected = false;
        }

        fn ensure_overlay(&mut self, _key: &str, _name: &str) -> Result<(), OverlayError> {
            Ok(())
        }

        fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError> {
            Ok(self.tracking.clone())
        }

        fn set_overlay_transform_relative(
            &mut self,
            device_index: u32,
            transform: &Mat34,
        ) -> Result<(), OverlayError> {
            self.last_transform = Some(*transform);
            self.last_transform_device = Some(device_index);
            self.transform_calls += 1;
            Ok(())
        }

        fn set_overlay_width_meters(&mut self, _width_m: f32) -> Result<(), OverlayError> {
            self.props_calls += 1;
            if self.fail_props_remaining > 0 {
                self.fail_props_remaining -= 1;
                return Err(OverlayError::OpenVrOverlay {
                    op: "SetOverlayWidthInMeters",
                    code: 10,
                });
            }
            Ok(())
        }

        fn set_overlay_alpha(&mut self, alpha: f32) -> Result<(), OverlayError> {
            self.last_alpha = Some(alpha);
            Ok(())
        }

        fn set_overlay_sort_order(&mut self, sort_order: u32) -> Result<(), OverlayError> {
            self.applied_sort_orders.push(sort_order);
            Ok(())
        }

        fn set_overlay_flag(&mut self, flag: i32, enabled: bool) -> Result<(), OverlayError> {
            self.applied_flags.push((flag, enabled));
            Ok(())
        }

        fn set_overlay_visible(&mut self, _visible: bool) -> Result<(), OverlayError> {
            Ok(())
        }

        fn upload_rgba_texture(
            &mut self,
            _width: u32,
            _height: u32,
            _rgba: &[u8],
        ) -> Result<(), OverlayError> {
            self.upload_calls += 1;
            Ok(())
        }

        fn trigger_haptic_pulse(&mut self, device_index: u32, _duration_us: u16) {
            self.haptic_calls += 1;
            self.haptic_devices.push(device_index);
        }

        fn ensure_info_overlay(&mut self, _key: &str, _name: &str) -> Result<bool, OverlayError> {
            Ok(self.info_supported)
        }

        fn set_info_appearance(
            &mut self,
            _width: u32,
            _height: u32,
            _rgba: &[u8],
            _width_m: f32,
            _sort_order: u32,
        ) -> Result<(), OverlayError> {
            self.info_appearance_calls += 1;
            Ok(())
        }

        fn set_info_pose(
            &mut self,
            _device_index: u32,
            transform: Option<&Mat34>,
        ) -> Result<(), OverlayError> {
            self.info_pose = transform.copied();
            Ok(())
        }

        fn set_cursor_appearance(
            &mut self,
            _width: u32,
            _height: u32,
            _rgba: &[u8],
            _width_m: f32,
            _sort_order: u32,
        ) -> Result<(), OverlayError> {
            self.cursor_appearance_calls += 1;
            Ok(())
        }

        fn set_cursor_pose(
            &mut self,
            _device_index: u32,
            transform: Option<&Mat34>,
        ) -> Result<(), OverlayError> {
            self.cursor_visible = transform.is_some();
            Ok(())
        }

        fn detect_external_overlays(&mut self, _extra_keys: &[String]) -> Vec<String> {
            self.external_conflicts.clone()
        }
    }

    fn make_test_worker(
        tag: &str,
        config: OverlayConfig,
        backend: MockBackend,
    ) -> (
        OverlayWorker<MockBackend, impl Fn(OverlayEvent)>,
        std::path::PathBuf,
    ) {
        let dir_name = format!("toolkit_vr_worker_{tag}_{}", std::process::id());
        let test_dir = std::env::temp_dir().join(dir_name);
        let _ = std::fs::remove_dir_all(&test_dir);

        let identity = AppIdentity {
            app_id: format!("test-{tag}"),
            display_name: "Test".to_string(),
            short_label: "Test".to_string(),
            accent_hex: "#006494".to_string(),
        };
        let spec = PanelSpec {
            title: "Test".to_string(),
            subtitle: "Sub".to_string(),
            accent_hex: "#006494".to_string(),
            badges: Vec::new(),
            buttons: vec![OverlayButton {
                id: "action".to_string(),
                label: "Action".to_string(),
                sub_label: None,
                style: ButtonStyle::Primary,
                active: false,
                enabled: true,
            }],
            footer_note: None,
        };
        let mut cfg = config;
        cfg.peer_dir = Some(test_dir.to_string_lossy().to_string());
        let coordinator =
            PeerCoordinator::new(identity.clone(), cfg.peer_dir.as_deref()).expect("coord");
        let initial_status = OverlayRuntimeStatus {
            running: true,
            steamvr_connected: true,
            backend_name: backend.backend_name(),
            visible: false,
            is_active_peer: true,
            active_peer_id: Some(identity.app_id.clone()),
            peers: Vec::new(),
            external_conflicts: Vec::new(),
            hovered_button_id: None,
            mount_preset: cfg.mount_preset,
            effective_mount_preset: cfg.mount_preset,
            auto_evaded: false,
            coexistence_mode: cfg.coexistence_mode,
            last_error: None,
            diagnostics_summary: None,
        };
        let shared_status = Arc::new(RwLock::new(initial_status.clone()));
        let shared_diagnostics = Arc::new(RwLock::new(None));
        let initial_mount_preset = cfg.mount_preset;
        let renderer = PanelRenderer::new();
        let mut worker = OverlayWorker {
            identity,
            spec,
            config: cfg,
            backend,
            renderer,
            coordinator,
            visibility: WatchVisibilityTracker::new(),
            touch: TouchTracker::new(),
            trigger: TriggerState::new(),
            on_event: |_| {},
            shared_status,
            shared_diagnostics,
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
        let base = worker.render_base_panel();
        worker.last_targets = base.targets.clone();
        worker.cached_base_panel = Some(base);
        (worker, test_dir)
    }

    #[test]
    fn props_failure_records_last_error_and_retries_until_success() {
        let mut backend = MockBackend::new(TrackingSnapshot::default());
        backend.fail_props_remaining = 1;
        let (mut worker, test_dir) =
            make_test_worker("props_retry", OverlayConfig::default(), backend);
        let t0 = Instant::now();

        // 1 フレーム目: SetOverlayWidthInMeters が失敗 -> last_error 記録、dirty 維持
        worker.step_frame(t0);
        assert!(worker.overlay_props_dirty);
        assert!(
            worker
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("SetOverlayWidthInMeters"))
        );

        // 2 フレーム目: 自動リトライが成功 -> dirty クリア、last_error クリア
        worker.step_frame(t0 + Duration::from_millis(16));
        assert!(!worker.overlay_props_dirty);
        assert!(worker.last_error.is_none());
        assert_eq!(worker.backend.props_calls, 2);

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn controller_lost_resets_watch_visibility_tracker() {
        // 腕時計を覗き込む姿勢（可視になる）
        let left_ctrl =
            Mat34::from_translation_euler_deg(Vec3::new(0.0, 1.38, -0.35), 0.0, -90.0, 0.0);
        let tracking = TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.60, 0.0)),
            left_controller_index: Some(1),
            right_controller_index: None,
            left_pose: Some(left_ctrl),
            right_pose: None,
            ..TrackingSnapshot::default()
        };
        let (mut worker, test_dir) = make_test_worker(
            "lost_reset",
            OverlayConfig::default(),
            MockBackend::new(tracking),
        );
        let t0 = Instant::now();

        worker.step_frame(t0);
        assert!(worker.visibility.is_visible());

        // 装着コントローラロスト -> visibility がリセットされる
        worker.backend.tracking.left_pose = None;
        worker.step_frame(t0 + Duration::from_millis(16));
        assert!(!worker.visibility.is_visible());

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn cursor_only_updates_throttle_to_20hz_and_press_uploads_immediately() {
        let mut config = OverlayConfig::default();
        config.watch_gesture.enabled = false;
        config.touch.pointer_offset_m = [0.0, 0.0, 0.0];

        let left_pose = Mat34::from_translation(0.0, 1.2, -0.4);
        let panel_w = config.width_m;
        let panel_h = panel_w * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
        let mount_rel = compute_mount_matrix(
            MountPreset::LeftInnerWrist,
            &config.custom_offset,
            0,
            panel_h,
        );
        let panel_world = left_pose.mul_mat(&mount_rel);

        let touch_at = |u: f32, v: f32, dist: f32| {
            let lx = (u - 0.5) * panel_w;
            let ly = (0.5 - v) * panel_h;
            panel_world.mul_mat(&Mat34::from_translation(lx, ly, dist))
        };

        // 初期ホバー位置（ボタン外・パネル内の上部余白 u=0.20, v=0.05 を 10cm 手前から指す）
        let tracking = TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.5, 0.0)),
            left_controller_index: Some(1),
            right_controller_index: Some(2),
            left_pose: Some(left_pose),
            right_pose: Some(touch_at(0.20, 0.05, 0.10)),
            ..TrackingSnapshot::default()
        };
        let (mut worker, test_dir) =
            make_test_worker("throttle", config, MockBackend::new(tracking));
        let t0 = Instant::now();

        // 1 フレーム目: 初回転送
        worker.step_frame(t0);
        assert_eq!(worker.backend.upload_calls, 1);

        // 16ms 後にカーソルだけ大きく移動 -> 50ms 未満なのでスロットルされ転送されない
        worker.backend.tracking.right_pose = Some(touch_at(0.35, 0.05, 0.10));
        worker.step_frame(t0 + Duration::from_millis(16));
        assert_eq!(worker.backend.upload_calls, 1);

        // 55ms 後（50ms 間隔経過）-> 2 回目の転送が行われる
        worker.backend.tracking.right_pose = Some(touch_at(0.45, 0.05, 0.10));
        worker.step_frame(t0 + Duration::from_millis(55));
        assert_eq!(worker.backend.upload_calls, 2);

        // さらに 16ms 後（スロットル期間内）にトリガーを引く -> 即時転送される
        worker.backend.tracking.right_trigger = 1.0;
        worker.step_frame(t0 + Duration::from_millis(71));
        assert_eq!(worker.backend.upload_calls, 3);

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    /// 腕時計判定を切り、右手で左手首パネルを 10cm 手前から指すテスト用の構成を作る。
    fn pointer_test_setup() -> (OverlayConfig, Mat34, f32, f32) {
        let mut config = OverlayConfig::default();
        config.watch_gesture.enabled = false;
        config.touch.pointer_offset_m = [0.0, 0.0, 0.0];
        let left_pose = Mat34::from_translation(0.0, 1.2, -0.4);
        let panel_w = config.width_m;
        let panel_h = panel_w * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
        let mount_rel = compute_mount_matrix(
            MountPreset::LeftInnerWrist,
            &config.custom_offset,
            0,
            panel_h,
        );
        (config, left_pose.mul_mat(&mount_rel), panel_w, panel_h)
    }

    fn pointer_tracking(left_pose: Mat34, right_pose: Mat34) -> TrackingSnapshot {
        TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.5, 0.0)),
            left_controller_index: Some(1),
            right_controller_index: Some(2),
            left_pose: Some(left_pose),
            right_pose: Some(right_pose),
            ..TrackingSnapshot::default()
        }
    }

    fn head_locked_config(info_position: HudInfoPosition) -> OverlayConfig {
        let mut config = OverlayConfig {
            placement: PanelPlacement::HeadLocked,
            ..OverlayConfig::default()
        };
        config.head_locked.info_position = info_position;
        config.touch.pointer_offset_m = [0.0, 0.0, 0.0];
        config
    }

    /// 視界固定時のボタン群（ボタン 1 個）のワールド姿勢と縦横寸法を返す。
    fn head_locked_panel(
        config: &OverlayConfig,
        hmd: &Mat34,
        spec: &PanelSpec,
    ) -> (Mat34, f32, f32) {
        let hud = config.head_locked.sanitized();
        let w = hud.buttons_width_m;
        let h = w * (hud_buttons_height(spec) as f32 / HUD_WIDTH as f32);
        let ih = hud.info_width_m * (hud_info_height(spec) as f32 / HUD_WIDTH as f32);
        let layout = compute_head_locked_layout(&hud, h, ih);
        (hmd.mul_mat(&layout.buttons), w, h)
    }

    #[test]
    fn head_locked_panel_follows_head_and_leaves_wrist_coordination() {
        let config = head_locked_config(HudInfoPosition::Above);
        let tracking = pointer_tracking(
            Mat34::from_translation(-0.2, 1.0, -0.3),
            Mat34::from_translation(0.2, 1.0, -0.3),
        );
        let (mut worker, test_dir) = make_test_worker(
            "head_locked_follow",
            config.clone(),
            MockBackend::new(tracking),
        );
        worker.step_frame(Instant::now());

        // ボタン群は HMD 基準で置かれ、情報欄も表示される
        assert_eq!(worker.backend.last_transform_device, Some(HMD_DEVICE_INDEX));
        let hud = config.head_locked.sanitized();
        let bh = hud.buttons_width_m * (hud_buttons_height(&worker.spec) as f32 / HUD_WIDTH as f32);
        let ih = hud.info_width_m * (hud_info_height(&worker.spec) as f32 / HUD_WIDTH as f32);
        let layout = compute_head_locked_layout(&hud, bh, ih);
        assert_eq!(worker.backend.last_transform, Some(layout.buttons));
        assert_eq!(worker.backend.info_pose, layout.info);
        assert_eq!(worker.backend.info_appearance_calls, 1);
        // 透明度は画像側で付けるため、オーバーレイ全体の不透明度は 1.0
        assert_eq!(worker.backend.last_alpha, Some(1.0));
        assert!(worker.last_status.visible);
        assert!(worker.last_peer_snapshot.peers.is_empty());

        // 内容が変わらなければ情報欄の画像は送り直さない
        worker.step_frame(Instant::now());
        assert_eq!(worker.backend.info_appearance_calls, 1);

        // 情報欄を表示しない設定にすると隠す
        let mut hidden = config.clone();
        hidden.head_locked.info_position = HudInfoPosition::Hidden;
        worker.handle_command(WorkerCommand::UpdateConfig(hidden));
        worker.step_frame(Instant::now());
        assert!(worker.backend.info_pose.is_none());

        // 情報欄を表示したまま手首へ戻すと、情報欄を隠して手首のコントローラ基準へ戻る
        worker.handle_command(WorkerCommand::UpdateConfig(config.clone()));
        worker.step_frame(Instant::now());
        assert!(worker.backend.info_pose.is_some());
        let wrist = OverlayConfig {
            placement: PanelPlacement::Wrist,
            ..config
        };
        worker.handle_command(WorkerCommand::UpdateConfig(wrist));
        worker.step_frame(Instant::now());
        assert!(worker.backend.info_pose.is_none());
        assert_eq!(worker.backend.last_transform_device, Some(1));
        assert!(!worker.hud_active);

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn head_locked_buttons_press_with_either_hand_unless_restricted() {
        let config = head_locked_config(HudInfoPosition::OppositeSide);
        let hmd = Mat34::from_translation(0.0, 1.5, 0.0);
        let idle_left = Mat34::from_translation(-0.2, 1.0, -0.3);
        let idle_right = Mat34::from_translation(0.2, 1.0, -0.3);
        let (mut worker, test_dir) = make_test_worker(
            "head_locked_press",
            config.clone(),
            MockBackend::new(pointer_tracking(idle_left, idle_right)),
        );
        let (panel_world, w, h) = head_locked_panel(&config, &hmd, &worker.spec);
        // パネルの正面 0.5m から、パネル上の (u, v) を真っ直ぐ指す姿勢
        let aim = |u: f32, v: f32| {
            panel_world.mul_mat(&Mat34::from_translation((u - 0.5) * w, (0.5 - v) * h, 0.5))
        };
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        worker.step_frame(t0);

        // 左手で指してトリガーを引くと、左手が振動して押される
        worker.backend.tracking.left_pose = Some(aim(0.5, 0.5));
        worker.step_frame(ms(16));
        assert_eq!(worker.last_hovered_id.as_deref(), Some("action"));
        worker.backend.tracking.left_trigger = 1.0;
        worker.step_frame(ms(32));
        assert_eq!(worker.backend.haptic_devices, vec![1]);

        // 右手で指してもトリガーを引くと押せる
        worker.backend.tracking.left_trigger = 0.0;
        worker.backend.tracking.left_pose = Some(idle_left);
        worker.backend.tracking.right_pose = Some(aim(0.5, 0.5));
        worker.step_frame(ms(500));
        worker.backend.tracking.right_trigger = 1.0;
        worker.step_frame(ms(516));
        assert_eq!(worker.backend.haptic_devices, vec![1, 2]);

        // 右手だけに限定すると、左手では押せない
        let mut right_only = config.clone();
        right_only.head_locked.pointer_hand = crate::types::PointerHand::Right;
        worker.handle_command(WorkerCommand::UpdateConfig(right_only));
        worker.backend.tracking.right_trigger = 0.0;
        worker.backend.tracking.right_pose = Some(idle_right);
        worker.backend.tracking.left_pose = Some(aim(0.5, 0.5));
        worker.step_frame(ms(1000));
        worker.backend.tracking.left_trigger = 1.0;
        worker.step_frame(ms(1016));
        assert_eq!(worker.backend.haptic_devices, vec![1, 2]);
        assert!(worker.last_hovered_id.is_none());

        // ボタン群の外を指してトリガーを引いても押されない
        worker.backend.tracking.left_trigger = 0.0;
        worker.backend.tracking.right_pose = Some(aim(1.8, 0.5));
        worker.step_frame(ms(1500));
        worker.backend.tracking.right_trigger = 1.0;
        worker.step_frame(ms(1516));
        assert_eq!(worker.backend.haptic_devices, vec![1, 2]);

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn head_locked_left_hand_first_pull_triggers_while_right_trigger_is_held() {
        let config = head_locked_config(HudInfoPosition::Above);
        let hmd = Mat34::from_translation(0.0, 1.5, 0.0);
        let idle_left = Mat34::from_translation(-0.2, 1.0, -0.3);
        let idle_right = Mat34::from_translation(0.2, 1.0, -0.3);
        let (mut worker, test_dir) = make_test_worker(
            "head_locked_two_hands",
            config.clone(),
            MockBackend::new(pointer_tracking(idle_left, idle_right)),
        );
        let (panel_world, w, h) = head_locked_panel(&config, &hmd, &worker.spec);
        let aim = |u: f32, v: f32| {
            panel_world.mul_mat(&Mat34::from_translation((u - 0.5) * w, (0.5 - v) * h, 0.5))
        };
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        worker.step_frame(t0);

        // 右手で指してトリガーを引き、そのまま右トリガーを押し続ける
        worker.backend.tracking.right_pose = Some(aim(0.5, 0.5));
        worker.step_frame(ms(16));
        worker.backend.tracking.right_trigger = 1.0;
        worker.step_frame(ms(32));
        assert_eq!(worker.backend.haptic_devices, vec![2]);

        // 右トリガーを握ったまま右手を外し、左手でボタンを指して左トリガーを引く（1 回目で押せること）
        worker.backend.tracking.right_pose = Some(idle_right);
        worker.backend.tracking.left_pose = Some(aim(0.5, 0.5));
        worker.step_frame(ms(500));
        worker.backend.tracking.left_trigger = 1.0;
        worker.step_frame(ms(516));
        assert_eq!(worker.backend.haptic_devices, vec![2, 1]);

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn head_locked_held_trigger_swept_onto_button_does_not_trigger() {
        let config = head_locked_config(HudInfoPosition::Above);
        let hmd = Mat34::from_translation(0.0, 1.5, 0.0);
        let idle_left = Mat34::from_translation(-0.2, 1.0, -0.3);
        let idle_right = Mat34::from_translation(0.2, 1.0, -0.3);
        let (mut worker, test_dir) = make_test_worker(
            "head_locked_sweep",
            config.clone(),
            MockBackend::new(pointer_tracking(idle_left, idle_right)),
        );
        let (panel_world, w, h) = head_locked_panel(&config, &hmd, &worker.spec);
        let aim = |u: f32, v: f32| {
            panel_world.mul_mat(&Mat34::from_translation((u - 0.5) * w, (0.5 - v) * h, 0.5))
        };
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        worker.step_frame(t0);

        // パネル外で左トリガーを引いたままにする
        worker.backend.tracking.left_trigger = 1.0;
        worker.step_frame(ms(16));
        assert!(worker.backend.haptic_devices.is_empty());

        // 握ったままボタン上へ光線を掃き入れても誤発火しないこと
        worker.backend.tracking.left_pose = Some(aim(0.5, 0.5));
        worker.step_frame(ms(32));
        assert_eq!(worker.last_hovered_id.as_deref(), Some("action"));
        assert!(worker.backend.haptic_devices.is_empty());

        // 一度離してから引き直せば正常に押下されること
        worker.backend.tracking.left_trigger = 0.0;
        worker.step_frame(ms(48));
        worker.backend.tracking.left_trigger = 1.0;
        worker.step_frame(ms(64));
        assert_eq!(worker.backend.haptic_devices, vec![1]);

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn switch_active_peer_is_ignored_while_head_locked() {
        let config = head_locked_config(HudInfoPosition::Above);
        let tracking = pointer_tracking(
            Mat34::from_translation(-0.2, 1.0, -0.3),
            Mat34::from_translation(0.2, 1.0, -0.3),
        );
        let (mut worker, test_dir) = make_test_worker(
            "head_locked_no_peer_switch",
            config,
            MockBackend::new(tracking),
        );
        worker.step_frame(Instant::now());

        let before_active = worker.last_peer_snapshot.active_app_id.clone();
        let before_files: Vec<_> = std::fs::read_dir(&test_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .collect();

        worker.handle_command(WorkerCommand::SwitchActivePeer("other-app".to_string()));

        assert_eq!(worker.last_peer_snapshot.active_app_id, before_active);
        let after_files: Vec<_> = std::fs::read_dir(&test_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        assert_eq!(before_files.len(), after_files.len());

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn head_locked_static_preview_places_info_as_configured() {
        let spec = PanelSpec {
            title: "Next".to_string(),
            subtitle: String::new(),
            accent_hex: "#006494".to_string(),
            badges: vec![crate::types::StatusBadge {
                label: "予定".to_string(),
                value: "12:34".to_string(),
                tone: crate::types::BadgeTone::Info,
            }],
            buttons: vec![OverlayButton {
                id: "a".to_string(),
                label: "A".to_string(),
                sub_label: None,
                style: ButtonStyle::Primary,
                active: false,
                enabled: true,
            }],
            footer_note: None,
        };
        let decode = |png_bytes: Vec<u8>| {
            let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
            let reader = decoder.read_info().expect("png");
            let info = reader.info();
            (info.width, info.height)
        };
        let bh = hud_buttons_height(&spec);
        let ih = hud_info_height(&spec);

        let above = VrOverlayManager::render_static_preview(
            &spec,
            &head_locked_config(HudInfoPosition::Above),
        )
        .expect("above");
        let (w, h) = decode(above);
        assert_eq!(w, HUD_WIDTH);
        assert!(h > bh + ih, "縦に並ぶ (h={h})");

        let opposite = VrOverlayManager::render_static_preview(
            &spec,
            &head_locked_config(HudInfoPosition::OppositeSide),
        )
        .expect("opposite");
        let (w, h) = decode(opposite);
        assert!(w > HUD_WIDTH * 2, "左右に並ぶ (w={w})");
        assert_eq!(h, bh.max(ih));

        let hidden = VrOverlayManager::render_static_preview(
            &spec,
            &head_locked_config(HudInfoPosition::Hidden),
        )
        .expect("hidden");
        assert_eq!(decode(hidden), (HUD_WIDTH, bh));
    }

    #[test]
    fn pointer_ray_prefers_controller_tip_and_falls_back_to_body_with_offset() {
        let (config, panel_world, panel_w, panel_h) = pointer_test_setup();
        let mut touch = config.touch.sanitized();
        touch.pointer_offset_m = [0.0, 0.0, -0.05];
        // 本体はパネルと無関係な場所を向き、先端部品だけがパネル中央を指している
        let body = Mat34::from_translation(5.0, 5.0, 5.0);
        let tip = panel_world.mul_mat(&Mat34::from_translation(0.0, 0.0, 0.10));
        let mut tracking = pointer_tracking(Mat34::identity(), body);
        tracking.right_pointer_pose = Some(tip);

        let ray = pointer_ray_pose(&tracking, HandSide::Right).expect("tip ray");
        assert!(!ray.apply_offset);
        let hit = pointer_hit(&ray, &panel_world, &touch, panel_w, panel_h).expect("hit");
        assert!((hit.u - 0.5).abs() < 1e-3 && (hit.v - 0.5).abs() < 1e-3);
        assert!((hit.distance_m - 0.10).abs() < 1e-3);

        // 先端部品を取れない場合は本体姿勢に起点オフセットを足して使う
        tracking.right_pointer_pose = None;
        tracking.right_pose = Some(tip);
        let ray = pointer_ray_pose(&tracking, HandSide::Right).expect("body ray");
        assert!(ray.apply_offset);
        let hit = pointer_hit(&ray, &panel_world, &touch, panel_w, panel_h).expect("hit");
        assert!((hit.distance_m - 0.05).abs() < 1e-3);
    }

    #[test]
    fn pointing_alone_never_presses_and_trigger_presses_once_per_pull() {
        let (config, panel_world, panel_w, panel_h) = pointer_test_setup();
        let left_pose = Mat34::from_translation(0.0, 1.2, -0.4);
        let aim = |u: f32, v: f32| {
            let lx = (u - 0.5) * panel_w;
            let ly = (0.5 - v) * panel_h;
            panel_world.mul_mat(&Mat34::from_translation(lx, ly, 0.10))
        };
        let tracking = pointer_tracking(left_pose, aim(0.05, 0.02));
        let (mut worker, test_dir) =
            make_test_worker("pointer_press", config, MockBackend::new(tracking));
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        worker.step_frame(t0);

        let target = worker
            .last_targets
            .iter()
            .find(|t| t.id == "action")
            .cloned()
            .expect("action target");
        let (bu, bv) = (
            (target.u_min + target.u_max) * 0.5,
            (target.v_min + target.v_max) * 0.5,
        );

        // ボタンを指し続けるだけでは押されない
        worker.backend.tracking.right_pose = Some(aim(bu, bv));
        for i in 1..20 {
            worker.step_frame(ms(16 * i));
        }
        assert_eq!(worker.last_hovered_id.as_deref(), Some("action"));
        assert_eq!(worker.backend.haptic_calls, 0);

        // トリガーを引くと 1 回だけ押される（引いたままでは繰り返さない）
        worker.backend.tracking.right_trigger = 1.0;
        worker.step_frame(ms(400));
        worker.step_frame(ms(416));
        worker.step_frame(ms(900));
        assert_eq!(worker.backend.haptic_calls, 1);

        // 離して引き直すと再び押される
        worker.backend.tracking.right_trigger = 0.0;
        worker.step_frame(ms(950));
        worker.backend.tracking.right_trigger = 1.0;
        worker.step_frame(ms(1000));
        assert_eq!(worker.backend.haptic_calls, 2);

        // パネルの外でトリガーを引いたままボタンへ重ねても押されない
        worker.backend.tracking.right_trigger = 0.0;
        worker.step_frame(ms(1400));
        worker.backend.tracking.right_pose = Some(aim(1.6, bv));
        worker.backend.tracking.right_trigger = 1.0;
        worker.step_frame(ms(1420));
        worker.backend.tracking.right_pose = Some(aim(bu, bv));
        worker.step_frame(ms(1440));
        assert_eq!(worker.backend.haptic_calls, 2);

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn cursor_overlay_moves_without_resending_panel_image_or_pose() {
        let (config, panel_world, panel_w, panel_h) = pointer_test_setup();
        let left_pose = Mat34::from_translation(0.0, 1.2, -0.4);
        let aim = |u: f32, v: f32| {
            let lx = (u - 0.5) * panel_w;
            let ly = (0.5 - v) * panel_h;
            panel_world.mul_mat(&Mat34::from_translation(lx, ly, 0.10))
        };
        let tracking = pointer_tracking(left_pose, aim(0.10, 0.03));
        let (mut worker, test_dir) =
            make_test_worker("cursor_overlay", config, MockBackend::new(tracking));
        worker.cursor_overlay_ready = true;
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);

        worker.step_frame(t0);
        assert_eq!(worker.backend.upload_calls, 1);
        assert_eq!(worker.backend.transform_calls, 1);
        assert!(worker.backend.cursor_visible);
        assert_eq!(worker.backend.cursor_appearance_calls, 1);

        // ボタンの無い余白でカーソルを動かしてもパネル画像・パネル位置は送り直さない
        for (i, u) in [0.15, 0.20, 0.25, 0.30].into_iter().enumerate() {
            worker.backend.tracking.right_pose = Some(aim(u, 0.03));
            worker.step_frame(ms(100 * (i as u64 + 1)));
        }
        assert_eq!(worker.backend.upload_calls, 1);
        assert_eq!(worker.backend.transform_calls, 1);
        assert!(worker.backend.cursor_visible);

        // トリガーを引くとカーソルの色だけ変わる
        worker.backend.tracking.right_trigger = 1.0;
        worker.step_frame(ms(600));
        assert_eq!(worker.backend.upload_calls, 1);
        assert_eq!(worker.backend.cursor_appearance_calls, 2);

        // パネルの外を指すとカーソルを隠す
        worker.backend.tracking.right_pose = Some(aim(1.8, 0.03));
        worker.step_frame(ms(700));
        assert!(!worker.backend.cursor_visible);

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn peer_heartbeat_alone_does_not_count_as_visible_change() {
        let peer = PeerInfo {
            app_id: "a".to_string(),
            display_name: "A".to_string(),
            short_label: "A".to_string(),
            accent_hex: "#006494".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 1,
            updated_at_ms: 1_000,
        };
        let later = PeerInfo {
            updated_at_ms: 2_000,
            ..peer.clone()
        };
        assert!(!peers_differ_visibly(std::slice::from_ref(&peer), &[later]));
        let renamed = PeerInfo {
            short_label: "B".to_string(),
            ..peer.clone()
        };
        assert!(peers_differ_visibly(
            std::slice::from_ref(&peer),
            &[renamed]
        ));
        assert!(peers_differ_visibly(&[peer], &[]));
    }

    #[test]
    fn external_conflict_auto_evades_wrist_and_boosts_sort_order() {
        let tracking = TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.60, 0.0)),
            left_controller_index: Some(1),
            right_controller_index: None,
            left_pose: Some(Mat34::from_translation_euler_deg(
                Vec3::new(0.0, 1.38, -0.35),
                0.0,
                -90.0,
                0.0,
            )),
            right_pose: None,
            ..TrackingSnapshot::default()
        };
        let mut backend = MockBackend::new(tracking);
        backend.external_conflicts = vec!["OVR Toolkit".to_string()];

        let config = OverlayConfig {
            sort_order: 50,
            mount_preset: MountPreset::LeftInnerWrist,
            auto_evade_external: true,
            evade_sort_order_boost: 200,
            ..OverlayConfig::default()
        };
        let (mut worker, test_dir) = make_test_worker("auto_evade", config, backend);
        let t0 = Instant::now();

        // 1 フレーム目: 外部競合を検知して LeftForearm へ自動退避、sort_order=250 ＆ OpenVR フラグ適用
        worker.step_frame(t0);
        assert_eq!(worker.last_status.mount_preset, MountPreset::LeftInnerWrist);
        assert_eq!(
            worker.last_status.effective_mount_preset,
            MountPreset::LeftForearm
        );
        assert!(worker.last_status.auto_evaded);
        assert_eq!(worker.backend.applied_sort_orders.last(), Some(&250));
        assert!(
            worker
                .backend
                .applied_flags
                .contains(&(VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS as i32, true))
        );
        assert!(
            worker
                .backend
                .applied_flags
                .contains(&(VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION as i32, true))
        );
        // LeftForearm 相当の Z=0.220m 相対行列が使われていることを確認
        let rel = worker.backend.last_transform.expect("relative transform");
        assert!((rel.position().z - 0.220).abs() < 1e-4);

        // 外部競合が消えたら LeftInnerWrist ＆ sort_order=50 に自動復帰
        worker.backend.external_conflicts.clear();
        worker.step_frame(t0 + CONFLICT_PROBE_INTERVAL + Duration::from_millis(20));
        assert_eq!(
            worker.last_status.effective_mount_preset,
            MountPreset::LeftInnerWrist
        );
        assert!(!worker.last_status.auto_evaded);
        assert_eq!(worker.backend.applied_sort_orders.last(), Some(&50));
        let rel_restored = worker.backend.last_transform.expect("restored transform");
        assert!((rel_restored.position().z - 0.090).abs() < 1e-4);

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn auto_evade_disabled_keeps_left_inner_wrist() {
        let tracking = TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.60, 0.0)),
            left_controller_index: Some(1),
            right_controller_index: None,
            left_pose: Some(Mat34::from_translation(0.0, 1.38, -0.35)),
            right_pose: None,
            ..TrackingSnapshot::default()
        };
        let mut backend = MockBackend::new(tracking);
        backend.external_conflicts = vec!["XSOverlay".to_string()];

        let config = OverlayConfig {
            sort_order: 60,
            mount_preset: MountPreset::LeftInnerWrist,
            auto_evade_external: false,
            evade_sort_order_boost: 0,
            ..OverlayConfig::default()
        };
        let (mut worker, test_dir) = make_test_worker("no_evade", config, backend);
        worker.step_frame(Instant::now());

        assert_eq!(
            worker.last_status.effective_mount_preset,
            MountPreset::LeftInnerWrist
        );
        assert!(!worker.last_status.auto_evaded);
        assert_eq!(worker.backend.applied_sort_orders.last(), Some(&60));

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn diagnostics_mode_populates_accessor_summary_and_writes_log_files() {
        let left_ctrl =
            Mat34::from_translation_euler_deg(Vec3::new(0.0, 1.38, -0.35), 0.0, -90.0, 0.0);
        let panel_h = OverlayConfig::default().width_m * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
        let mount_rel = compute_mount_matrix(
            MountPreset::LeftInnerWrist,
            &CustomOffset::default(),
            0,
            panel_h,
        );
        let panel_world = left_ctrl.mul_mat(&mount_rel);
        let pointer_pose = panel_world.mul_mat(&Mat34::from_translation(0.0, 0.0, 0.10));

        let tracking = TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.60, 0.0)),
            left_controller_index: Some(1),
            right_controller_index: Some(2),
            left_pose: Some(left_ctrl),
            right_pose: Some(pointer_pose),
            ..TrackingSnapshot::default()
        };

        let log_dir = std::env::temp_dir().join(format!("toolkit_vr_diag_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&log_dir);
        let text_log = log_dir.join("vr-diag.log");
        let jsonl_log = log_dir.join("vr-diag.jsonl");

        let mut backend = MockBackend::new(tracking);
        backend.external_conflicts = vec!["OVR Toolkit".to_string()];

        let mut config = OverlayConfig {
            diagnostics_enabled: true,
            diagnostics_log_path: Some(text_log.to_string_lossy().to_string()),
            ..OverlayConfig::default()
        };
        config.touch.pointer_offset_m = [0.0, 0.0, 0.0];

        let (mut worker, test_dir) = make_test_worker("diag", config, backend);
        let t0 = Instant::now();
        worker.step_frame(t0);

        let diag = worker.latest_diagnostics().expect("diagnostics present");
        assert!(diag.auto_evaded);
        assert_eq!(diag.effective_mount_preset, MountPreset::LeftForearm);
        assert!(diag.hmd_pose.is_some());
        assert!(diag.left_controller_pose.is_some());
        assert!(diag.right_controller_pose.is_some());
        assert!(diag.touch_local_u.is_some());
        assert!(diag.touch_local_v.is_some());
        assert!(diag.pointer_distance_m.is_some());
        assert!(!diag.trigger_pressed);
        assert!(diag.watch_distance_m.is_some());
        assert!(diag.watch_normal_angle_deg.is_some());
        assert!(diag.watch_gaze_angle_deg.is_some());
        assert_eq!(diag.external_conflicts, vec!["OVR Toolkit"]);
        assert!(worker.last_status.diagnostics_summary.is_some());

        let log_contents = std::fs::read_to_string(&text_log).expect("read text log");
        assert!(log_contents.contains("mount=LeftForearm"));
        assert!(log_contents.contains("conflicts=[OVR Toolkit]"));

        // JSONL 出力モード切替とパストラバーサル拒否確認
        let mut jsonl_cfg = worker.config.clone();
        jsonl_cfg.diagnostics_log_path = Some(jsonl_log.to_string_lossy().to_string());
        assert!(worker.handle_command(WorkerCommand::UpdateConfig(jsonl_cfg)));
        worker.step_frame(t0 + Duration::from_millis(250));
        let jsonl_contents = std::fs::read_to_string(&jsonl_log).expect("read jsonl log");
        let parsed_line: OverlayDiagnostics =
            serde_json::from_str(jsonl_contents.lines().next().expect("line")).expect("parse");
        assert_eq!(parsed_line.effective_mount_preset, MountPreset::LeftForearm);

        let mut bad_cfg = worker.config.clone();
        bad_cfg.diagnostics_log_path = Some("../escape.log".to_string());
        assert!(worker.handle_command(WorkerCommand::UpdateConfig(bad_cfg)));
        worker.step_frame(t0 + Duration::from_millis(500));
        assert!(
            worker
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("'..'"))
        );

        worker.coordinator.cleanup();
        let _ = std::fs::remove_dir_all(&test_dir);
        let _ = std::fs::remove_dir_all(&log_dir);
    }

    #[test]
    fn handle_diagnostics_accessor_returns_snapshot_when_enabled() {
        let dir_name = format!("toolkit_vr_handle_diag_{}", std::process::id());
        let test_dir = std::env::temp_dir().join(dir_name);
        let _ = std::fs::remove_dir_all(&test_dir);

        let identity = AppIdentity {
            app_id: "diag-handle-app".to_string(),
            display_name: "Diag Handle".to_string(),
            short_label: "Diag".to_string(),
            accent_hex: "#006494".to_string(),
        };
        let spec = PanelSpec {
            title: "Diag".to_string(),
            subtitle: "Test".to_string(),
            accent_hex: "#006494".to_string(),
            badges: Vec::new(),
            buttons: Vec::new(),
            footer_note: None,
        };
        let config = OverlayConfig {
            peer_dir: Some(test_dir.to_string_lossy().to_string()),
            diagnostics_enabled: true,
            ..OverlayConfig::default()
        };
        let mut backend = NullBackend::with_tracking(TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.6, 0.0)),
            ..TrackingSnapshot::default()
        });
        backend.set_external_conflicts(vec!["VRCX".to_string()]);

        let handle = VrOverlayManager::start_with_backend(identity, spec, config, backend, |_| {})
            .expect("start");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut diag_opt = None;
        while Instant::now() < deadline {
            if let Some(d) = handle.diagnostics()
                && handle.status().diagnostics_summary.is_some()
            {
                diag_opt = Some(d);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let diag = diag_opt.expect("expected handle.diagnostics() snapshot");
        assert!(diag.steamvr_connected);
        assert!(diag.auto_evaded);
        assert_eq!(diag.effective_mount_preset, MountPreset::LeftForearm);
        let st = handle.status();
        assert!(st.auto_evaded);
        assert_eq!(st.effective_mount_preset, MountPreset::LeftForearm);
        assert!(st.diagnostics_summary.is_some());

        handle.stop();
        assert!(handle.diagnostics().is_none());
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    fn sample_diagnostics() -> OverlayDiagnostics {
        let mut diag = OverlayDiagnostics {
            timestamp_unix_ms: 1_733_560_000_999,
            steamvr_connected: true,
            backend_name: "MockBackend".to_string(),
            visible: true,
            configured_mount_preset: MountPreset::LeftInnerWrist,
            effective_mount_preset: MountPreset::LeftForearm,
            auto_evaded: true,
            effective_sort_order: 250,
            hmd_pose: Some(PoseDiagnostics::from_matrix(Mat34::identity().m)),
            left_controller_index: Some(1),
            right_controller_index: Some(2),
            left_controller_pose: None,
            right_controller_pose: None,
            panel_world_pose: None,
            touch_local_u: Some(0.5),
            touch_local_v: Some(0.5),
            pointer_distance_m: Some(0.10),
            trigger_pressed: false,
            interaction_locked: false,
            cursor_pressing: false,
            hovered_button_id: None,
            watch_distance_m: Some(0.4),
            watch_normal_angle_deg: Some(10.0),
            watch_gaze_angle_deg: Some(8.0),
            external_conflicts: Vec::new(),
            peers: Vec::new(),
            is_active_peer: true,
            active_peer_id: Some("test-app".to_string()),
            stack_index: 0,
            summary: String::new(),
        };
        diag.summary = diag.format_summary();
        diag
    }

    #[test]
    fn diagnostics_log_rejects_unc_paths_disallowed_extensions_and_symlinks() {
        let diag = sample_diagnostics();
        let test_dir =
            std::env::temp_dir().join(format!("toolkit_vr_diag_sec_{}", std::process::id()));
        let _ = fs::remove_dir_all(&test_dir);
        fs::create_dir_all(&test_dir).expect("create test dir");

        // UNC パス拒否
        for unc in [
            r"\\server\share\diag.jsonl",
            "//server/share/diag.jsonl",
            r"\\?\UNC\server\share\diag.log",
        ] {
            let err = append_diagnostics_log(unc, &diag).expect_err("UNC must be rejected");
            assert!(err.to_string().contains("UNC"), "unexpected err: {err}");
        }

        // .log / .jsonl 以外の拡張子拒否
        for bad_name in ["diag.txt", "diag.exe", "diag.json", "diag_no_ext"] {
            let p = test_dir.join(bad_name);
            let err = append_diagnostics_log(&p.to_string_lossy(), &diag)
                .expect_err("disallowed extension must be rejected");
            assert!(err.to_string().contains("拡張子"), "unexpected err: {err}");
            assert!(!p.exists(), "disallowed path must not be created");
        }

        // 大文字拡張子 (.LOG / .JSONL) は許可
        let upper_log = test_dir.join("UPPER.LOG");
        let upper_jsonl = test_dir.join("UPPER.JSONL");
        append_diagnostics_log(&upper_log.to_string_lossy(), &diag).expect("upper .LOG ok");
        append_diagnostics_log(&upper_jsonl.to_string_lossy(), &diag).expect("upper .JSONL ok");
        assert!(upper_log.exists());
        assert!(upper_jsonl.exists());

        // シンボリックリンク拒否（OS 権限でシンボリックリンクを作成できる環境で検証）
        let real_file = test_dir.join("real_target.jsonl");
        fs::write(&real_file, "initial\n").expect("write real file");
        let link_path = test_dir.join("link.jsonl");
        #[cfg(unix)]
        let symlink_res = std::os::unix::fs::symlink(&real_file, &link_path);
        #[cfg(windows)]
        let symlink_res = std::os::windows::fs::symlink_file(&real_file, &link_path);
        if symlink_res.is_ok() {
            let err = append_diagnostics_log(&link_path.to_string_lossy(), &diag)
                .expect_err("symlink must be rejected");
            assert!(
                err.to_string().contains("シンボリックリンク"),
                "unexpected err: {err}"
            );
            assert_eq!(
                fs::read_to_string(&real_file).expect("read real file"),
                "initial\n"
            );
        }

        let _ = fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn diagnostics_log_protects_unrelated_large_files_from_rotation_or_truncation() {
        let diag = sample_diagnostics();
        let test_dir =
            std::env::temp_dir().join(format!("toolkit_vr_diag_rot_{}", std::process::id()));
        let _ = fs::remove_dir_all(&test_dir);
        fs::create_dir_all(&test_dir).expect("create test dir");

        // 1. 10MB 超の無関係 JSONL ファイル: .old リネームも truncate も追記も一切行わないこと
        let unrelated_jsonl = test_dir.join("unrelated.jsonl");
        {
            let mut f = File::create(&unrelated_jsonl).expect("create unrelated jsonl");
            writeln!(f, r#"{{"userSecret":"do-not-touch","count":42}}"#).expect("write header");
            f.set_len(MAX_DIAGNOSTICS_LOG_BYTES + 1024)
                .expect("grow file over 10MB");
        }
        let orig_len = fs::metadata(&unrelated_jsonl).expect("meta").len();
        let err = append_diagnostics_log(&unrelated_jsonl.to_string_lossy(), &diag)
            .expect_err("unrelated 10MB+ jsonl must be skipped safely");
        assert!(err.to_string().contains("スキップ"));
        let unrelated_old =
            Path::new(&format!("{}.old", unrelated_jsonl.to_string_lossy())).to_path_buf();
        assert!(!unrelated_old.exists(), ".old must not be created");
        assert_eq!(
            fs::metadata(&unrelated_jsonl).expect("meta after").len(),
            orig_len,
            "unrelated file must not be truncated or appended"
        );

        // 2. 10MB 超の無関係テキスト .log ファイル: 同様に保護されること
        let unrelated_log = test_dir.join("unrelated.log");
        {
            let mut f = File::create(&unrelated_log).expect("create unrelated log");
            writeln!(f, "2026-12-07 INFO OtherApplication started").expect("write header");
            f.set_len(MAX_DIAGNOSTICS_LOG_BYTES + 1024)
                .expect("grow file over 10MB");
        }
        let orig_log_len = fs::metadata(&unrelated_log).expect("meta").len();
        append_diagnostics_log(&unrelated_log.to_string_lossy(), &diag)
            .expect_err("unrelated 10MB+ log must be skipped safely");
        let unrelated_log_old =
            Path::new(&format!("{}.old", unrelated_log.to_string_lossy())).to_path_buf();
        assert!(!unrelated_log_old.exists());
        assert_eq!(
            fs::metadata(&unrelated_log).expect("meta after").len(),
            orig_log_len
        );

        // 3. 10MB 超の正規 toolkit-vr JSONL ログは正常に .old へローテーションされること
        let valid_jsonl = test_dir.join("valid.jsonl");
        {
            let mut f = File::create(&valid_jsonl).expect("create valid jsonl");
            writeln!(f, "{}", serde_json::to_string(&diag).expect("serialize"))
                .expect("write valid header");
            f.set_len(MAX_DIAGNOSTICS_LOG_BYTES + 1024)
                .expect("grow valid file over 10MB");
        }
        append_diagnostics_log(&valid_jsonl.to_string_lossy(), &diag)
            .expect("valid toolkit-vr jsonl must rotate and write");
        let valid_old = Path::new(&format!("{}.old", valid_jsonl.to_string_lossy())).to_path_buf();
        assert!(valid_old.exists(), "valid log should be rotated to .old");
        let new_content = fs::read_to_string(&valid_jsonl).expect("read rotated fresh log");
        let parsed: OverlayDiagnostics =
            serde_json::from_str(new_content.lines().next().expect("line")).expect("parse");
        assert_eq!(parsed.timestamp_unix_ms, diag.timestamp_unix_ms);

        let _ = fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn external_conflict_auto_evade_is_suppressed_while_interaction_locked() {
        let mut config = OverlayConfig {
            sort_order: 50,
            mount_preset: MountPreset::LeftInnerWrist,
            auto_evade_external: true,
            evade_sort_order_boost: 200,
            ..OverlayConfig::default()
        };
        config.touch.pointer_offset_m = [0.0, 0.0, 0.0];

        let left_pose =
            Mat34::from_translation_euler_deg(Vec3::new(0.0, 1.38, -0.35), 0.0, -90.0, 0.0);
        let panel_h = config.width_m * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
        let custom_offset = config.custom_offset;
        // パネル中心から横へ side_m ずらした位置を 10cm 手前から指す姿勢
        let aim_pose_for = |preset: MountPreset, side_m: f32| {
            let rel = compute_mount_matrix(preset, &custom_offset, 0, panel_h);
            let panel_world = left_pose.mul_mat(&rel);
            panel_world.mul_mat(&Mat34::from_translation(side_m, 0.0, 0.10))
        };

        // 初期状態: 外部競合なし、腕時計を覗き込んで表示中、右手は LeftInnerWrist パネル中心を指している
        let tracking = TrackingSnapshot {
            hmd: Some(Mat34::from_translation(0.0, 1.60, 0.0)),
            left_controller_index: Some(1),
            right_controller_index: Some(2),
            left_pose: Some(left_pose),
            right_pose: Some(aim_pose_for(MountPreset::LeftInnerWrist, 0.0)),
            ..TrackingSnapshot::default()
        };
        let (mut worker, test_dir) =
            make_test_worker("warp_lock", config, MockBackend::new(tracking));
        let t0 = Instant::now();

        // 1 フレーム目: 表示状態になり interaction_locked = true へ入る準備
        worker.step_frame(t0);
        assert!(worker.visibility.is_visible());
        assert_eq!(
            worker.last_status.effective_mount_preset,
            MountPreset::LeftInnerWrist
        );
        assert!(!worker.last_status.auto_evaded);

        // 2 フレーム目: パネルを指している間に外部競合が出現しても LeftForearm へワープしないこと
        worker.backend.external_conflicts = vec!["OVR Toolkit".to_string()];
        worker.step_frame(t0 + CONFLICT_PROBE_INTERVAL + Duration::from_millis(20));
        assert!(worker.last_interaction_locked);
        assert_eq!(
            worker.last_status.effective_mount_preset,
            MountPreset::LeftInnerWrist
        );
        assert!(!worker.last_status.auto_evaded);

        // 3 フレーム目: パネルの外（横 30cm）を指すと自動退避が適用されること
        worker.backend.tracking.right_pose = Some(aim_pose_for(MountPreset::LeftInnerWrist, 0.30));
        worker.step_frame(t0 + CONFLICT_PROBE_INTERVAL + Duration::from_millis(40));
        assert!(!worker.last_interaction_locked);
        assert_eq!(
            worker.last_status.effective_mount_preset,
            MountPreset::LeftForearm
        );
        assert!(worker.last_status.auto_evaded);

        // 4 フレーム目: LeftForearm のパネルを指している間に外部競合が消えてもワープ復帰しないこと
        worker.backend.tracking.right_pose = Some(aim_pose_for(MountPreset::LeftForearm, 0.0));
        worker.step_frame(t0 + CONFLICT_PROBE_INTERVAL + Duration::from_millis(60));
        assert!(worker.last_interaction_locked);

        worker.backend.external_conflicts.clear();
        worker.step_frame(t0 + CONFLICT_PROBE_INTERVAL * 2 + Duration::from_millis(80));
        assert_eq!(
            worker.last_status.effective_mount_preset,
            MountPreset::LeftForearm
        );
        assert!(worker.last_status.auto_evaded);

        // 5 フレーム目: パネルの外を指すと LeftInnerWrist へ安全復帰すること
        worker.backend.tracking.right_pose = Some(aim_pose_for(MountPreset::LeftForearm, 0.30));
        worker.step_frame(t0 + CONFLICT_PROBE_INTERVAL * 2 + Duration::from_millis(100));
        assert_eq!(
            worker.last_status.effective_mount_preset,
            MountPreset::LeftInnerWrist
        );
        assert!(!worker.last_status.auto_evaded);

        worker.coordinator.cleanup();
        let _ = fs::remove_dir_all(&test_dir);
    }

    /// ワーカースレッド内パニック時の RAII ガード動作検証用バックエンド。
    struct PanicOnPollBackend;

    impl OverlayBackend for PanicOnPollBackend {
        fn backend_name(&self) -> String {
            "PanicOnPollBackend".to_string()
        }

        fn is_connected(&self) -> bool {
            true
        }

        fn try_connect(&mut self, _dll_override: Option<&str>) -> Result<(), OverlayError> {
            Ok(())
        }

        fn disconnect(&mut self) {}

        fn ensure_overlay(&mut self, _key: &str, _name: &str) -> Result<(), OverlayError> {
            Ok(())
        }

        fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError> {
            panic!("simulated worker thread panic for RAII guard test");
        }

        fn set_overlay_transform_relative(
            &mut self,
            _device_index: u32,
            _transform: &Mat34,
        ) -> Result<(), OverlayError> {
            Ok(())
        }

        fn set_overlay_width_meters(&mut self, _width_m: f32) -> Result<(), OverlayError> {
            Ok(())
        }

        fn set_overlay_alpha(&mut self, _alpha: f32) -> Result<(), OverlayError> {
            Ok(())
        }

        fn set_overlay_sort_order(&mut self, _sort_order: u32) -> Result<(), OverlayError> {
            Ok(())
        }

        fn set_overlay_visible(&mut self, _visible: bool) -> Result<(), OverlayError> {
            Ok(())
        }

        fn upload_rgba_texture(
            &mut self,
            _width: u32,
            _height: u32,
            _rgba: &[u8],
        ) -> Result<(), OverlayError> {
            Ok(())
        }

        fn trigger_haptic_pulse(&mut self, _device_index: u32, _duration_us: u16) {}

        fn detect_external_overlays(&mut self, _extra_keys: &[String]) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn worker_panic_resets_running_flag_via_raii_guard() {
        let test_dir =
            std::env::temp_dir().join(format!("toolkit_vr_panic_guard_{}", std::process::id()));
        let _ = fs::remove_dir_all(&test_dir);

        let identity = AppIdentity {
            app_id: "panic-guard-app".to_string(),
            display_name: "Panic Guard".to_string(),
            short_label: "Guard".to_string(),
            accent_hex: "#006494".to_string(),
        };
        let spec = PanelSpec {
            title: "Guard".to_string(),
            subtitle: "Test".to_string(),
            accent_hex: "#006494".to_string(),
            badges: Vec::new(),
            buttons: Vec::new(),
            footer_note: None,
        };
        let config = OverlayConfig {
            peer_dir: Some(test_dir.to_string_lossy().to_string()),
            ..OverlayConfig::default()
        };

        let handle = VrOverlayManager::start_with_backend(
            identity,
            spec,
            config,
            PanicOnPollBackend,
            |_| {},
        )
        .expect("start worker");

        // パニック巻き戻しにより RunningResetGuard::drop が実行され running=false になること
        let deadline = Instant::now() + Duration::from_secs(5);
        while handle.status().running && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(15));
        }

        let status = handle.status();
        assert!(
            !status.running,
            "running flag must be reset to false after worker panic"
        );
        assert!(!status.steamvr_connected);
        assert!(!status.visible);
        assert!(handle.diagnostics().is_none());

        handle.stop();
        let _ = fs::remove_dir_all(&test_dir);
    }
}
