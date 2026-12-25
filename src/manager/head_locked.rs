//! 視界固定（HeadLocked HUD）モードのフレーム制御・情報欄同期・プレビュー生成。

use std::time::Instant;

use super::OverlayWorker;
use super::present::{DiagnosticsFrameInput, pointer_hit, pointer_ray_pose};
use crate::backend::{HMD_DEVICE_INDEX, OverlayBackend, OverlaySlot, TrackingSnapshot};
use crate::coordinator::CoordinationSnapshot;
use crate::gesture::{TouchTracker, is_hit_in_interaction_zone};
use crate::math::{
    Mat34, PanelRayHit, compute_head_locked_info_only_pose, compute_head_locked_layout,
};
use crate::renderer::{
    HUD_WIDTH, PanelRenderer, RenderedPanel, hud_buttons_height, hud_info_height,
};
use crate::types::{HandSide, HudInfoPosition, OverlayConfig, OverlayEvent, PanelSpec};

/// 左右それぞれの手に対応する状態を保持する汎用コンテナ。
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct HandedState<T> {
    left: T,
    right: T,
}

impl<T> HandedState<T> {
    /// 左右それぞれを `left` / `right` で初期化する。
    pub(super) const fn new(left: T, right: T) -> Self {
        Self { left, right }
    }

    /// 指定した手の状態への参照を返す。
    pub(super) const fn get(&self, hand: HandSide) -> &T {
        match hand {
            HandSide::Left => &self.left,
            HandSide::Right => &self.right,
        }
    }

    /// 指定した手の状態への可変参照を返す。
    pub(super) const fn get_mut(&mut self, hand: HandSide) -> &mut T {
        match hand {
            HandSide::Left => &mut self.left,
            HandSide::Right => &mut self.right,
        }
    }

    /// 指定した手の状態を更新する。
    pub(super) fn set(&mut self, hand: HandSide, value: T) {
        *self.get_mut(hand) = value;
    }

    /// 左右両方の状態へ同じ処理（リセット等）を適用する。
    pub(super) fn for_each_mut(&mut self, mut f: impl FnMut(&mut T)) {
        f(&mut self.left);
        f(&mut self.right);
    }
}

