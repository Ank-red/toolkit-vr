//! 腕時計チラ見ジェスチャー判定および指してトリガーで押す操作の状態機械。

use std::time::{Duration, Instant};

use crate::math::{Mat34, PanelRayHit, angle_between_deg};
use crate::types::{TouchConfig, WatchGestureConfig};

/// 腕時計チラ見判定で算出された距離と角度の計測値。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WatchGestureMetrics {
    /// HMD とパネル中心間の距離 [m]。
    pub distance_m: f32,
    /// パネル前面法線と HMD 方向ベクトル間の角度 [deg]。
    pub normal_angle_deg: f32,
    /// HMD 視線ベクトルとパネル方向ベクトル間の角度 [deg]。
    pub gaze_angle_deg: f32,
}

impl WatchGestureMetrics {
    /// すべての計測値が有限値かどうかを返す。
    pub fn is_finite(self) -> bool {
        self.distance_m.is_finite()
            && self.normal_angle_deg.is_finite()
            && self.gaze_angle_deg.is_finite()
    }
}

/// HMD とパネルのワールド姿勢からチラ見距離・法線角度・視線角度を算出する。
pub fn compute_watch_gesture_metrics(
    hmd_world: &Mat34,
    panel_world: &Mat34,
) -> WatchGestureMetrics {
    if !hmd_world.is_finite() || !panel_world.is_finite() {
        return WatchGestureMetrics {
            distance_m: f32::NAN,
            normal_angle_deg: 180.0,
            gaze_angle_deg: 180.0,
        };
    }
    let hmd_pos = hmd_world.position();
    let panel_pos = panel_world.position();
    let to_hmd = hmd_pos - panel_pos;
    let to_panel = panel_pos - hmd_pos;
    WatchGestureMetrics {
        distance_m: to_hmd.length(),
        normal_angle_deg: angle_between_deg(panel_world.normal_pos_z(), to_hmd),
        gaze_angle_deg: angle_between_deg(hmd_world.forward_neg_z(), to_panel),
    }
}

/// 腕時計を見るジェスチャーによる表示・非表示をヒステリシス付きで管理する。
#[derive(Debug, Clone, Default)]
pub struct WatchVisibilityTracker {
    visible: bool,
}

impl WatchVisibilityTracker {
    /// 新しいトラッカーを生成する（初期状態は非表示）。
    pub const fn new() -> Self {
        Self { visible: false }
    }

    /// 現在の可視状態を返す。
    pub const fn is_visible(&self) -> bool {
        self.visible
    }

    /// 状態を強制的に非表示へリセットする（コントローラロスト時等）。
    pub fn reset(&mut self) {
        self.visible = false;
    }

    /// HMD とパネルのワールド姿勢から可視状態を更新し、最新の可視状態を返す。
    pub fn update(
        &mut self,
        hmd_world: &Mat34,
        panel_world: &Mat34,
        cfg: &WatchGestureConfig,
    ) -> bool {
        self.update_with_interaction_lock(hmd_world, panel_world, cfg, false)
    }

    /// HMD とパネルのワールド姿勢から可視状態を更新し、最新の可視状態を返す。
    ///
    /// `interaction_locked` が `true`（反対手でパネルを指している）かつ現在表示中の場合、
    /// 斜めタッチ操作時の角度ブレによる非表示遷移を一時ロックして操作キャンセルを防ぐ。
    pub fn update_with_interaction_lock(
        &mut self,
        hmd_world: &Mat34,
        panel_world: &Mat34,
        cfg: &WatchGestureConfig,
        interaction_locked: bool,
    ) -> bool {
        if !cfg.enabled {
            self.visible = true;
            return true;
        }

        let safe_cfg = cfg.sanitized();
        let metrics = compute_watch_gesture_metrics(hmd_world, panel_world);
        if !metrics.is_finite() {
            self.visible = false;
            return false;
        }
        let dist = metrics.distance_m;
        let normal_angle = metrics.normal_angle_deg;
        let gaze_angle = metrics.gaze_angle_deg;

        if self.visible {
            let too_close = dist < safe_cfg.min_distance_m * 0.7;
            let too_far = dist > safe_cfg.max_distance_m * 1.15;
            let turned_away = normal_angle > safe_cfg.hide_normal_angle_deg;
            let looked_away = gaze_angle > safe_cfg.hide_gaze_angle_deg;
            let angle_hidden = !interaction_locked && (turned_away || looked_away);
            if too_close || too_far || angle_hidden {
                self.visible = false;
            }
        } else {
            let in_range = dist >= safe_cfg.min_distance_m && dist <= safe_cfg.max_distance_m;
            let facing_user = normal_angle <= safe_cfg.show_normal_angle_deg;
            let looking_at = gaze_angle <= safe_cfg.show_gaze_angle_deg;
            if in_range && facing_user && looking_at {
                self.visible = true;
            }
        }

        self.visible
    }
}

