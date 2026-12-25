//! 視界固定（HeadLocked）モードの配置・操作・プレビュー・受動表示テスト。

use std::time::Instant;

use super::super::*;
use super::{
    MockBackend, head_locked_config, head_locked_panel, make_test_worker, pointer_tracking,
};
use crate::backend::HMD_DEVICE_INDEX;
use crate::math::{Mat34, compute_head_locked_layout};
use crate::renderer::{HUD_WIDTH, hud_buttons_height, hud_info_height};
use crate::types::{ButtonStyle, HudInfoPosition, OverlayButton};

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
    assert_eq!(worker.last_peer_snapshot.peers, []);

    // 内容が変わらなければ情報欄の画像は送り直さない
    worker.step_frame(Instant::now());
    assert_eq!(worker.backend.info_appearance_calls, 1);

    // 情報欄を表示しない設定にすると隠す
    let mut hidden = config.clone();
    hidden.head_locked.info_position = HudInfoPosition::Hidden;
    worker.apply_test_config(hidden);
    worker.step_frame(Instant::now());
    assert!(worker.backend.info_pose.is_none());

    // 情報欄を表示したまま手首へ戻すと、情報欄を隠して手首のコントローラ基準へ戻る
    worker.apply_test_config(config.clone());
    worker.step_frame(Instant::now());
    assert!(worker.backend.info_pose.is_some());
    let wrist = OverlayConfig {
        placement: PanelPlacement::Wrist,
        ..config
    };
    worker.apply_test_config(wrist);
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
    worker.apply_test_config(right_only);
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
    assert_eq!(worker.backend.haptic_devices, [] as [u32; 0]);

    // 握ったままボタン上へ光線を掃き入れても誤発火しないこと
    worker.backend.tracking.left_pose = Some(aim(0.5, 0.5));
    worker.step_frame(ms(32));
    assert_eq!(worker.last_hovered_id.as_deref(), Some("action"));
    assert_eq!(worker.backend.haptic_devices, [] as [u32; 0]);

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

    worker.apply_switch_active_peer("other-app".to_string());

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
        image: None,
    };
    let decode = |png_bytes: Vec<u8>| {
        let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
        let reader = decoder.read_info().expect("png");
        let info = reader.info();
        (info.width, info.height)
    };
    let bh = hud_buttons_height(&spec);
    let ih = hud_info_height(&spec);

    let above =
        VrOverlayManager::render_static_preview(&spec, &head_locked_config(HudInfoPosition::Above))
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
fn head_locked_passive_mode_hides_buttons_skips_pointer_and_shows_info_only() {
    let config = head_locked_config(HudInfoPosition::Above);
    let hmd = Mat34::from_translation(0.0, 1.5, 0.0);
    let mut tracking = pointer_tracking(
        Mat34::from_translation(-0.2, 1.0, -0.3),
        Mat34::from_translation(0.2, 1.0, -0.3),
    );
    tracking.hmd = Some(hmd);
    let (mut worker, test_dir) = make_test_worker(
        "head_locked_passive",
        config.clone(),
        MockBackend::new(tracking),
    );
    let img = crate::types::PanelImage {
        width: 200,
        height: 150,
        rgba: vec![120_u8; 200 * 150 * 4],
        caption: Some("右折".to_string()),
    };
    worker.spec.buttons.clear();
    worker.spec.image = Some(img);

    let hud = config.head_locked.sanitized();
    let expected_info = crate::math::compute_head_locked_info_only_pose(&hud).expect("info pose");
    let info_world = hmd.mul_mat(&expected_info);
    // コントローラ光線を情報欄ど真ん中へ向けてトリガーを引いても完全パッシブであること
    worker.backend.tracking.right_pose =
        Some(info_world.mul_mat(&Mat34::from_translation(0.0, 0.0, 0.4)));
    worker.backend.tracking.right_trigger = 1.0;

    worker.step_frame(Instant::now());

    assert_eq!(worker.backend.last_visible, Some(false));
    assert_eq!(worker.backend.info_pose, Some(expected_info));
    assert_eq!(worker.backend.info_appearance_calls, 1);
    assert_eq!(worker.backend.haptic_devices, [] as [u32; 0]);
    assert!(worker.last_hovered_id.is_none());
    assert!(worker.last_cursor_uv.is_none());
    assert!(!worker.last_cursor_pressing);
    assert!(worker.last_status.visible);

    // OppositeSide の場合は反対側へ配置
    let mut opposite = config.clone();
    opposite.head_locked.info_position = HudInfoPosition::OppositeSide;
    let opp_pose = crate::math::compute_head_locked_info_only_pose(&opposite.head_locked);
    worker.apply_test_config(opposite);
    worker.step_frame(Instant::now());
    assert_eq!(worker.backend.info_pose, opp_pose);

    // ボタン 0 件の静的プレビューは情報欄単体の寸法になる
    let preview_png =
        VrOverlayManager::render_static_preview(&worker.spec, &config).expect("passive preview");
    let decoder = png::Decoder::new(std::io::Cursor::new(preview_png));
    let reader = decoder.read_info().expect("png info");
    assert_eq!(reader.info().width, HUD_WIDTH);
    assert_eq!(reader.info().height, hud_info_height(&worker.spec));

    worker.coordinator.cleanup();
    let _ = std::fs::remove_dir_all(&test_dir);
}
