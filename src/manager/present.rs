//! パネル描画反映・カーソル補助オーバーレイ同期・診断スナップショット更新・光線計算ヘルパー。

use std::time::Instant;

use super::diagnostics_log::append_diagnostics_log;
use super::{
    CURSOR_LIFT_M, CURSOR_UPLOAD_INTERVAL, DIAGNOSTICS_INTERVAL, MAX_CONSECUTIVE_UPLOAD_ERRORS,
    OverlayWorker, UPLOAD_RETRY_INTERVAL,
};
use crate::backend::{
    OverlayBackend, OverlaySlot, TrackingSnapshot, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION,
    VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS,
};
use crate::coordinator::now_unix_ms;
use crate::error::OverlayError;
use crate::gesture::{TouchUpdate, WatchGestureMetrics};
use crate::math::{Mat34, PanelRayHit, Vec3, world_ray_to_panel_hit};
use crate::renderer::{
    CURSOR_SPRITE_SIZE, PANEL_WIDTH, RenderContext, RenderedPanel, TARGET_MODE_TOGGLE,
    TARGET_MOUNT_CYCLE, TARGET_PEER_PREFIX,
};
use crate::types::{
    HandSide, MountPreset, OverlayDiagnostics, OverlayEvent, OverlayRuntimeStatus, PeerInfo,
    PoseDiagnostics, TouchConfig,
};

