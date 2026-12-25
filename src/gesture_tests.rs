//! `gesture` モジュールの単体テスト。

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

fn hit(u: f32, v: f32) -> PanelRayHit {
    PanelRayHit {
        u,
        v,
        distance_m: 0.15,
    }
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
            Some(hit(0.5, 0.35)),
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

    let _ = tracker.update(Some(hit(0.5, 0.35)), false, &targets, &cfg, true, t0);

    // 引いた瞬間に発火
    let ms = |n: u64| t0 + Duration::from_millis(n);
    let press1 = tracker.update(Some(hit(0.5, 0.35)), true, &targets, &cfg, true, ms(50));
    assert_eq!(press1.triggered_id.as_deref(), Some("record"));
    assert!(press1.cursor_pressing);

    // 引いたままでは二重発火しない
    let hold = tracker.update(Some(hit(0.5, 0.35)), true, &targets, &cfg, true, ms(600));
    assert!(hold.triggered_id.is_none());

    // 離して引き直すと再発火する（前回から 350ms 以上経過）
    let _ = tracker.update(Some(hit(0.5, 0.35)), false, &targets, &cfg, true, ms(650));
    let again = tracker.update(Some(hit(0.5, 0.35)), true, &targets, &cfg, true, ms(670));
    assert_eq!(again.triggered_id.as_deref(), Some("record"));

    // 前回の発火から 350ms 以内の引き直しは発火しない
    let _ = tracker.update(Some(hit(0.5, 0.35)), false, &targets, &cfg, true, ms(700));
    let bounced = tracker.update(Some(hit(0.5, 0.35)), true, &targets, &cfg, true, ms(720));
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
        Some(hit(0.5, 0.35)),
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

    let outside = tracker.update(Some(hit(1.2, 0.35)), true, &targets, &cfg, true, t0);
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
