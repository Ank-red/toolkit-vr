//! `math` モジュールの単体テスト。

use super::*;

#[test]
fn rigid_inverse_roundtrip() {
    let m = Mat34::from_translation_euler_deg(Vec3::new(0.4, 1.2, -0.8), 25.0, -60.0, 15.0);
    let inv = m.inverse_rigid();
    let prod = m.mul_mat(&inv);
    let id = Mat34::identity();
    for r in 0..3 {
        for c in 0..4 {
            assert!((prod.m[r][c] - id.m[r][c]).abs() < 1e-4);
        }
    }
}

#[test]
fn world_point_maps_to_expected_panel_uv() {
    let panel = Mat34::from_translation(0.0, 1.0, -0.5);
    // パネル中心の 2cm 手前 (+Z)
    let center = world_point_to_panel_local(&panel, Vec3::new(0.0, 1.0, -0.48), 0.20, 0.25);
    assert!((center.u - 0.5).abs() < 1e-5);
    assert!((center.v - 0.5).abs() < 1e-5);
    assert!((center.depth_m - 0.02).abs() < 1e-5);

    // 左上角 (x = -0.10, y = +0.125)
    let corner = Vec3::new(-0.10, 1.125, -0.5);
    let top_left = world_point_to_panel_local(&panel, corner, 0.20, 0.25);
    assert!(top_left.u.abs() < 1e-5);
    assert!(top_left.v.abs() < 1e-5);
    assert!(top_left.depth_m.abs() < 1e-5);
}

#[test]
fn stacked_mount_shifts_along_forearm_without_overlap() {
    let panel_h = 0.18_f32;

    // どのプリセットも前腕軸（+Z）に沿う寸法はパネル縦幅
    for preset in [
        MountPreset::LeftInnerWrist,
        MountPreset::LeftForearm,
        MountPreset::LeftBackHand,
        MountPreset::RightInnerWrist,
    ] {
        let m0 = compute_mount_matrix(preset, &CustomOffset::default(), 0, panel_h);
        let m1 = compute_mount_matrix(preset, &CustomOffset::default(), 1, panel_h);
        let shift = m1.position().z - m0.position().z;
        assert!(
            (shift - (panel_h + STACK_MARGIN_M)).abs() < 1e-4,
            "{preset:?} の積み重ね間隔がパネル縦幅＋余白であること (shift={shift})"
        );
        // パネル上軸が前腕軸に沿っているため、縦幅分ずらせば重ならない
        assert!(m0.up_pos_y().z.abs() > 0.99);
    }
}

/// 腕を体の前へ伸ばして手元を見る姿勢で、パネルが HMD を向き、
/// 文字が横倒しにならない（上軸が指先・右軸が体の右側）ことを確認する。
fn assert_readable_from_hmd(label: &str, ctrl: Mat34, preset: MountPreset) {
    // HMD: (0, 1.6, 0) で -Z 前方を見ている
    let hmd_pos = Vec3::new(0.0, 1.60, 0.0);
    let mount = compute_mount_matrix(preset, &CustomOffset::default(), 0, 0.18);
    let panel = ctrl.mul_mat(&mount);
    let to_hmd = (hmd_pos - panel.position())
        .normalized()
        .expect("non-zero vector");
    let normal_angle = angle_between_deg(panel.normal_pos_z(), to_hmd);
    assert!(
        normal_angle < 50.0,
        "{label}: 法線が HMD を向き、表示しきい値 55° に余裕があること (angle={normal_angle})"
    );
    assert!(
        panel.up_pos_y().z < -0.95,
        "{label}: 上軸が指先（前方 -Z）を向くこと (up={:?})",
        panel.up_pos_y()
    );
    assert!(
        panel.right_pos_x().x > 0.95,
        "{label}: 右軸が体の右側（+X）を向くこと (right={:?})",
        panel.right_pos_x()
    );
}

