//! オーバーレイマネージャの公開ハンドル・起動エントリポイント・スレッド停止ガード。

use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};

use super::head_locked::{HandedState, render_head_locked_preview};
use super::mailbox::WorkerMailbox;
use super::{OverlayWorker, PREVIEW_TIMEOUT};
use crate::backend::OverlayBackend;
use crate::backend::openvr::OpenVrBackend;
use crate::coordinator::{CoordinationSnapshot, PeerCoordinator};
use crate::error::OverlayError;
use crate::gesture::{TouchTracker, TriggerState, WatchVisibilityTracker};
use crate::renderer::{PanelRenderer, RenderContext};
use crate::types::{
    AppIdentity, OverlayConfig, OverlayDiagnostics, OverlayEvent, OverlayRuntimeStatus,
    PanelPlacement, PanelSpec,
};

/// ワーカースレッド終了・パニック巻き戻し時に `running = false` を確実に設定する RAII ガード。
struct RunningResetGuard {
    mailbox: Arc<WorkerMailbox>,
    shared_status: Arc<RwLock<OverlayRuntimeStatus>>,
    shared_diagnostics: Arc<RwLock<Option<OverlayDiagnostics>>>,
}

impl Drop for RunningResetGuard {
    fn drop(&mut self) {
        self.mailbox.mark_stopped();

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

/// 稼働中オーバーレイへのスレッドセーフな操作ハンドル。
///
/// `Drop` 時にバックグラウンドスレッドと OpenVR リソースを自動で安全停止する。
pub struct VrOverlayHandle {
    mailbox: Arc<WorkerMailbox>,
    shared_status: Arc<RwLock<OverlayRuntimeStatus>>,
    shared_diagnostics: Arc<RwLock<Option<OverlayDiagnostics>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl VrOverlayHandle {
    /// パネル表示内容（タイトル・バッジ・ボタン定義等）を更新する。
    ///
    /// 非ブロッキングの最新 1 フレーム上書きメールボックスへ格納し即リターンする。
    pub fn update_panel(&self, spec: PanelSpec) -> Result<(), OverlayError> {
        self.mailbox.send_panel(spec).map(|_| ())
    }

    /// 動作設定（装着プリセット・共存モード・チラ見設定等）を更新する。
    ///
    /// 非ブロッキングの最新 1 フレーム上書きメールボックスへ格納し即リターンする。
    pub fn update_config(&self, config: OverlayConfig) -> Result<(), OverlayError> {
        self.mailbox
            .send_config(config.into_sanitized())
            .map(|_| ())
    }

    /// 同一手上のアクティブアプリを指定 ID へ切り替える。
    pub fn switch_active_peer(&self, target_app_id: String) -> Result<(), OverlayError> {
        self.mailbox.send_switch_peer(target_app_id).map(|_| ())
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
        self.mailbox.request_preview(reply_tx)?;
        reply_rx.recv_timeout(PREVIEW_TIMEOUT).map_err(|_| {
            OverlayError::Manager("プレビュー PNG の生成がタイムアウトしました".to_string())
        })?
    }

    /// オーバーレイを停止し、バックグラウンドスレッドの終了を待機する。
    ///
    /// イベントコールバック等のワーカースレッド自身から呼ばれた場合は自己 `join()` を回避する。
    pub fn stop(&self) {
        self.mailbox.request_stop();
        if let Ok(mut guard) = self.worker.lock()
            && let Some(handle) = guard.take()
            && std::thread::current().id() != handle.thread().id()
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

    /// SteamVR プロセス稼働中のみ受動接続するオーバーレイワーカースレッドを起動する。
    pub fn start_passive<F>(
        identity: AppIdentity,
        initial_panel: PanelSpec,
        mut config: OverlayConfig,
        on_event: F,
    ) -> Result<VrOverlayHandle, OverlayError>
    where
        F: Fn(OverlayEvent) + Send + 'static,
    {
        config.passive_connect = true;
        Self::start(identity, initial_panel, config, on_event)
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
        let config = config.into_sanitized();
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
        let mailbox = Arc::new(WorkerMailbox::new());
        let worker_mailbox = Arc::clone(&mailbox);
        let guard_mailbox = Arc::clone(&mailbox);
        let join = thread::Builder::new()
            .name(format!("toolkit-vr-{}", identity.app_id))
            .spawn(move || {
                let _running_guard = RunningResetGuard {
                    mailbox: guard_mailbox,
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
                    applied_panel_gen: 0,
                    applied_config_gen: 0,
                    panel_content_gen: 1,
                    uploaded_panel_gen: 0,
                    info_content_gen: 1,
                    uploaded_info_gen: 0,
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
                    cached_info_panel: None,
                    last_info_upload: None,
                    last_info_pose_sent: None,
                    consecutive_upload_errors: 0,
                    last_upload_error_at: None,
                    hud_triggers: HandedState::new(TriggerState::new(), TriggerState::new()),
                    hud_prev_pressed: HandedState::new(false, false),
                    hud_pointer_hand: None,
                    wait_for_runtime_exit_since: None,
                };
                worker.run(&worker_mailbox);
            })
            .map_err(|e| OverlayError::Manager(format!("スレッド起動失敗: {e}")))?;

        Ok(VrOverlayHandle {
            mailbox,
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
        static DEFAULT_PREVIEW_RENDERER: std::sync::OnceLock<PanelRenderer> =
            std::sync::OnceLock::new();
        let custom_renderer;
        let renderer = if config
            .font_path
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
        {
            custom_renderer = PanelRenderer::with_font_path(config.font_path.as_deref());
            &custom_renderer
        } else {
            DEFAULT_PREVIEW_RENDERER.get_or_init(PanelRenderer::new)
        };
        if config.placement == PanelPlacement::HeadLocked {
            let rendered = render_head_locked_preview(renderer, spec, config, None);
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
