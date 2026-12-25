//! ポインター光線判定・カーソル専用オーバーレイ・ピア差分・外部競合自動退避テスト。

use std::fs;
use std::time::{Duration, Instant};

use super::super::present::{peers_differ_visibly, pointer_hit, pointer_ray_pose};
use super::super::*;
use super::{MockBackend, make_test_worker, pointer_test_setup, pointer_tracking};
use crate::backend::{
    TrackingSnapshot, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION,
    VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS,
};
use crate::math::{Mat34, Vec3};
use crate::types::{MountPreset, PeerInfo};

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
        f32::midpoint(target.u_min, target.u_max),
        f32::midpoint(target.v_min, target.v_max),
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
fn external_conflict_auto_evade_is_suppressed_while_interaction_locked() {
    let mut config = OverlayConfig {
        sort_order: 50,
        mount_preset: MountPreset::LeftInnerWrist,
        auto_evade_external: true,
        evade_sort_order_boost: 200,
        ..OverlayConfig::default()
    };
    config.touch.pointer_offset_m = [0.0, 0.0, 0.0];

    let left_pose = Mat34::from_translation_euler_deg(Vec3::new(0.0, 1.38, -0.35), 0.0, -90.0, 0.0);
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
    let (mut worker, test_dir) = make_test_worker("warp_lock", config, MockBackend::new(tracking));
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