#[test]
fn forward_arm_pose_faces_hmd_with_upright_text() {
    // 左手のひらを上へ向けて腕を前へ伸ばす姿勢
    // （コントローラ +X 手のひら側 → 上、+Y 親指側 → 左、-Z 指先 → 前方）
    let left_palm_up =
        Mat34::from_translation_euler_deg(Vec3::new(-0.15, 1.25, -0.35), 0.0, 0.0, 90.0);
    assert_readable_from_hmd("LeftInnerWrist", left_palm_up, MountPreset::LeftInnerWrist);
    assert_readable_from_hmd("LeftForearm", left_palm_up, MountPreset::LeftForearm);

    // 右手のひらを上へ向けて腕を前へ伸ばす姿勢
    // （コントローラ -X 手のひら側 → 上、+Y 親指側 → 右）
    let right_palm_up =
        Mat34::from_translation_euler_deg(Vec3::new(0.15, 1.25, -0.35), 0.0, 0.0, -90.0);
    assert_readable_from_hmd(
        "RightInnerWrist",
        right_palm_up,
        MountPreset::RightInnerWrist,
    );

    // 左手の甲を上へ向けて腕を前へ伸ばす姿勢
    // （コントローラ -X 手の甲側 → 上、+Y 親指側 → 右）
    let left_back_up =
        Mat34::from_translation_euler_deg(Vec3::new(-0.15, 1.25, -0.35), 0.0, 0.0, -90.0);
    assert_readable_from_hmd("LeftBackHand", left_back_up, MountPreset::LeftBackHand);
}

#[test]
fn mount_presets_sit_on_the_expected_side_of_the_hand() {
    let at = |preset| compute_mount_matrix(preset, &CustomOffset::default(), 0, 0.18);
    // 左手首内側・左前腕は手のひら側（+X）へ向く
    assert!(at(MountPreset::LeftInnerWrist).normal_pos_z().x > 0.9);
    assert!(at(MountPreset::LeftForearm).normal_pos_z().x > 0.9);
    assert!(
        at(MountPreset::LeftForearm).position().z > at(MountPreset::LeftInnerWrist).position().z
    );
    // 左手の甲は手の甲側（-X）に貼り付き、外側を向く
    let back = at(MountPreset::LeftBackHand);
    assert!(back.position().x < 0.0);
    assert!(back.normal_pos_z().x < -0.9);
    // 右手首内側は右手の手のひら側（-X）へ向く
    assert!(at(MountPreset::RightInnerWrist).normal_pos_z().x < -0.9);
}

#[test]
fn custom_offset_moves_in_panel_local_space_and_avoids_gimbal_lock() {
    let base = compute_mount_matrix(
        MountPreset::LeftInnerWrist,
        &CustomOffset::default(),
        0,
        0.18,
    );

    // パネルローカル +Z（法線手前方向）へ 3cm 移動
    let moved_z = compute_mount_matrix(
        MountPreset::LeftInnerWrist,
        &CustomOffset {
            z_m: 0.03,
            ..CustomOffset::default()
        },
        0,
        0.18,
    );
    let delta = moved_z.position() - base.position();
    let expected = base.normal_pos_z().scale(0.03);
    assert!((delta.x - expected.x).abs() < 1e-5);
    assert!((delta.y - expected.y).abs() < 1e-5);
    assert!((delta.z - expected.z).abs() < 1e-5);

    // LeftBackHand（基準 yaw=-90°・roll=90°）に対してさらに pitch=-15°・yaw=20°・roll=10° を加えても
    // 直交基底が崩れず（ジンバルロックせず）yaw と roll が独立に効くこと
    let yaw_only = compute_mount_matrix(
        MountPreset::LeftBackHand,
        &CustomOffset {
            pitch_deg: -15.0,
            yaw_deg: 20.0,
            ..CustomOffset::default()
        },
        0,
        0.18,
    );
    let roll_only = compute_mount_matrix(
        MountPreset::LeftBackHand,
        &CustomOffset {
            pitch_deg: -15.0,
            roll_deg: 20.0,
            ..CustomOffset::default()
        },
        0,
        0.18,
    );
    // ジンバルロックしていないので yaw と roll で異なる姿勢になる
    let normal_diff = (yaw_only.normal_pos_z() - roll_only.normal_pos_z()).length();
    assert!(
        normal_diff > 0.25,
        "yaw と roll が独立した回転として効くこと (diff={normal_diff})"
    );
    // 直交性・正規性確認
    assert!((yaw_only.normal_pos_z().length() - 1.0).abs() < 1e-5);
    assert!(yaw_only.normal_pos_z().dot(yaw_only.up_pos_y()).abs() < 1e-5);
}

#[test]
fn right_inner_wrist_mirrors_custom_offset_symmetrically() {
    let custom = CustomOffset {
        x_m: 0.02,
        y_m: 0.01,
        z_m: 0.03,
        pitch_deg: 5.0,
        yaw_deg: 12.0,
        roll_deg: -8.0,
    };
    let left = compute_mount_matrix(MountPreset::LeftInnerWrist, &custom, 0, 0.18);
    let right = compute_mount_matrix(MountPreset::RightInnerWrist, &custom, 0, 0.18);

    let lp = left.position();
    let rp = right.position();
    assert!((lp.x + rp.x).abs() < 1e-5);
    assert!((lp.y - rp.y).abs() < 1e-5);
    assert!((lp.z - rp.z).abs() < 1e-5);

    let ln = left.normal_pos_z();
    let rn = right.normal_pos_z();
    assert!((ln.x + rn.x).abs() < 1e-5);
    assert!((ln.y - rn.y).abs() < 1e-5);
    assert!((ln.z - rn.z).abs() < 1e-5);
}