/// パネル上のタッチ可能矩形領域（正規化 UV 座標）。
#[derive(Debug, Clone, PartialEq)]
pub struct TouchTarget {
    /// ターゲット識別子（ユーザーボタン ID または内部システム ID）。
    pub id: String,
    /// 左端 U (0.0..=1.0)。
    pub u_min: f32,
    /// 右端 U (0.0..=1.0)。
    pub u_max: f32,
    /// 上端 V (0.0..=1.0)。
    pub v_min: f32,
    /// 下端 V (0.0..=1.0)。
    pub v_max: f32,
    /// 操作を受け付けるか。
    pub enabled: bool,
}

impl TouchTarget {
    /// UV 座標が矩形内に含まれるかを返す。
    pub fn contains(&self, u: f32, v: f32) -> bool {
        u.is_finite()
            && v.is_finite()
            && self.u_min.is_finite()
            && self.u_max.is_finite()
            && self.v_min.is_finite()
            && self.v_max.is_finite()
            && u >= self.u_min
            && u <= self.u_max
            && v >= self.v_min
            && v <= self.v_max
    }
}

/// 1 フレームのタッチ判定結果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TouchUpdate {
    /// 現在ホバー中のターゲット ID。
    pub hovered_id: Option<String>,
    /// このフレームで押下発火したターゲット ID。
    pub triggered_id: Option<String>,
    /// カーソルの UV 位置（光線がパネル上に当たっている間のみ）。
    pub cursor_uv: Option<(f32, f32)>,
    /// カーソルがパネル上にある状態でトリガーを引いているかどうか。
    pub cursor_pressing: bool,
}

/// トリガーを引いたとみなす押し込み量。
pub const TRIGGER_PRESS_THRESHOLD: f32 = 0.70;
/// トリガーを離したとみなす押し込み量。
pub const TRIGGER_RELEASE_THRESHOLD: f32 = 0.30;

/// トリガーの押し込み量 (0.0..=1.0) からヒステリシス付きで押下状態を判定する。
#[derive(Debug, Clone, Copy, Default)]
pub struct TriggerState {
    pressed: bool,
}

impl TriggerState {
    /// 新しい判定器を生成する（初期状態は離している）。
    pub const fn new() -> Self {
        Self { pressed: false }
    }

    /// 現在の押下状態を返す。
    pub const fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// 押し込み量を反映し、最新の押下状態を返す。非有限値は離したものとして扱う。
    pub fn update(&mut self, value: f32) -> bool {
        let v = if value.is_finite() { value } else { 0.0 };
        if self.pressed {
            if v <= TRIGGER_RELEASE_THRESHOLD {
                self.pressed = false;
            }
        } else if v >= TRIGGER_PRESS_THRESHOLD {
            self.pressed = true;
        }
        self.pressed
    }

    /// 押下状態を離した状態へ戻す。
    pub fn reset(&mut self) {
        self.pressed = false;
    }
}