impl<B, F> OverlayWorker<B, F>
where
    B: OverlayBackend,
    F: Fn(OverlayEvent),
{
    /// 視界固定（HMD 基準）でパネルを置く 1 フレーム分の処理。
    ///
    /// 手首の取り合い（ピア調停・外部オーバーレイ退避・チラ見判定）には加わらず、常に表示する。
    /// ボタン群は設定で許可した手のうち光線が当たっている手で指し、その手のトリガーで押す。
    pub(super) fn step_head_locked_frame(&mut self, now: Instant, tracking: &TrackingSnapshot) {
        if !self.hud_active {
            self.enter_head_locked();
        }
        let mut frame_error: Option<String> = None;

        let hud = self.config.head_locked.sanitized();
        let sort_order = self.config.sort_order;

        // ボタンなし時は光線判定・カーソル表示を行わず、情報欄のみをパッシブ表示する
        if self.spec.buttons.is_empty() {
            self.step_head_locked_passive(&hud, sort_order, now);
            return;
        }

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

        let mut pressed = HandedState::new(false, false);
        let mut hits: HandedState<Option<PanelRayHit>> = HandedState::new(None, None);
        for hand in [HandSide::Left, HandSide::Right] {
            let (pose, trigger_val) = match hand {
                HandSide::Left => (tracking.left_pose, tracking.left_trigger),
                HandSide::Right => (tracking.right_pose, tracking.right_trigger),
            };
            let is_pressed = if pose.is_some_and(|p| p.is_finite()) {
                self.hud_triggers.get_mut(hand).update(trigger_val)
            } else {
                self.hud_triggers.get_mut(hand).reset();
                false
            };
            pressed.set(hand, is_pressed);

            let hit = if hud.pointer_hand.allows(hand) {
                panel_world
                    .zip(pointer_ray_pose(tracking, hand))
                    .and_then(|(pw, ray)| {
                        pointer_hit(&ray, &pw, &touch, buttons_width_m, buttons_height_m)
                    })
                    .filter(|h| is_hit_in_interaction_zone(*h, &touch))
            } else {
                None
            };
            hits.set(hand, hit);
        }

        // 両手とも当たっている場合は直前に指していた手を優先する
        let pointing_hand = match (*hits.get(HandSide::Left), *hits.get(HandSide::Right)) {
            (Some(_), Some(_)) => Some(self.hud_pointer_hand.unwrap_or(HandSide::Right)),
            (Some(_), None) => Some(HandSide::Left),
            (None, Some(_)) => Some(HandSide::Right),
            (None, None) => None,
        };
        if let Some(hand) = pointing_hand {
            if self.hud_pointer_hand != Some(hand) {
                // 操作手が切り替わった直後は、新しい手の前フレーム押下状態を TouchTracker へ同期する。
                // これにより、片手でトリガーを押し続けたまま反対手で初押しする操作が 1 回目で反応し、
                // かつパネル外からトリガーを握ったまま掃き入れた誤押下も防止できる。
                self.touch
                    .sync_trigger_pressed(*self.hud_prev_pressed.get(hand));
            }
            self.hud_pointer_hand = Some(hand);
        }
        let hit = pointing_hand.and_then(|hand| *hits.get(hand));
        let trigger_hand = pointing_hand.or(self.hud_pointer_hand);
        let trigger_pressed = trigger_hand.is_some_and(|hand| *pressed.get(hand));

        let visible_now = true;
        let touch_update = self.touch.update(
            hit,
            trigger_pressed,
            &self.last_targets,
            &touch,
            visible_now,
            now,
        );
        self.hud_prev_pressed = pressed;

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
        if !self.backend.is_connected() {
            self.finish_disconnected_frame(now);
            return;
        }

        if let Some(e) = self.sync_info_overlay(now, layout.info, hud.info_width_m, hud.info_alpha)
            && frame_error.is_none()
        {
            frame_error = Some(e);
        }
        if !self.backend.is_connected() {
            self.finish_disconnected_frame(now);
            return;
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

    /// ボタンなしの視界固定（パッシブ情報欄のみ）を処理する 1 フレーム分の処理。
    ///
    /// メインのボタンオーバーレイとカーソルを非表示にし、光線交差判定やトリガー処理を行わない。
    fn step_head_locked_passive(
        &mut self,
        hud: &crate::types::HeadLockedConfig,
        sort_order: u32,
        now: Instant,
    ) {
        let mut frame_error: Option<String> = None;
        let info_pose = compute_head_locked_info_only_pose(hud);

        self.touch = TouchTracker::new();
        self.reset_hud_hand_state();
        self.last_hovered_id = None;
        self.last_cursor_uv = None;
        self.last_cursor_pressing = false;
        self.last_targets.clear();
        self.last_interaction_locked = false;

        if self.cursor_overlay_ready
            && let Err(e) = self.backend.set_slot_pose(OverlaySlot::Cursor, 0, None)
        {
            frame_error = Some(e.to_string());
        }

        if self.last_visible_sent != Some(false) {
            match self.backend.set_overlay_visible(false) {
                Ok(()) => self.last_visible_sent = Some(false),
                Err(e) => {
                    if frame_error.is_none() {
                        frame_error = Some(e.to_string());
                    }
                }
            }
        }

        if let Some(e) = self.sync_info_overlay(now, info_pose, hud.info_width_m, hud.info_alpha)
            && frame_error.is_none()
        {
            frame_error = Some(e);
        }
        if !self.backend.is_connected() {
            self.finish_disconnected_frame(now);
            return;
        }

        let visible_now = info_pose.is_some();
        if let Some(diag_err) = self.update_diagnostics(
            now,
            DiagnosticsFrameInput {
                visible: visible_now,
                effective_mount_preset: self.config.mount_preset,
                auto_evaded: false,
                effective_sort_order: sort_order,
                tracking: None,
                panel_world: None,
                touch_hit: None,
                watch_metrics: None,
                interaction_locked: false,
                trigger_pressed: false,
                cursor_pressing: false,
            },
        ) && frame_error.is_none()
        {
            frame_error = Some(diag_err);
        }

        self.last_error = frame_error;
        self.sync_status_snapshot(visible_now, self.config.mount_preset, false);
    }

    /// 視界固定へ切り替えたときの初期化。手首の取り合い（ピア登録）から抜ける。
    pub(super) fn enter_head_locked(&mut self) {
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
        self.reset_hud_hand_state();
        self.last_interaction_locked = false;
        self.last_auto_evaded = false;
        self.last_effective_mount_preset = self.config.mount_preset;
        self.last_mount_rel_sent = None;
        self.overlay_props_dirty = true;
        self.mark_panel_dirty();
        self.mark_info_dirty();
        self.hud_active = true;
    }

    /// 視界固定から手首へ戻したときの後始末。情報欄を隠し、手首用の設定を送り直させる。
    pub(super) fn leave_head_locked(&mut self) {
        if self.last_info_pose_sent.is_some() {
            match self
                .backend
                .set_slot_pose(OverlaySlot::Info, HMD_DEVICE_INDEX, None)
            {
                Ok(()) => self.last_info_pose_sent = None,
                Err(e) => self.last_error = Some(e.to_string()),
            }
        }
        self.touch = TouchTracker::new();
        self.reset_hud_hand_state();
        self.last_mount_rel_sent = None;
        self.overlay_props_dirty = true;
        self.mark_panel_dirty();
        self.hud_active = false;
    }

    /// 視界固定時の左右コントローラ入力状態をリセットする。
    pub(super) fn reset_hud_hand_state(&mut self) {
        self.hud_triggers
            .for_each_mut(super::super::gesture::TriggerState::reset);
        self.hud_prev_pressed = HandedState::new(false, false);
        self.hud_pointer_hand = None;
    }

    /// 視界固定時の情報欄オーバーレイを作成し、画像と HMD 基準姿勢を反映する。
    ///
    /// `rel` が `None`（情報欄を表示しない設定）の場合は非表示にする。
    fn sync_info_overlay(
        &mut self,
        now: Instant,
        rel: Option<Mat34>,
        width_m: f32,
        alpha: f32,
    ) -> Option<String> {
        let mut error = None;
        if self.info_overlay_ready.is_none() {
            let key = format!("toolkit-vr.{}.info", self.identity.app_id);
            let name = format!("{} info", self.identity.display_name);
            let ready = match self
                .backend
                .ensure_slot_overlay(OverlaySlot::Info, &key, &name)
            {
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
                match self
                    .backend
                    .set_slot_pose(OverlaySlot::Info, HMD_DEVICE_INDEX, None)
                {
                    Ok(()) => self.last_info_pose_sent = None,
                    Err(e) => return Some(e.to_string()),
                }
            }
            return error;
        };

        let alpha_bits = alpha.to_bits();
        let alpha_changed = self
            .cached_info_panel
            .as_ref()
            .is_none_or(|(bits, _)| *bits != alpha_bits);
        let info_out_of_sync = self.uploaded_info_gen != self.info_content_gen;
        let info_needs_upload = self.info_dirty || info_out_of_sync || alpha_changed;
        let info_interval_elapsed = self.last_info_upload.is_none_or(|prev| {
            now.saturating_duration_since(prev) >= self.config.min_upload_interval()
        });
        if info_needs_upload {
            if self.can_attempt_upload(now) && info_interval_elapsed {
                if alpha_changed {
                    let info = self.renderer.render_hud_info(&self.spec, alpha);
                    self.cached_info_panel = Some((alpha_bits, info));
                }
                if let Some((_, info)) = self.cached_info_panel.as_ref() {
                    match self.backend.set_slot_appearance(
                        OverlaySlot::Info,
                        info.width,
                        info.height,
                        &info.rgba,
                        width_m,
                        self.config.sort_order,
                    ) {
                        Ok(()) => {
                            self.info_dirty = false;
                            self.uploaded_info_gen = self.info_content_gen;
                            self.last_info_upload = Some(now);
                            self.record_upload_success();
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            self.handle_upload_error(now, msg.clone());
                            return Some(msg);
                        }
                    }
                }
            } else if !self.can_attempt_upload(now) && error.is_none() {
                error.clone_from(&self.last_error);
            }
        }
        if self.last_info_pose_sent != Some(rel) {
            match self
                .backend
                .set_slot_pose(OverlaySlot::Info, HMD_DEVICE_INDEX, Some(&rel))
            {
                Ok(()) => self.last_info_pose_sent = Some(rel),
                Err(e) => return Some(e.to_string()),
            }
        }
        error
    }
}

/// 視界固定時のボタン群と情報欄を、設定した位置関係どおりに並べたプレビュー画像を描く。
pub(super) fn render_head_locked_preview(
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