#[test]
fn non_finite_inputs_fail_safely_in_math_helpers() {
    assert_eq!(
        angle_between_deg(Vec3::new(f32::NAN, 0.0, 1.0), Vec3::new(0.0, 0.0, 1.0)),
        180.0
    );
    assert_eq!(
        angle_between_deg(Vec3::new(f32::INFINITY, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)),
        180.0
    );
    assert!(Vec3::new(1e30, 1e30, 1e30).normalized().is_none());

    let bad_panel = Mat34::from_translation(f32::NAN, 0.0, 0.0);
    assert!(!bad_panel.is_finite());
    let local = world_point_to_panel_local(&bad_panel, Vec3::new(0.0, 0.0, 0.0), 0.145, 0.18);
    assert!(!local.is_finite());

    let bad_custom = CustomOffset {
        x_m: f32::NAN,
        y_m: f32::INFINITY,
        z_m: f32::NEG_INFINITY,
        pitch_deg: f32::NAN,
        yaw_deg: f32::INFINITY,
        roll_deg: f32::NEG_INFINITY,
    };
    let mount = compute_mount_matrix(MountPreset::LeftInnerWrist, &bad_custom, 0, f32::NAN);
    assert!(mount.is_finite());
}

#[test]
fn head_locked_buttons_sit_on_the_chosen_side_and_face_the_eyes() {
    for side in [ScreenSide::Left, ScreenSide::Right] {
        let cfg = HeadLockedConfig {
            side,
            horizontal_angle_deg: 30.0,
            vertical_angle_deg: -10.0,
            distance_m: 1.0,
            ..HeadLockedConfig::default()
        };
        let layout = compute_head_locked_layout(&cfg, 0.25, 0.12);
        let p = layout.buttons.position();
        // 前方・指定した側・やや下にある
        assert!(p.z < 0.0, "{side:?}: 前方にあること ({p:?})");
        match side {
            ScreenSide::Right => assert!(p.x > 0.3, "右側にあること ({p:?})"),
            ScreenSide::Left => assert!(p.x < -0.3, "左側にあること ({p:?})"),
        }
        assert!(p.y < 0.0, "やや下にあること ({p:?})");
        assert!(
            (p.length() - 1.0).abs() < 1e-4,
            "距離が設定どおりであること"
        );
        // 前面が目（原点）の方を向き、文字が上下逆にならない
        let to_eye = Vec3::new(-p.x, -p.y, -p.z).normalized().expect("dir");
        assert!(layout.buttons.normal_pos_z().dot(to_eye) > 0.999);
        assert!(layout.buttons.up_pos_y().y > 0.9);
    }
}

#[test]
fn head_locked_info_panel_follows_the_chosen_position() {
    let base = HeadLockedConfig {
        side: ScreenSide::Right,
        vertical_angle_deg: 0.0,
        ..HeadLockedConfig::default()
    };
    let bh = 0.25;
    let ih = 0.12;
    let shift = bh / 2.0 + HUD_PANEL_GAP_M + ih / 2.0;

    let above = compute_head_locked_layout(
        &HeadLockedConfig {
            info_position: HudInfoPosition::Above,
            ..base
        },
        bh,
        ih,
    );
    let info = above.info.expect("above");
    let dy = info.position().y - above.buttons.position().y;
    assert!((dy - shift).abs() < 1e-4, "ボタン群のすぐ上 (dy={dy})");

    let below = compute_head_locked_layout(
        &HeadLockedConfig {
            info_position: HudInfoPosition::Below,
            ..base
        },
        bh,
        ih,
    );
    let dy = below.info.expect("below").position().y - below.buttons.position().y;
    assert!((dy + shift).abs() < 1e-4, "ボタン群のすぐ下 (dy={dy})");

    let opposite = compute_head_locked_layout(
        &HeadLockedConfig {
            info_position: HudInfoPosition::OppositeSide,
            ..base
        },
        bh,
        ih,
    );
    let bp = opposite.buttons.position();
    let ip = opposite.info.expect("opposite").position();
    assert!((bp.x + ip.x).abs() < 1e-4 && bp.x > 0.0, "左右対称の位置");
    assert!((bp.y - ip.y).abs() < 1e-4 && (bp.z - ip.z).abs() < 1e-4);

    let hidden = compute_head_locked_layout(
        &HeadLockedConfig {
            info_position: HudInfoPosition::Hidden,
            ..base
        },
        bh,
        ih,
    );
    assert!(hidden.info.is_none());
}