/// 光線の当たり位置がパネルの操作圏内（パネル矩形内かつ最大距離以内）にあるかを返す。
pub fn is_hit_in_interaction_zone(hit: PanelRayHit, cfg: &TouchConfig) -> bool {
    hit.is_finite()
        && hit.is_inside_panel()
        && hit.distance_m >= 0.0
        && hit.distance_m <= cfg.sanitized().ray_max_distance_m
}

/// 反対側コントローラで指してトリガーで押す操作の状態機械。
///
/// トリガーを引いた瞬間（離した状態から引いた状態へ変わったフレーム）に
/// カーソル下のボタンだけを押下する。トリガーを引いたままカーソルをボタンへ
/// 重ねても押下しない。
#[derive(Debug, Clone, Default)]
pub struct TouchTracker {
    trigger_was_pressed: bool,
    last_trigger: Option<Instant>,
}

impl TouchTracker {
    /// 新しいタッチトラッカーを生成する。
    pub const fn new() -> Self {
        Self {
            trigger_was_pressed: false,
            last_trigger: None,
        }
    }

    /// 操作対象の手を切り替えた際、新しい手の前フレーム押下状態へ内部状態を同期する。
    pub fn sync_trigger_pressed(&mut self, was_pressed: bool) {
        self.trigger_was_pressed = was_pressed;
    }

