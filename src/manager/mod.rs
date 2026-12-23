//! バックグラウンドワーカースレッドで動作する VR オーバーレイマネージャ。
//!
//! 60Hz トラッキング更新、腕時計チラ見判定、指してトリガーで押す操作の判定、ハプティクス通知、
//! 複数アプリ間の競合調停、および SteamVR 自動再接続を一貫管理する。

mod diagnostics_log;
mod handle;
mod head_locked;
mod mailbox;
mod present;

pub use handle::{VrOverlayHandle, VrOverlayManager};

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use head_locked::{HandedState, render_head_locked_preview};
use mailbox::{MailboxBatch, WorkerMailbox};
use present::{DiagnosticsFrameInput, peers_differ_visibly, pointer_hit, pointer_ray_pose};

use crate::backend::{OverlayBackend, OverlaySlot};
use crate::coordinator::{CoordinationSnapshot, PeerCoordinator, now_unix_ms};
use crate::gesture::{
    TouchTarget, TouchTracker, TouchUpdate, TriggerState, WatchGestureMetrics,
    WatchVisibilityTracker, compute_watch_gesture_metrics, is_hit_in_interaction_zone,
};
use crate::math::{Mat34, PanelRayHit, compute_mount_matrix};
use crate::renderer::{PANEL_HEIGHT, PANEL_WIDTH, PanelRenderer, RenderedPanel};
use crate::types::{
    AppIdentity, CoexistenceMode, HandSide, MountPreset, OverlayConfig, OverlayDiagnostics,
    OverlayEvent, OverlayRuntimeStatus, PanelPlacement, PanelSpec,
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
/// テクスチャ転送失敗後の再試行バックオフ間隔。
const UPLOAD_RETRY_INTERVAL: Duration = Duration::from_millis(500);
/// 連続テクスチャ転送失敗でセッションを再接続復旧するまでの回数上限。
const MAX_CONSECUTIVE_UPLOAD_ERRORS: u32 = 5;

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
    /// 最後に適用したパネル更新の世代番号。
    applied_panel_gen: u64,
    /// 最後に適用した設定更新の世代番号。
    applied_config_gen: u64,
    /// メインパネル内容の単調増加世代番号。
    panel_content_gen: u64,
    /// メインパネルで最後に転送成功した世代番号。
    uploaded_panel_gen: u64,
    /// 情報欄内容の単調増加世代番号。
    info_content_gen: u64,
    /// 情報欄で最後に転送成功した世代番号。
    uploaded_info_gen: u64,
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
    /// 情報欄の描画キャッシュ `(alpha.to_bits(), panel)`
    cached_info_panel: Option<(u32, RenderedPanel)>,
    /// 情報欄へ最後にテクスチャ転送成功した時刻（更新上限スロットリング用）
    last_info_upload: Option<Instant>,
    /// 情報欄オーバーレイへ最後に送った HMD 基準姿勢（非表示中は `None`）
    last_info_pose_sent: Option<Mat34>,
    /// 連続したテクスチャ転送失敗回数（成功時・接続リセット時に 0 へ戻る）
    consecutive_upload_errors: u32,
    /// 最後にテクスチャ転送が失敗した時刻
    last_upload_error_at: Option<Instant>,
    /// 視界固定時の左右コントローラトリガー状態
    hud_triggers: HandedState<TriggerState>,
    /// 前フレームにおける視界固定時の左右コントローラトリガー押下状態
    hud_prev_pressed: HandedState<bool>,
    /// 視界固定時に最後にボタン群を指していた手
    hud_pointer_hand: Option<HandSide>,
}