impl<B, F> OverlayWorker<B, F>
where
    B: OverlayBackend,
    F: Fn(OverlayEvent),
{
    /// セッション接続／切断境界でキャッシュとアップロード失敗状態を初期化する。
    pub(super) fn reset_session_caches(&mut self) {
        self.mark_panel_dirty();
        self.uploaded_panel_gen = 0;
        self.cursor_dirty = true;
        self.urgent_upload = true;
        self.overlay_props_dirty = true;
        self.last_applied_sort_order = None;
        self.last_visible_sent = None;
        self.last_conflict_probe = None;
        self.last_mount_rel_sent = None;
        self.cursor_appearance_sent = None;
        self.info_overlay_ready = None;
        self.mark_info_dirty();
        self.uploaded_info_gen = 0;
        self.last_info_upload = None;
        self.last_info_pose_sent = None;
        self.consecutive_upload_errors = 0;
        self.last_upload_error_at = None;
        self.last_texture_upload = None;
    }

    /// 前回のテクスチャ転送失敗からバックオフ間隔が経過しており試行可能かを返す。
    pub(super) fn can_attempt_upload(&self, now: Instant) -> bool {
        self.last_upload_error_at
            .is_none_or(|t| now.saturating_duration_since(t) >= UPLOAD_RETRY_INTERVAL)
    }

    /// テクスチャ転送成功時に連続失敗カウンタとバックオフ時刻をリセットする。
    pub(super) fn record_upload_success(&mut self) {
        self.consecutive_upload_errors = 0;
        self.last_upload_error_at = None;
    }

    /// テクスチャ転送失敗を記録し、上限回数に達したら再接続復旧のためセッションを切断する。
    pub(super) fn handle_upload_error(&mut self, now: Instant, err: String) {
        self.consecutive_upload_errors = self.consecutive_upload_errors.saturating_add(1);
        self.last_upload_error_at = Some(now);
        if self.consecutive_upload_errors >= MAX_CONSECUTIVE_UPLOAD_ERRORS {
            self.disconnect_for_recovery(now, err);
        }
    }

    /// セッションをクリーン切断して全キャッシュをリセットし、再接続待機へ移行する。
    pub(super) fn disconnect_for_recovery(&mut self, now: Instant, err: String) {
        self.reset_session_caches();
        self.external_conflicts.clear();
        self.last_interaction_locked = false;
        self.reset_hud_hand_state();
        self.last_error = Some(err);
        self.last_reconnect_attempt = Some(now);
        self.backend.disconnect();
    }

    /// 切断後のフレーム終了処理（診断とステータススナップショットの更新）。
    pub(super) fn finish_disconnected_frame(&mut self, now: Instant) {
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
    }

    /// オーバーレイ基本属性（幅・不透明度・描画順・入力方式・UV 範囲・OpenVR フラグ）を反映する。
    ///
    /// 失敗時はエラー文を返し、全項目成功するまで次フレームで自動リトライする。
    pub(super) fn apply_overlay_props(
        &mut self,
        width_m: f32,
        alpha: f32,
        sort_order: u32,
    ) -> Option<String> {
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

    pub(super) fn handle_touch_trigger(&mut self, target_id: &str) {
        if let Some(peer_id) = target_id.strip_prefix(TARGET_PEER_PREFIX) {
            let (effective_preset, _, _) = self.effective_mount_state(self.last_interaction_locked);
            let hand = effective_preset.hand_side();
            let res = self
                .coordinator
                .set_active_peer(hand, peer_id, now_unix_ms());
            if res.is_ok() {
                self.mark_panel_dirty();
                (self.on_event)(OverlayEvent::ActivePeerChanged {
                    active_app_id: peer_id.to_string(),
                });
            }
            return;
        }

        if target_id == TARGET_MODE_TOGGLE {
            let next_mode = self.config.coexistence_mode.toggled();
            self.config.coexistence_mode = next_mode;
            self.mark_panel_dirty();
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
            self.mark_panel_dirty();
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
    pub(super) fn render_base_panel(&self) -> RenderedPanel {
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

    pub(super) fn render_current_panel(&self) -> RenderedPanel {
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

    /// 視覚変化があればベースキャッシュ＋カーソル合成で再描画・転送し、
    /// カーソル専用オーバーレイの見た目・位置・表示状態を反映する。
    ///
    /// `cursor_device` / `panel_rel` はパネルを置いているデバイス番号とその相対姿勢。
    /// 失敗した場合は最初のエラー文を返す。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn present_panel(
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
            self.last_hovered_id.clone_from(&touch_update.hovered_id);
            self.mark_panel_dirty();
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

        let min_upload_interval = self.config.min_upload_interval();
        let panel_interval_elapsed = self
            .last_texture_upload
            .is_none_or(|prev| now.saturating_duration_since(prev) >= min_upload_interval);
        let cursor_throttle_elapsed = self
            .last_texture_upload
            .is_none_or(|prev| now.saturating_duration_since(prev) >= CURSOR_UPLOAD_INTERVAL);
        let panel_out_of_sync = self.uploaded_panel_gen != self.panel_content_gen;
        let can_refresh_panel =
            self.urgent_upload || self.cached_base_panel.is_none() || panel_interval_elapsed;

        if (self.panel_dirty || self.cached_base_panel.is_none()) && can_refresh_panel {
            let base = self.render_base_panel();
            self.last_targets.clone_from(&base.targets);
            self.cached_base_panel = Some(base);
            self.panel_dirty = false;
            self.cursor_dirty = true;
        }

        let should_upload = (self.urgent_upload && (self.cursor_dirty || panel_out_of_sync))
            || (panel_out_of_sync && !self.panel_dirty && panel_interval_elapsed)
            || (self.cursor_dirty && !panel_out_of_sync && cursor_throttle_elapsed);
        if should_upload {
            if self.can_attempt_upload(now) {
                if let Some(base) = self.cached_base_panel.as_ref() {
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
                            self.uploaded_panel_gen = self.panel_content_gen;
                            self.last_texture_upload = Some(now);
                            self.record_upload_success();
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            if frame_error.is_none() {
                                frame_error = Some(msg.clone());
                            }
                            self.urgent_upload = true;
                            self.handle_upload_error(now, msg);
                            if !self.backend.is_connected() {
                                return frame_error;
                            }
                        }
                    }
                }
            } else if frame_error.is_none() {
                frame_error.clone_from(&self.last_error);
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
            return self.backend.set_slot_pose(OverlaySlot::Cursor, 0, None);
        };
        let cursor_width_m = panel_width_m * (CURSOR_SPRITE_SIZE as f32 / PANEL_WIDTH as f32);
        let cursor_sort_order = panel_sort_order.saturating_add(1);
        let appearance = (pressing, cursor_sort_order, cursor_width_m.to_bits());
        if self.cursor_appearance_sent != Some(appearance) {
            let sprite = self.renderer.render_cursor_sprite(pressing);
            self.backend.set_slot_appearance(
                OverlaySlot::Cursor,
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
        self.backend
            .set_slot_pose(OverlaySlot::Cursor, idx, Some(&cursor_rel))
    }

    #[allow(clippy::needless_pass_by_value)]
    pub(super) fn update_diagnostics(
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
            .is_none_or(|prev| now.saturating_duration_since(prev) >= DIAGNOSTICS_INTERVAL);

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

    pub(super) fn effective_mount_state(
        &self,
        interaction_locked: bool,
    ) -> (MountPreset, bool, u32) {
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

    pub(super) fn write_shared_diagnostics(&self, value: Option<OverlayDiagnostics>) {
        if let Ok(mut guard) = self.shared_diagnostics.write() {
            *guard = value;
        }
    }

    #[cfg(test)]
    pub(super) fn latest_diagnostics(&self) -> Option<OverlayDiagnostics> {
        match self.shared_diagnostics.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    pub(super) fn sync_status_snapshot(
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

    pub(super) fn publish_status(&mut self, next: OverlayRuntimeStatus) {
        if let Ok(mut guard) = self.shared_status.write() {
            *guard = next.clone();
        }
        self.last_status = next.clone();
        (self.on_event)(OverlayEvent::StatusChanged(next));
    }
}

pub(super) struct DiagnosticsFrameInput<'a> {
    pub(super) visible: bool,
    pub(super) effective_mount_preset: MountPreset,
    pub(super) auto_evaded: bool,
    pub(super) effective_sort_order: u32,
    pub(super) tracking: Option<&'a TrackingSnapshot>,
    pub(super) panel_world: Option<Mat34>,
    pub(super) touch_hit: Option<PanelRayHit>,
    pub(super) watch_metrics: Option<WatchGestureMetrics>,
    pub(super) interaction_locked: bool,
    pub(super) trigger_pressed: bool,
    pub(super) cursor_pressing: bool,
}

/// 光線の起点となる姿勢と、その姿勢に加える起点オフセットを使うかどうか。
#[derive(Debug, Clone, Copy)]
pub(super) struct PointerRay {
    pub(super) pose: Mat34,
    /// コントローラ先端部品の姿勢を取得できず、本体姿勢に設定のオフセットを足して使う
    pub(super) apply_offset: bool,
}

/// 指定した手のコントローラから光線を出す姿勢を選ぶ。
///
/// SteamVR のレーザーと同じくコントローラ先端部品（`tip`）の姿勢を優先し、
/// 取得できない機種では本体姿勢と `pointer_offset_m` を使う。
pub(super) fn pointer_ray_pose(tracking: &TrackingSnapshot, hand: HandSide) -> Option<PointerRay> {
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
pub(super) fn pointer_hit(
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
pub(super) fn peers_differ_visibly(a: &[PeerInfo], b: &[PeerInfo]) -> bool {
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

pub(super) fn cursor_moved_enough(prev: Option<(f32, f32)>, next: Option<(f32, f32)>) -> bool {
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