#[test]
fn head_locked_layout_stays_finite_for_broken_settings() {
    let cfg = HeadLockedConfig {
        horizontal_angle_deg: f32::NAN,
        vertical_angle_deg: f32::INFINITY,
        distance_m: -5.0,
        ..HeadLockedConfig::default()
    };
    let layout = compute_head_locked_layout(&cfg, f32::NAN, f32::INFINITY);
    assert!(layout.buttons.is_finite());
    assert!(layout.info.is_some_and(|m| m.is_finite()));
    assert!(layout.buttons.position().length() >= 0.3 - 1e-4);
}

#[test]
fn ray_hits_panel_front_and_rejects_back_or_parallel_rays() {
    // パネル: 原点で +Z（手前）を向く 0.20m x 0.25m
    let panel = Mat34::identity();
    let down = Vec3::new(0.0, 0.0, -1.0);
    // 手前 0.30m から真っ直ぐパネル中心を指す
    let hit = world_ray_to_panel_hit(&panel, Vec3::new(0.0, 0.0, 0.30), down, 0.20, 0.25)
        .expect("front hit");
    assert!((hit.u - 0.5).abs() < 1e-5);
    assert!((hit.v - 0.5).abs() < 1e-5);
    assert!((hit.distance_m - 0.30).abs() < 1e-5);
    assert!(hit.is_inside_panel());

    // 斜め上から右下へ向けて指すと、指した先の位置に当たる
    let slanted = world_ray_to_panel_hit(
        &panel,
        Vec3::new(0.0, 0.10, 0.20),
        Vec3::new(0.05, -0.10, -0.20),
        0.20,
        0.25,
    )
    .expect("slanted hit");
    assert!((slanted.u - 0.75).abs() < 1e-4);
    assert!((slanted.v - 0.5).abs() < 1e-4);

    // パネル裏側からの光線・パネルから離れる光線・平行な光線は当たらない
    let up = Vec3::new(0.0, 0.0, 1.0);
    let behind = Vec3::new(0.0, 0.0, -0.10);
    assert!(world_ray_to_panel_hit(&panel, behind, up, 0.20, 0.25).is_none());
    let front = Vec3::new(0.0, 0.0, 0.10);
    assert!(world_ray_to_panel_hit(&panel, front, up, 0.20, 0.25).is_none());
    let side = Vec3::new(1.0, 0.0, 0.0);
    assert!(world_ray_to_panel_hit(&panel, front, side, 0.20, 0.25).is_none());

    // 非有限値は当たりにしない
    let nan = Vec3::new(f32::NAN, 0.0, 0.3);
    assert!(world_ray_to_panel_hit(&panel, nan, down, 0.20, 0.25).is_none());
}

#[test]
fn head_locked_info_only_pose_matches_side_or_opposite_without_button_offset() {
    let base = HeadLockedConfig {
        side: ScreenSide::Right,
        horizontal_angle_deg: 24.0,
        vertical_angle_deg: -8.0,
        distance_m: 1.1,
        ..HeadLockedConfig::default()
    };
    let expected_same = head_locked_panel_matrix(
        base.side,
        base.horizontal_angle_deg,
        base.vertical_angle_deg,
        base.distance_m,
    );
    let expected_opposite = head_locked_panel_matrix(
        base.side.opposite(),
        base.horizontal_angle_deg,
        base.vertical_angle_deg,
        base.distance_m,
    );

    assert_eq!(
        compute_head_locked_info_only_pose(&HeadLockedConfig {
            info_position: HudInfoPosition::Above,
            ..base
        }),
        Some(expected_same)
    );
    assert_eq!(
        compute_head_locked_info_only_pose(&HeadLockedConfig {
            info_position: HudInfoPosition::Below,
            ..base
        }),
        Some(expected_same)
    );
    assert_eq!(
        compute_head_locked_info_only_pose(&HeadLockedConfig {
            info_position: HudInfoPosition::OppositeSide,
            ..base
        }),
        Some(expected_opposite)
    );
    assert!(
        compute_head_locked_info_only_pose(&HeadLockedConfig {
            info_position: HudInfoPosition::Hidden,
            ..base
        })
        .is_none()
    );
}