    /// 光線の当たり位置・トリガー状態・ターゲット一覧からホバー・押下を判定する。
    pub fn update(
        &mut self,
        hit: Option<PanelRayHit>,
        trigger_pressed: bool,
        targets: &[TouchTarget],
        cfg: &TouchConfig,
        panel_visible: bool,
        now: Instant,
    ) -> TouchUpdate {
        let trigger_edge = trigger_pressed && !self.trigger_was_pressed;
        self.trigger_was_pressed = trigger_pressed;

        if !panel_visible {
            return TouchUpdate::default();
        }
        let Some(hit) = hit.filter(|h| is_hit_in_interaction_zone(*h, cfg)) else {
            return TouchUpdate::default();
        };

        let safe_cfg = cfg.sanitized();
        let hovered_id = targets
            .iter()
            .find(|t| t.enabled && t.contains(hit.u, hit.v))
            .map(|t| t.id.clone());

        let debounce = Duration::from_millis(safe_cfg.debounce_ms);
        let debounce_ok = self
            .last_trigger
            .is_none_or(|prev| now.duration_since(prev) >= debounce);

        let mut triggered_id = None;
        if trigger_edge
            && debounce_ok
            && let Some(ref hit_id) = hovered_id
        {
            self.last_trigger = Some(now);
            triggered_id = Some(hit_id.clone());
        }

        TouchUpdate {
            hovered_id,
            triggered_id,
            cursor_uv: Some((hit.u, hit.v)),
            cursor_pressing: trigger_pressed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec3;

    #[test]
    fn watch_gesture_hysteresis_behaves_properly() {
        let cfg = WatchGestureConfig::default();
        let mut tracker = WatchVisibilityTracker::new();

        // HMD: 原点で -Z 方向を見ている
        let hmd = Mat34::identity();
        // パネル: 前方 0.40m で +Z（HMD 側）を向いている
        let facing = Mat34::from_translation(0.0, 0.0, -0.40);
        assert!(tracker.update(&hmd, &facing, &cfg));

        // 60 度傾けても hide しきい値 (65 度) 未満なので維持される
        let pos = Vec3::new(0.0, 0.0, -0.40);
        let tilted_60 = Mat34::from_translation_euler_deg(pos, 60.0, 0.0, 0.0);
        assert!(tracker.update(&hmd, &tilted_60, &cfg));

        // 75 度傾けると非表示になる
        let tilted_75 = Mat34::from_translation_euler_deg(pos, 75.0, 0.0, 0.0);
        assert!(!tracker.update(&hmd, &tilted_75, &cfg));

        // 60 度に戻しても show しきい値 (55 度) を超えているためまだ非表示
        assert!(!tracker.update(&hmd, &tilted_60, &cfg));

        // 正面に戻すと再表示される
        assert!(tracker.update(&hmd, &facing, &cfg));
    }

    fn hit(u: f32, v: f32) -> Option<PanelRayHit> {
        Some(PanelRayHit {
            u,
            v,
            distance_m: 0.15,
        })
    }

    fn record_target() -> Vec<TouchTarget> {
        vec![TouchTarget {
            id: "record".to_string(),
            u_min: 0.1,
            u_max: 0.9,
            v_min: 0.2,
            v_max: 0.5,
            enabled: true,
        }]
    }

    #[test]
    fn pointing_without_trigger_only_hovers() {
        let cfg = TouchConfig::default();
        let mut tracker = TouchTracker::new();
        let targets = record_target();
        let t0 = Instant::now();

        for i in 0..10 {
            let upd = tracker.update(
                hit(0.5, 0.35),
                false,
                &targets,
                &cfg,
                true,
                t0 + Duration::from_millis(16 * i),
            );
            assert_eq!(upd.hovered_id.as_deref(), Some("record"));
            assert!(upd.triggered_id.is_none());
            assert!(!upd.cursor_pressing);
        }
    }

    #[test]
    fn trigger_press_fires_once_on_rising_edge_and_respects_debounce() {
        let cfg = TouchConfig::default();
        let mut tracker = TouchTracker::new();
        let targets = record_target();
        let t0 = Instant::now();

        let _ = tracker.update(hit(0.5, 0.35), false, &targets, &cfg, true, t0);

        // 引いた瞬間に発火
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let press1 = tracker.update(hit(0.5, 0.35), true, &targets, &cfg, true, ms(50));
        assert_eq!(press1.triggered_id.as_deref(), Some("record"));
        assert!(press1.cursor_pressing);

        // 引いたままでは二重発火しない
        let hold = tracker.update(hit(0.5, 0.35), true, &targets, &cfg, true, ms(600));
        assert!(hold.triggered_id.is_none());

        // 離して引き直すと再発火する（前回から 350ms 以上経過）
        let _ = tracker.update(hit(0.5, 0.35), false, &targets, &cfg, true, ms(650));
        let again = tracker.update(hit(0.5, 0.35), true, &targets, &cfg, true, ms(670));
        assert_eq!(again.triggered_id.as_deref(), Some("record"));

        // 前回の発火から 350ms 以内の引き直しは発火しない
        let _ = tracker.update(hit(0.5, 0.35), false, &targets, &cfg, true, ms(700));
        let bounced = tracker.update(hit(0.5, 0.35), true, &targets, &cfg, true, ms(720));
        assert!(bounced.triggered_id.is_none());
    }

    #[test]
    fn sweeping_onto_button_with_trigger_held_does_not_fire() {
        let cfg = TouchConfig::default();
        let mut tracker = TouchTracker::new();
        let targets = record_target();
        let t0 = Instant::now();

        // パネル外でトリガーを引き、そのままボタンへ重ねる
        let _ = tracker.update(None, true, &targets, &cfg, true, t0);
        let swept = tracker.update(
            hit(0.5, 0.35),
            true,
            &targets,
            &cfg,
            true,
            t0 + Duration::from_millis(100),
        );
        assert_eq!(swept.hovered_id.as_deref(), Some("record"));
        assert!(swept.triggered_id.is_none());
    }

    #[test]
    fn hits_outside_panel_or_beyond_reach_are_ignored() {
        let cfg = TouchConfig::default();
        let mut tracker = TouchTracker::new();
        let targets = record_target();
        let t0 = Instant::now();

        let outside = tracker.update(hit(1.2, 0.35), true, &targets, &cfg, true, t0);
        assert!(outside.cursor_uv.is_none());
        assert!(outside.triggered_id.is_none());

        let far = Some(PanelRayHit {
            u: 0.5,
            v: 0.35,
            distance_m: cfg.ray_max_distance_m + 0.1,
        });
        let _ = tracker.update(None, false, &targets, &cfg, true, t0);
        let upd = tracker.update(far, true, &targets, &cfg, true, t0);
        assert!(upd.cursor_uv.is_none());
        assert!(upd.triggered_id.is_none());
    }

    #[test]
    fn trigger_state_uses_hysteresis_and_rejects_non_finite_values() {
        let mut st = TriggerState::new();
        assert!(!st.update(0.5));
        assert!(st.update(0.8));
        assert!(st.update(0.5));
        assert!(!st.update(0.2));
        assert!(st.update(1.0));
        assert!(!st.update(f32::NAN));
    }

    #[test]
    fn watch_gesture_locks_visibility_during_hover_or_press() {
        let cfg = WatchGestureConfig::default();
        let mut tracker = WatchVisibilityTracker::new();
        let hmd = Mat34::identity();
        let pos = Vec3::new(0.0, 0.0, -0.40);
        let facing = Mat34::from_translation(pos.x, pos.y, pos.z);
        assert!(tracker.update(&hmd, &facing, &cfg));

        // 75 度傾けても interaction_locked = true なら表示維持される
        let tilted_75 = Mat34::from_translation_euler_deg(pos, 75.0, 0.0, 0.0);
        assert!(tracker.update_with_interaction_lock(&hmd, &tilted_75, &cfg, true));

        // ロック解除すると通常通り非表示に戻る
        assert!(!tracker.update_with_interaction_lock(&hmd, &tilted_75, &cfg, false));
    }

    #[test]
    fn non_finite_poses_and_touch_points_do_not_stick_visibility_or_trigger() {
        let cfg = WatchGestureConfig::default();
        let mut vis = WatchVisibilityTracker::new();
        let hmd = Mat34::identity();
        let facing = Mat34::from_translation(0.0, 0.0, -0.40);
        assert!(vis.update(&hmd, &facing, &cfg));

        // 表示中に NaN / Infinity 姿勢が混入しても永久表示固着せず非表示へ倒れること
        let nan_pose = Mat34::from_translation(f32::NAN, 0.0, -0.40);
        assert!(!vis.update_with_interaction_lock(&hmd, &nan_pose, &cfg, true));
        assert!(!vis.is_visible());

        assert!(vis.update(&hmd, &facing, &cfg));
        let inf_pose = Mat34::from_translation(0.0, 0.0, f32::INFINITY);
        assert!(!vis.update_with_interaction_lock(&inf_pose, &facing, &cfg, false));

        // 異常設定（NaN）でもパニック・固着せず既定値へフォールバックすること
        let bad_cfg = WatchGestureConfig {
            enabled: true,
            show_normal_angle_deg: f32::NAN,
            hide_normal_angle_deg: f32::NAN,
            show_gaze_angle_deg: f32::INFINITY,
            hide_gaze_angle_deg: f32::NEG_INFINITY,
            min_distance_m: f32::NAN,
            max_distance_m: f32::NAN,
        };
        assert!(vis.update(&hmd, &facing, &bad_cfg));
        let away = Mat34::from_translation(0.0, 0.0, -5.0);
        assert!(!vis.update(&hmd, &away, &bad_cfg));

        // 非有限の当たり位置は操作圏外扱いになり発火しない
        let touch_cfg = TouchConfig::default();
        let nan_hit = PanelRayHit {
            u: f32::NAN,
            v: 0.5,
            distance_m: 0.1,
        };
        assert!(!is_hit_in_interaction_zone(nan_hit, &touch_cfg));

        let mut touch = TouchTracker::new();
        let targets = vec![TouchTarget {
            id: "btn".to_string(),
            u_min: 0.0,
            u_max: 1.0,
            v_min: 0.0,
            v_max: 1.0,
            enabled: true,
        }];
        let upd = touch.update(
            Some(nan_hit),
            true,
            &targets,
            &touch_cfg,
            true,
            Instant::now(),
        );
        assert!(upd.hovered_id.is_none());
        assert!(upd.triggered_id.is_none());
        assert!(upd.cursor_uv.is_none());
    }
}
