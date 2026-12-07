//! 腕時計チラ見ジェスチャー判定および物理タッチ状態機械。

use std::time::{Duration, Instant};

use crate::math::{Mat34, PanelLocalPoint, angle_between_deg};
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
    /// `interaction_locked` が `true`（反対手がホバー圏内または押下中）かつ現在表示中の場合、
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
    /// ホバー／押下中のカーソル UV 位置。
    pub cursor_uv: Option<(f32, f32)>,
    /// 現在パネル面に押し込み中かどうか。
    pub cursor_pressing: bool,
}

/// 指先ローカル座標がパネルのホバー／押下操作圏内にあるかを返す。
pub fn is_point_in_interaction_zone(pt: PanelLocalPoint, cfg: &TouchConfig) -> bool {
    if !pt.is_finite() {
        return false;
    }
    let safe_cfg = cfg.sanitized();
    let inside_panel = (0.0..=1.0).contains(&pt.u) && (0.0..=1.0).contains(&pt.v);
    let min_hover = safe_cfg.press_min_depth_m - 0.005;
    inside_panel && pt.depth_m >= min_hover && pt.depth_m <= safe_cfg.hover_depth_m
}

/// 反対側コントローラ先端による物理タッチ状態機械。
#[derive(Debug, Clone, Default)]
pub struct TouchTracker {
    latched: bool,
    last_trigger: Option<Instant>,
}

impl TouchTracker {
    /// 新しいタッチトラッカーを生成する。
    pub const fn new() -> Self {
        Self {
            latched: false,
            last_trigger: None,
        }
    }

    /// 押下ラッチをリセットする。
    pub fn reset(&mut self) {
        self.latched = false;
    }