impl<B, F> OverlayWorker<B, F>
where
    B: OverlayBackend,
    F: Fn(OverlayEvent),
{
    fn run(&mut self, mailbox: &WorkerMailbox) {
        // 初回ピア登録と初期ヒットボックス構築（視界固定時は手首の取り合いに加わらない）
        if !self.is_head_locked() {
            self.last_peer_snapshot = self
                .coordinator
                .sync(self.config.mount_preset, now_unix_ms());
        }
        let initial_base = self.render_base_panel();
        self.last_targets = initial_base.targets.clone();
        self.cached_base_panel = Some(initial_base);

        let mut next_tick_at = Instant::now();
        loop {
            let batch = mailbox.take_batch();
            if !self.apply_mailbox_batch(batch) {
                break;
            }

            let now = Instant::now();
            if now >= next_tick_at {
                self.step_frame(now);
                let wait = if self.backend.is_connected() {
                    ACTIVE_TICK
                } else {
                    IDLE_TICK
                };
                next_tick_at = Instant::now() + wait;
            }

            let remaining = next_tick_at.saturating_duration_since(Instant::now());
            mailbox.wait_until_next_tick(remaining);
        }

        // 終了時の安全なリソース後始末
        mailbox.mark_stopped();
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

    /// メールボックスから回収した最新更新を適用し、継続可否を返す。
    ///
    /// プレビュー生成前に最新のパネル・設定を反映し、全バイト `==` 比較を行わず
    /// 単調増加の世代番号のみで O(1) 判定する。
    fn apply_mailbox_batch(&mut self, batch: MailboxBatch) -> bool {
        if batch.stop_requested {
            for reply in batch.previews {
                let _ = reply.send(Err(mailbox::worker_stopped_err()));
            }
            return false;
        }
        if let Some((generation, spec)) = batch.panel {
            self.apply_panel_update(generation, spec);
        }
        if let Some((generation, config)) = batch.config {
            self.apply_config_update(generation, config);
        }
        if let Some(target_id) = batch.switch_peer {
            self.apply_switch_active_peer(target_id);
        }
        for reply in batch.previews {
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
        }
        true
    }

    /// メインパネルの内容が更新されたことを O(1) の世代番号更新で記録する。
    pub(super) fn mark_panel_dirty(&mut self) {
        self.panel_dirty = true;
        self.panel_content_gen = self.panel_content_gen.wrapping_add(1).max(1);
    }

    /// 情報欄の内容が更新されたことを O(1) の世代番号更新で記録する。
    pub(super) fn mark_info_dirty(&mut self) {
        self.info_dirty = true;
        self.info_content_gen = self.info_content_gen.wrapping_add(1).max(1);
        self.cached_info_panel = None;
    }

    /// パネル更新を世代番号で O(1) 判定して反映する（旧バイト列の全体比較を行わない）。
    pub(super) fn apply_panel_update(&mut self, generation: u64, spec: PanelSpec) {
        if generation == self.applied_panel_gen {
            return;
        }
        self.applied_panel_gen = generation;
        self.spec = spec;
        self.mark_panel_dirty();
        self.mark_info_dirty();
    }

    /// 設定更新を世代番号で O(1) 判定して反映する。
    pub(super) fn apply_config_update(&mut self, generation: u64, config: OverlayConfig) {
        if generation == self.applied_config_gen {
            return;
        }
        self.applied_config_gen = generation;
        let font_changed = self.config.font_path != config.font_path;
        let mount_changed = self.config.mount_preset != config.mount_preset;
        self.config = config;
        if mount_changed {
            self.last_auto_evaded = false;
            self.last_effective_mount_preset = self.config.mount_preset;
        }
        if font_changed {
            self.renderer = PanelRenderer::with_font_path(self.config.font_path.as_deref());
        }
        if !self.config.diagnostics_enabled {
            self.cached_diagnostics_summary = None;
            self.write_shared_diagnostics(None);
        }
        self.last_diagnostics_emit = None;
        self.mark_panel_dirty();
        self.mark_info_dirty();
        self.overlay_props_dirty = true;
    }

    fn apply_switch_active_peer(&mut self, target_id: String) {
        if self.is_head_locked() {
            return;
        }
        let (effective_preset, _, _) = self.effective_mount_state(self.last_interaction_locked);
        let hand = effective_preset.hand_side();
        let res = self
            .coordinator
            .set_active_peer(hand, &target_id, now_unix_ms());
        if res.is_ok() {
            self.mark_panel_dirty();
            (self.on_event)(OverlayEvent::ActivePeerChanged {
                active_app_id: target_id,
            });
        }
    }

    #[cfg(test)]
    fn apply_test_config(&mut self, config: OverlayConfig) {
        let next_gen = self.applied_config_gen.wrapping_add(1).max(1);
        self.apply_config_update(next_gen, config);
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
                .is_none_or(|t| now.saturating_duration_since(t) >= RECONNECT_INTERVAL);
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
                                self.reset_session_caches();
                                // カーソル専用オーバーレイを作れない場合はパネル画像へ合成して表示する
                                let cursor_key = format!("{key}.cursor");
                                let cursor_name = format!("{} cursor", self.identity.display_name);
                                self.cursor_overlay_ready = self
                                    .backend
                                    .ensure_slot_overlay(
                                        OverlaySlot::Cursor,
                                        &cursor_key,
                                        &cursor_name,
                                    )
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
                self.reset_session_caches();
                self.external_conflicts.clear();
                self.last_interaction_locked = false;
                self.reset_hud_hand_state();
                self.last_error = Some(e.to_string());
                self.backend.disconnect();
                self.finish_disconnected_frame(now);
                return;
            }
        };
        // OpenVR 内部イベントキュー溢れによる長時間稼働ハングを防止する（上限件数ガード付き）
        let _ = self.backend.drain_events();

        // 3. 定期的な外部オーバーレイ（OVR Toolkit / XSOverlay / VRCX 等）干渉プローブ
        let should_probe = self
            .last_conflict_probe
            .is_none_or(|t| now.saturating_duration_since(t) >= CONFLICT_PROBE_INTERVAL);
        if should_probe {
            self.last_conflict_probe = Some(now);
            let conflicts = self
                .backend
                .detect_external_overlays(&self.config.extra_external_keys);
            if conflicts != self.external_conflicts {
                self.external_conflicts = conflicts;
                self.mark_panel_dirty();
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
            self.mark_panel_dirty();
            self.last_effective_mount_preset = effective_mount_preset;
            self.last_auto_evaded = auto_evaded;
        }

        let prev_peers = self.last_peer_snapshot.peers.clone();
        let prev_active = self.last_peer_snapshot.active_app_id.clone();
        let peer_snap = self.coordinator.sync(effective_mount_preset, now_unix_ms());
        if peers_differ_visibly(&peer_snap.peers, &prev_peers)
            || peer_snap.active_app_id != prev_active
        {
            self.mark_panel_dirty();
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
        if !self.backend.is_connected() {
            self.finish_disconnected_frame(now);
            return;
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

#[cfg(test)]
mod tests;