    /// 指先ローカル座標とターゲット一覧からホバー・押下を判定する。
    pub fn update(
        &mut self,
        point: Option<PanelLocalPoint>,
        targets: &[TouchTarget],
        cfg: &TouchConfig,
        panel_visible: bool,
        now: Instant,
    ) -> TouchUpdate {
        if !panel_visible {
            self.latched = false;
            return TouchUpdate::default();
        }
        let Some(pt) = point.filter(|p| p.is_finite()) else {
            self.latched = false;
            return TouchUpdate::default();
        };

        let safe_cfg = cfg.sanitized();
        let inside_panel = (0.0..=1.0).contains(&pt.u) && (0.0..=1.0).contains(&pt.v);
        if !inside_panel || pt.depth_m > safe_cfg.release_depth_m {
            self.latched = false;
        }

        let min_press = safe_cfg.press_min_depth_m;
        let min_hover = min_press - 0.005;
        let in_hover_depth = pt.depth_m >= min_hover && pt.depth_m <= safe_cfg.hover_depth_m;
        if !inside_panel || !in_hover_depth {
            return TouchUpdate::default();
        }

        let hovered_id = targets
            .iter()
            .find(|t| t.enabled && t.contains(pt.u, pt.v))
            .map(|t| t.id.clone());

        let is_pressing = pt.depth_m >= min_press && pt.depth_m <= safe_cfg.press_depth_m;
        let debounce = Duration::from_millis(safe_cfg.debounce_ms);
        let debounce_ok = self
            .last_trigger
            .is_none_or(|prev| now.duration_since(prev) >= debounce);

        let mut triggered_id = None;
        if is_pressing
            && !self.latched
            && debounce_ok
            && let Some(ref hit_id) = hovered_id
        {
            self.latched = true;
            self.last_trigger = Some(now);
            triggered_id = Some(hit_id.clone());
        }

        TouchUpdate {
            hovered_id,
            triggered_id,
            cursor_uv: Some((pt.u, pt.v)),
            cursor_pressing: is_pressing,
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

    #[test]
    fn touch_press_respects_latch_and_debounce() {
        let cfg = TouchConfig::default();
        let mut tracker = TouchTracker::new();
        let targets = vec![TouchTarget {
            id: "record".to_string(),
            u_min: 0.1,
            u_max: 0.9,
            v_min: 0.2,
            v_max: 0.5,
            enabled: true,
        }];
        let t0 = Instant::now();

        // ホバーのみ（3cm 手前）
        let hover = tracker.update(
            Some(PanelLocalPoint {
                u: 0.5,
                v: 0.35,
                depth_m: 0.03,
            }),
            &targets,
            &cfg,
            true,
            t0,
        );
        assert_eq!(hover.hovered_id.as_deref(), Some("record"));
        assert!(hover.triggered_id.is_none());

        // 押し込み（0.8cm 手前）→ 発火
        let press1 = tracker.update(
            Some(PanelLocalPoint {
                u: 0.5,
                v: 0.35,
                depth_m: 0.008,
            }),
            &targets,
            &cfg,
            true,
            t0 + Duration::from_millis(50),
        );
        assert_eq!(press1.triggered_id.as_deref(), Some("record"));

        // 押し込み継続中はラッチにより二重発火しない
        let hold = tracker.update(
            Some(PanelLocalPoint {
                u: 0.5,
                v: 0.35,
                depth_m: 0.005,
            }),
            &targets,
            &cfg,
            true,
            t0 + Duration::from_millis(600),
        );
        assert!(hold.triggered_id.is_none());

        // 3cm まで離脱してラッチ解除
        let _ = tracker.update(
            Some(PanelLocalPoint {
                u: 0.5,
                v: 0.35,
                depth_m: 0.035,
            }),
            &targets,
            &cfg,
            true,
            t0 + Duration::from_millis(700),
        );

        // 再押下（デバウンス経過済み）→ 再発火
        let press2 = tracker.update(
            Some(PanelLocalPoint {
                u: 0.5,
                v: 0.35,
                depth_m: 0.008,
            }),
            &targets,
            &cfg,
            true,
            t0 + Duration::from_millis(750),
        );
        assert_eq!(press2.triggered_id.as_deref(), Some("record"));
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
    fn touch_press_tolerates_penetration_down_to_press_min_depth() {
        let cfg = TouchConfig::default();
        assert!((cfg.press_min_depth_m - (-0.045)).abs() < 1e-6);

        let mut tracker = TouchTracker::new();
        let targets = vec![TouchTarget {
            id: "btn".to_string(),
            u_min: 0.1,
            u_max: 0.9,
            v_min: 0.1,
            v_max: 0.9,
            enabled: true,
        }];
        let t0 = Instant::now();

        // 裏抜け -3.8cm（旧仕様 -2.0cm では消失していた深度）でも押下認識する
        let deep_press = tracker.update(
            Some(PanelLocalPoint {
                u: 0.5,
                v: 0.5,
                depth_m: -0.038,
            }),
            &targets,
            &cfg,
            true,
            t0,
        );
        assert_eq!(deep_press.triggered_id.as_deref(), Some("btn"));
        assert!(deep_press.cursor_pressing);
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

        // 非有限タッチ座標は操作圏外扱いになり発火しない
        let touch_cfg = TouchConfig::default();
        let nan_pt = PanelLocalPoint {
            u: f32::NAN,
            v: 0.5,
            depth_m: 0.005,
        };
        assert!(!is_point_in_interaction_zone(nan_pt, &touch_cfg));

        let mut touch = TouchTracker::new();
        let targets = vec![TouchTarget {
            id: "btn".to_string(),
            u_min: 0.0,
            u_max: 1.0,
            v_min: 0.0,
            v_max: 1.0,
            enabled: true,
        }];
        let upd = touch.update(Some(nan_pt), &targets, &touch_cfg, true, Instant::now());
        assert!(upd.hovered_id.is_none());
        assert!(upd.triggered_id.is_none());
        assert!(upd.cursor_uv.is_none());
    }
}
