//! オーバーレイマネージャ（起動・診断ログ・HUD・座標判定・安全停止）の単体テスト。

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc;

use super::diagnostics_log::{MAX_DIAGNOSTICS_LOG_BYTES, append_diagnostics_log};
use super::present::{peers_differ_visibly, pointer_hit, pointer_ray_pose};
use super::*;
use crate::backend::{
    HMD_DEVICE_INDEX, NullBackend, TrackingSnapshot, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION,
    VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS,
};
use crate::error::OverlayError;
use crate::math::{Mat34, Vec3, compute_head_locked_layout};
use crate::renderer::{HUD_WIDTH, RenderContext, hud_buttons_height, hud_info_height};
use crate::types::{
    ButtonStyle, CustomOffset, HudInfoPosition, MountPreset, OverlayButton, PeerInfo,
    PoseDiagnostics, StatusBadge,
};

#[test]
fn manager_triggers_button_event_and_renders_preview() {
    let dir_name = format!("toolkit_vr_mgr_test_{}", std::process::id());
    let test_dir = std::env::temp_dir().join(dir_name);
    let _ = std::fs::remove_dir_all(&test_dir);

    let identity = AppIdentity {
        app_id: "test-app".to_string(),
        display_name: "Test App".to_string(),
        short_label: "Test".to_string(),
        accent_hex: "#006494".to_string(),
    };
    let spec = PanelSpec {
        title: "Test Panel".to_string(),
        subtitle: "Session 01".to_string(),
        accent_hex: "#006494".to_string(),
        badges: vec![StatusBadge {
            label: "OSC".to_string(),
            value: "OK".to_string(),
            tone: crate::types::BadgeTone::Success,
        }],
        buttons: vec![OverlayButton {
            id: "record_point".to_string(),
            label: "Record".to_string(),
            sub_label: None,
            style: ButtonStyle::Primary,
            active: false,
            enabled: true,
        }],
        footer_note: None,
        image: None,
    };

    let mut config = OverlayConfig {
        peer_dir: Some(test_dir.to_string_lossy().to_string()),
        ..OverlayConfig::default()
    };
    config.watch_gesture.enabled = false;
    config.touch.pointer_offset_m = [0.0, 0.0, 0.0];

    // 左コントローラ基準のパネルを算出し、右手コントローラを 10cm 手前からボタンへ向ける
    let left_pose = Mat34::from_translation(0.0, 1.2, -0.4);
    let panel_h = config.width_m * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
    let mount_rel = compute_mount_matrix(
        MountPreset::LeftInnerWrist,
        &config.custom_offset,
        0,
        panel_h,
    );
    let panel_world = left_pose.mul_mat(&mount_rel);

    // 単一ボタンの中央（u=0.5, v≈0.34）付近を指してトリガーを引く
    let renderer = PanelRenderer::new();
    let preview = renderer.render(&RenderContext {
        spec: &spec,
        peers: &[],
        active_peer_id: None,
        mount_preset: config.mount_preset,
        coexistence_mode: config.coexistence_mode,
        external_conflicts: &[],
        hovered_id: None,
        cursor_uv: None,
        cursor_pressing: false,
    });
    let btn_target = preview
        .targets
        .iter()
        .find(|t| t.id == "record_point")
        .expect("record_point target");
    let mid_u = f32::midpoint(btn_target.u_min, btn_target.u_max);
    let mid_v = f32::midpoint(btn_target.v_min, btn_target.v_max);
    let local_x = (mid_u - 0.5) * config.width_m;
    let local_y = (0.5 - mid_v) * panel_h;
    let pointer_pose = panel_world.mul_mat(&Mat34::from_translation(local_x, local_y, 0.10));

    let tracking = TrackingSnapshot {
        hmd: Some(Mat34::from_translation(0.0, 1.5, 0.0)),
        left_controller_index: Some(1),
        right_controller_index: Some(2),
        left_pose: Some(left_pose),
        right_pose: Some(pointer_pose),
        right_trigger: 1.0,
        ..TrackingSnapshot::default()
    };
    let backend = NullBackend::with_tracking(tracking);

    let (ev_tx, ev_rx) = mpsc::channel();
    let handle = VrOverlayManager::start_with_backend(identity, spec, config, backend, move |ev| {
        let _ = ev_tx.send(ev);
    })
    .expect("manager start");

    // ButtonPressed イベントが届くことを確認
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut pressed = false;
    while Instant::now() < deadline {
        if let Ok(OverlayEvent::ButtonPressed { button_id }) =
            ev_rx.recv_timeout(Duration::from_millis(50))
            && button_id == "record_point"
        {
            pressed = true;
            break;
        }
    }
    assert!(pressed, "expected record_point trigger press");

    let png = handle.render_preview_png().expect("preview png");
    assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);

    handle.stop();
    let _ = std::fs::remove_dir_all(&test_dir);
}

/// 決定論的フレーム検証用の可変モックバックエンド。
struct MockBackend {
    connected: bool,
    tracking: TrackingSnapshot,
    external_conflicts: Vec<String>,
    fail_props_remaining: u32,
    props_calls: u32,
    upload_calls: u32,
    applied_sort_orders: Vec<u32>,
    applied_flags: Vec<(i32, bool)>,
    last_transform: Option<Mat34>,
    transform_calls: u32,
    haptic_calls: u32,
    cursor_appearance_calls: u32,
    cursor_visible: bool,
    last_transform_device: Option<u32>,
    haptic_devices: Vec<u32>,
    info_supported: bool,
    info_appearance_calls: u32,
    fail_info_appearance_remaining: u32,
    info_pose: Option<Mat34>,
    connect_calls: u32,
    disconnect_calls: u32,
    drain_events_calls: u32,
    last_alpha: Option<f32>,
    last_visible: Option<bool>,
}

impl MockBackend {
    fn new(tracking: TrackingSnapshot) -> Self {
        Self {
            connected: true,
            tracking,
            external_conflicts: Vec::new(),
            fail_props_remaining: 0,
            props_calls: 0,
            upload_calls: 0,
            applied_sort_orders: Vec::new(),
            applied_flags: Vec::new(),
            last_transform: None,
            transform_calls: 0,
            haptic_calls: 0,
            cursor_appearance_calls: 0,
            cursor_visible: false,
            last_transform_device: None,
            haptic_devices: Vec::new(),
            info_supported: true,
            info_appearance_calls: 0,
            fail_info_appearance_remaining: 0,
            info_pose: None,
            connect_calls: 0,
            disconnect_calls: 0,
            drain_events_calls: 0,
            last_alpha: None,
            last_visible: None,
        }
    }
}

impl OverlayBackend for MockBackend {
    fn backend_name(&self) -> String {
        "MockBackend".to_string()
    }

    fn is_connected(&self) -> bool {
        self.connected
    }

    fn try_connect(&mut self, _dll_override: Option<&str>) -> Result<(), OverlayError> {
        self.connect_calls += 1;
        self.connected = true;
        Ok(())
    }

    fn disconnect(&mut self) {
        self.disconnect_calls += 1;
        self.connected = false;
    }

    fn ensure_overlay(&mut self, _key: &str, _name: &str) -> Result<(), OverlayError> {
        Ok(())
    }

    fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError> {
        Ok(self.tracking.clone())
    }

    fn set_overlay_transform_relative(
        &mut self,
        device_index: u32,
        transform: &Mat34,
    ) -> Result<(), OverlayError> {
        self.last_transform = Some(*transform);
        self.last_transform_device = Some(device_index);
        self.transform_calls += 1;
        Ok(())
    }

    fn set_overlay_width_meters(&mut self, _width_m: f32) -> Result<(), OverlayError> {
        self.props_calls += 1;
        if self.fail_props_remaining > 0 {
            self.fail_props_remaining -= 1;
            return Err(OverlayError::OpenVrOverlay {
                op: "SetOverlayWidthInMeters",
                code: 10,
            });
        }
        Ok(())
    }

    fn set_overlay_alpha(&mut self, alpha: f32) -> Result<(), OverlayError> {
        self.last_alpha = Some(alpha);
        Ok(())
    }

    fn set_overlay_sort_order(&mut self, sort_order: u32) -> Result<(), OverlayError> {
        self.applied_sort_orders.push(sort_order);
        Ok(())
    }

    fn set_overlay_flag(&mut self, flag: i32, enabled: bool) -> Result<(), OverlayError> {
        self.applied_flags.push((flag, enabled));
        Ok(())
    }

    fn set_overlay_visible(&mut self, visible: bool) -> Result<(), OverlayError> {
        self.last_visible = Some(visible);
        Ok(())
    }

    fn upload_rgba_texture(
        &mut self,
        _width: u32,
        _height: u32,
        _rgba: &[u8],
    ) -> Result<(), OverlayError> {
        self.upload_calls += 1;
        Ok(())
    }

    fn trigger_haptic_pulse(&mut self, device_index: u32, _duration_us: u16) {
        self.haptic_calls += 1;
        self.haptic_devices.push(device_index);
    }

    fn ensure_slot_overlay(
        &mut self,
        slot: OverlaySlot,
        _key: &str,
        _name: &str,
    ) -> Result<bool, OverlayError> {
        Ok(match slot {
            OverlaySlot::Cursor => false,
            OverlaySlot::Info => self.info_supported,
        })
    }

    fn set_slot_appearance(
        &mut self,
        slot: OverlaySlot,
        _width: u32,
        _height: u32,
        _rgba: &[u8],
        _width_m: f32,
        _sort_order: u32,
    ) -> Result<(), OverlayError> {
        match slot {
            OverlaySlot::Cursor => self.cursor_appearance_calls += 1,
            OverlaySlot::Info => {
                self.info_appearance_calls += 1;
                if self.fail_info_appearance_remaining > 0 {
                    self.fail_info_appearance_remaining -= 1;
                    return Err(OverlayError::OpenVrOverlay {
                        op: "SetOverlayRaw",
                        code: 20,
                    });
                }
            }
        }
        Ok(())
    }

    fn set_slot_pose(
        &mut self,
        slot: OverlaySlot,
        _device_index: u32,
        transform: Option<&Mat34>,
    ) -> Result<(), OverlayError> {
        match slot {
            OverlaySlot::Cursor => self.cursor_visible = transform.is_some(),
            OverlaySlot::Info => self.info_pose = transform.copied(),
        }
        Ok(())
    }

    fn detect_external_overlays(&mut self, _extra_keys: &[String]) -> Vec<String> {
        self.external_conflicts.clone()
    }

    fn drain_events(&mut self) -> usize {
        self.drain_events_calls = self.drain_events_calls.saturating_add(1);
        0
    }
}

fn make_test_worker(
    tag: &str,
    config: OverlayConfig,
    backend: MockBackend,
) -> (
    OverlayWorker<MockBackend, impl Fn(OverlayEvent)>,
    std::path::PathBuf,
) {
    let dir_name = format!("toolkit_vr_worker_{tag}_{}", std::process::id());
    let test_dir = std::env::temp_dir().join(dir_name);
    let _ = std::fs::remove_dir_all(&test_dir);

    let identity = AppIdentity {
        app_id: format!("test-{tag}"),
        display_name: "Test".to_string(),
        short_label: "Test".to_string(),
        accent_hex: "#006494".to_string(),
    };
    let spec = PanelSpec {
        title: "Test".to_string(),
        subtitle: "Sub".to_string(),
        accent_hex: "#006494".to_string(),
        badges: Vec::new(),
        buttons: vec![OverlayButton {
            id: "action".to_string(),
            label: "Action".to_string(),
            sub_label: None,
            style: ButtonStyle::Primary,
            active: false,
            enabled: true,
        }],
        footer_note: None,
        image: None,
    };
    let mut cfg = config;
    cfg.peer_dir = Some(test_dir.to_string_lossy().to_string());
    let coordinator =
        PeerCoordinator::new(identity.clone(), cfg.peer_dir.as_deref()).expect("coord");
    let initial_status = OverlayRuntimeStatus {
        running: true,
        steamvr_connected: true,
        backend_name: backend.backend_name(),
        visible: false,
        is_active_peer: true,
        active_peer_id: Some(identity.app_id.clone()),
        peers: Vec::new(),
        external_conflicts: Vec::new(),
        hovered_button_id: None,
        mount_preset: cfg.mount_preset,
        effective_mount_preset: cfg.mount_preset,
        auto_evaded: false,
        coexistence_mode: cfg.coexistence_mode,
        last_error: None,
        diagnostics_summary: None,
    };
    let shared_status = Arc::new(RwLock::new(initial_status.clone()));
    let shared_diagnostics = Arc::new(RwLock::new(None));
    let initial_mount_preset = cfg.mount_preset;
    let renderer = PanelRenderer::new();
    let mut worker = OverlayWorker {
        identity,
        spec,
        config: cfg,
        backend,
        renderer,
        coordinator,
        visibility: WatchVisibilityTracker::new(),
        touch: TouchTracker::new(),
        trigger: TriggerState::new(),
        on_event: |_| {},
        shared_status,
        shared_diagnostics,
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
    let base = worker.render_base_panel();
    worker.last_targets = base.targets.clone();
    worker.cached_base_panel = Some(base);
    (worker, test_dir)
}

#[test]
fn props_failure_records_last_error_and_retries_until_success() {
    let mut backend = MockBackend::new(TrackingSnapshot::default());
    backend.fail_props_remaining = 1;
    let (mut worker, test_dir) = make_test_worker("props_retry", OverlayConfig::default(), backend);
    let t0 = Instant::now();

    // 1 フレーム目: SetOverlayWidthInMeters が失敗 -> last_error 記録、dirty 維持
    worker.step_frame(t0);
    assert!(worker.overlay_props_dirty);
    assert!(
        worker
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("SetOverlayWidthInMeters"))
    );

    // 2 フレーム目: 自動リトライが成功 -> dirty クリア、last_error クリア
    worker.step_frame(t0 + Duration::from_millis(16));
    assert!(!worker.overlay_props_dirty);
    assert!(worker.last_error.is_none());
    assert_eq!(worker.backend.props_calls, 2);

    worker.coordinator.cleanup();
    let _ = std::fs::remove_dir_all(&test_dir);
}

#[test]
fn controller_lost_resets_watch_visibility_tracker() {
    // 腕時計を覗き込む姿勢（可視になる）
    let left_ctrl = Mat34::from_translation_euler_deg(Vec3::new(0.0, 1.38, -0.35), 0.0, -90.0, 0.0);
    let tracking = TrackingSnapshot {
        hmd: Some(Mat34::from_translation(0.0, 1.60, 0.0)),
        left_controller_index: Some(1),
        right_controller_index: None,
        left_pose: Some(left_ctrl),
        right_pose: None,
        ..TrackingSnapshot::default()
    };
    let (mut worker, test_dir) = make_test_worker(
        "lost_reset",
        OverlayConfig::default(),
        MockBackend::new(tracking),
    );
    let t0 = Instant::now();

    worker.step_frame(t0);
    assert!(worker.visibility.is_visible());

    // 装着コントローラロスト -> visibility がリセットされる
    worker.backend.tracking.left_pose = None;
    worker.step_frame(t0 + Duration::from_millis(16));
    assert!(!worker.visibility.is_visible());

    worker.coordinator.cleanup();
    let _ = std::fs::remove_dir_all(&test_dir);
}

#[test]
fn cursor_only_updates_throttle_to_20hz_and_press_uploads_immediately() {
    let mut config = OverlayConfig::default();
    config.watch_gesture.enabled = false;
    config.touch.pointer_offset_m = [0.0, 0.0, 0.0];

    let left_pose = Mat34::from_translation(0.0, 1.2, -0.4);
    let panel_w = config.width_m;
    let panel_h = panel_w * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
    let mount_rel = compute_mount_matrix(
        MountPreset::LeftInnerWrist,
        &config.custom_offset,
        0,
        panel_h,
    );
    let panel_world = left_pose.mul_mat(&mount_rel);

    let touch_at = |u: f32, v: f32, dist: f32| {
        let lx = (u - 0.5) * panel_w;
        let ly = (0.5 - v) * panel_h;
        panel_world.mul_mat(&Mat34::from_translation(lx, ly, dist))
    };

    // 初期ホバー位置（ボタン外・パネル内の上部余白 u=0.20, v=0.05 を 10cm 手前から指す）
    let tracking = TrackingSnapshot {
        hmd: Some(Mat34::from_translation(0.0, 1.5, 0.0)),
        left_controller_index: Some(1),
        right_controller_index: Some(2),
        left_pose: Some(left_pose),
        right_pose: Some(touch_at(0.20, 0.05, 0.10)),
        ..TrackingSnapshot::default()
    };
    let (mut worker, test_dir) = make_test_worker("throttle", config, MockBackend::new(tracking));
    let t0 = Instant::now();

    // 1 フレーム目: 初回転送
    worker.step_frame(t0);
    assert_eq!(worker.backend.upload_calls, 1);

    // 16ms 後にカーソルだけ大きく移動 -> 50ms 未満なのでスロットルされ転送されない
    worker.backend.tracking.right_pose = Some(touch_at(0.35, 0.05, 0.10));
    worker.step_frame(t0 + Duration::from_millis(16));
    assert_eq!(worker.backend.upload_calls, 1);

    // 55ms 後（50ms 間隔経過）-> 2 回目の転送が行われる
    worker.backend.tracking.right_pose = Some(touch_at(0.45, 0.05, 0.10));
    worker.step_frame(t0 + Duration::from_millis(55));
    assert_eq!(worker.backend.upload_calls, 2);

    // さらに 16ms 後（スロットル期間内）にトリガーを引く -> 即時転送される
    worker.backend.tracking.right_trigger = 1.0;
    worker.step_frame(t0 + Duration::from_millis(71));
    assert_eq!(worker.backend.upload_calls, 3);

    worker.coordinator.cleanup();
    let _ = std::fs::remove_dir_all(&test_dir);
}

/// 腕時計判定を切り、右手で左手首パネルを 10cm 手前から指すテスト用の構成を作る。
fn pointer_test_setup() -> (OverlayConfig, Mat34, f32, f32) {
    let mut config = OverlayConfig::default();
    config.watch_gesture.enabled = false;
    config.touch.pointer_offset_m = [0.0, 0.0, 0.0];
    let left_pose = Mat34::from_translation(0.0, 1.2, -0.4);
    let panel_w = config.width_m;
    let panel_h = panel_w * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
    let mount_rel = compute_mount_matrix(
        MountPreset::LeftInnerWrist,
        &config.custom_offset,
        0,
        panel_h,
    );
    (config, left_pose.mul_mat(&mount_rel), panel_w, panel_h)
}

fn pointer_tracking(left_pose: Mat34, right_pose: Mat34) -> TrackingSnapshot {
    TrackingSnapshot {
        hmd: Some(Mat34::from_translation(0.0, 1.5, 0.0)),
        left_controller_index: Some(1),
        right_controller_index: Some(2),
        left_pose: Some(left_pose),
        right_pose: Some(right_pose),
        ..TrackingSnapshot::default()
    }
}

fn head_locked_config(info_position: HudInfoPosition) -> OverlayConfig {
    let mut config = OverlayConfig {
        placement: PanelPlacement::HeadLocked,
        ..OverlayConfig::default()
    };
    config.head_locked.info_position = info_position;
    config.touch.pointer_offset_m = [0.0, 0.0, 0.0];
    config
}

/// 視界固定時のボタン群（ボタン 1 個）のワールド姿勢と縦横寸法を返す。
fn head_locked_panel(config: &OverlayConfig, hmd: &Mat34, spec: &PanelSpec) -> (Mat34, f32, f32) {
    let hud = config.head_locked.sanitized();
    let w = hud.buttons_width_m;
    let h = w * (hud_buttons_height(spec) as f32 / HUD_WIDTH as f32);
    let ih = hud.info_width_m * (hud_info_height(spec) as f32 / HUD_WIDTH as f32);
    let layout = compute_head_locked_layout(&hud, h, ih);
    (hmd.mul_mat(&layout.buttons), w, h)
}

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
fn diagnostics_mode_populates_accessor_summary_and_writes_log_files() {
    let left_ctrl = Mat34::from_translation_euler_deg(Vec3::new(0.0, 1.38, -0.35), 0.0, -90.0, 0.0);
    let panel_h = OverlayConfig::default().width_m * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
    let mount_rel = compute_mount_matrix(
        MountPreset::LeftInnerWrist,
        &CustomOffset::default(),
        0,
        panel_h,
    );
    let panel_world = left_ctrl.mul_mat(&mount_rel);
    let pointer_pose = panel_world.mul_mat(&Mat34::from_translation(0.0, 0.0, 0.10));

    let tracking = TrackingSnapshot {
        hmd: Some(Mat34::from_translation(0.0, 1.60, 0.0)),
        left_controller_index: Some(1),
        right_controller_index: Some(2),
        left_pose: Some(left_ctrl),
        right_pose: Some(pointer_pose),
        ..TrackingSnapshot::default()
    };

    let log_dir = std::env::temp_dir().join(format!("toolkit_vr_diag_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&log_dir);
    let text_log = log_dir.join("vr-diag.log");
    let jsonl_log = log_dir.join("vr-diag.jsonl");

    let mut backend = MockBackend::new(tracking);
    backend.external_conflicts = vec!["OVR Toolkit".to_string()];

    let mut config = OverlayConfig {
        diagnostics_enabled: true,
        diagnostics_log_path: Some(text_log.to_string_lossy().to_string()),
        ..OverlayConfig::default()
    };
    config.touch.pointer_offset_m = [0.0, 0.0, 0.0];

    let (mut worker, test_dir) = make_test_worker("diag", config, backend);
    let t0 = Instant::now();
    worker.step_frame(t0);

    let diag = worker.latest_diagnostics().expect("diagnostics present");
    assert!(diag.auto_evaded);
    assert_eq!(diag.effective_mount_preset, MountPreset::LeftForearm);
    assert!(diag.hmd_pose.is_some());
    assert!(diag.left_controller_pose.is_some());
    assert!(diag.right_controller_pose.is_some());
    assert!(diag.touch_local_u.is_some());
    assert!(diag.touch_local_v.is_some());
    assert!(diag.pointer_distance_m.is_some());
    assert!(!diag.trigger_pressed);
    assert!(diag.watch_distance_m.is_some());
    assert!(diag.watch_normal_angle_deg.is_some());
    assert!(diag.watch_gaze_angle_deg.is_some());
    assert_eq!(diag.external_conflicts, vec!["OVR Toolkit"]);
    assert!(worker.last_status.diagnostics_summary.is_some());

    let log_contents = std::fs::read_to_string(&text_log).expect("read text log");
    assert!(log_contents.contains("mount=LeftForearm"));
    assert!(log_contents.contains("conflicts=[OVR Toolkit]"));

    // JSONL 出力モード切替とパストラバーサル拒否確認
    let mut jsonl_cfg = worker.config.clone();
    jsonl_cfg.diagnostics_log_path = Some(jsonl_log.to_string_lossy().to_string());
    worker.apply_test_config(jsonl_cfg);
    worker.step_frame(t0 + Duration::from_millis(250));
    let jsonl_contents = std::fs::read_to_string(&jsonl_log).expect("read jsonl log");
    let parsed_line: OverlayDiagnostics =
        serde_json::from_str(jsonl_contents.lines().next().expect("line")).expect("parse");
    assert_eq!(parsed_line.effective_mount_preset, MountPreset::LeftForearm);

    let mut bad_cfg = worker.config.clone();
    bad_cfg.diagnostics_log_path = Some("../escape.log".to_string());
    worker.apply_test_config(bad_cfg);
    worker.step_frame(t0 + Duration::from_millis(500));
    assert!(
        worker
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("'..'"))
    );

    worker.coordinator.cleanup();
    let _ = std::fs::remove_dir_all(&test_dir);
    let _ = std::fs::remove_dir_all(&log_dir);
}

#[test]
fn handle_diagnostics_accessor_returns_snapshot_when_enabled() {
    let dir_name = format!("toolkit_vr_handle_diag_{}", std::process::id());
    let test_dir = std::env::temp_dir().join(dir_name);
    let _ = std::fs::remove_dir_all(&test_dir);

    let identity = AppIdentity {
        app_id: "diag-handle-app".to_string(),
        display_name: "Diag Handle".to_string(),
        short_label: "Diag".to_string(),
        accent_hex: "#006494".to_string(),
    };
    let spec = PanelSpec {
        title: "Diag".to_string(),
        subtitle: "Test".to_string(),
        accent_hex: "#006494".to_string(),
        badges: Vec::new(),
        buttons: Vec::new(),
        footer_note: None,
        image: None,
    };
    let config = OverlayConfig {
        peer_dir: Some(test_dir.to_string_lossy().to_string()),
        diagnostics_enabled: true,
        ..OverlayConfig::default()
    };
    let mut backend = NullBackend::with_tracking(TrackingSnapshot {
        hmd: Some(Mat34::from_translation(0.0, 1.6, 0.0)),
        ..TrackingSnapshot::default()
    });
    backend.set_external_conflicts(vec!["VRCX".to_string()]);

    let handle = VrOverlayManager::start_with_backend(identity, spec, config, backend, |_| {})
        .expect("start");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut diag_opt = None;
    while Instant::now() < deadline {
        if let Some(d) = handle.diagnostics()
            && handle.status().diagnostics_summary.is_some()
        {
            diag_opt = Some(d);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let diag = diag_opt.expect("expected handle.diagnostics() snapshot");
    assert!(diag.steamvr_connected);
    assert!(diag.auto_evaded);
    assert_eq!(diag.effective_mount_preset, MountPreset::LeftForearm);
    let st = handle.status();
    assert!(st.auto_evaded);
    assert_eq!(st.effective_mount_preset, MountPreset::LeftForearm);
    assert!(st.diagnostics_summary.is_some());

    handle.stop();
    assert!(handle.diagnostics().is_none());
    let _ = std::fs::remove_dir_all(&test_dir);
}

fn sample_diagnostics() -> OverlayDiagnostics {
    let mut diag = OverlayDiagnostics {
        timestamp_unix_ms: 1_733_560_000_999,
        steamvr_connected: true,
        backend_name: "MockBackend".to_string(),
        visible: true,
        configured_mount_preset: MountPreset::LeftInnerWrist,
        effective_mount_preset: MountPreset::LeftForearm,
        auto_evaded: true,
        effective_sort_order: 250,
        hmd_pose: Some(PoseDiagnostics::from_matrix(Mat34::identity().m)),
        left_controller_index: Some(1),
        right_controller_index: Some(2),
        left_controller_pose: None,
        right_controller_pose: None,
        panel_world_pose: None,
        touch_local_u: Some(0.5),
        touch_local_v: Some(0.5),
        pointer_distance_m: Some(0.10),
        trigger_pressed: false,
        interaction_locked: false,
        cursor_pressing: false,
        hovered_button_id: None,
        watch_distance_m: Some(0.4),
        watch_normal_angle_deg: Some(10.0),
        watch_gaze_angle_deg: Some(8.0),
        external_conflicts: Vec::new(),
        peers: Vec::new(),
        is_active_peer: true,
        active_peer_id: Some("test-app".to_string()),
        stack_index: 0,
        summary: String::new(),
    };
    diag.summary = diag.format_summary();
    diag
}

#[test]
fn diagnostics_log_rejects_unc_paths_disallowed_extensions_and_symlinks() {
    let diag = sample_diagnostics();
    let test_dir = std::env::temp_dir().join(format!("toolkit_vr_diag_sec_{}", std::process::id()));
    let _ = fs::remove_dir_all(&test_dir);
    fs::create_dir_all(&test_dir).expect("create test dir");

    // UNC パス拒否
    for unc in [
        r"\\server\share\diag.jsonl",
        "//server/share/diag.jsonl",
        r"\\?\UNC\server\share\diag.log",
    ] {
        let err = append_diagnostics_log(unc, &diag).expect_err("UNC must be rejected");
        assert!(err.to_string().contains("UNC"), "unexpected err: {err}");
    }

    // .log / .jsonl 以外の拡張子拒否
    for bad_name in ["diag.txt", "diag.exe", "diag.json", "diag_no_ext"] {
        let p = test_dir.join(bad_name);
        let err = append_diagnostics_log(&p.to_string_lossy(), &diag)
            .expect_err("disallowed extension must be rejected");
        assert!(err.to_string().contains("拡張子"), "unexpected err: {err}");
        assert!(!p.exists(), "disallowed path must not be created");
    }

    // 大文字拡張子 (.LOG / .JSONL) は許可
    let upper_log = test_dir.join("UPPER.LOG");
    let upper_jsonl = test_dir.join("UPPER.JSONL");
    append_diagnostics_log(&upper_log.to_string_lossy(), &diag).expect("upper .LOG ok");
    append_diagnostics_log(&upper_jsonl.to_string_lossy(), &diag).expect("upper .JSONL ok");
    assert!(upper_log.exists());
    assert!(upper_jsonl.exists());

    // シンボリックリンク拒否（OS 権限でシンボリックリンクを作成できる環境で検証）
    let real_file = test_dir.join("real_target.jsonl");
    fs::write(&real_file, "initial\n").expect("write real file");
    let link_path = test_dir.join("link.jsonl");
    #[cfg(unix)]
    let symlink_res = std::os::unix::fs::symlink(&real_file, &link_path);
    #[cfg(windows)]
    let symlink_res = std::os::windows::fs::symlink_file(&real_file, &link_path);
    if symlink_res.is_ok() {
        let err = append_diagnostics_log(&link_path.to_string_lossy(), &diag)
            .expect_err("symlink must be rejected");
        assert!(
            err.to_string().contains("シンボリックリンク"),
            "unexpected err: {err}"
        );
        assert_eq!(
            fs::read_to_string(&real_file).expect("read real file"),
            "initial\n"
        );
    }

    let _ = fs::remove_dir_all(&test_dir);
}

#[test]
fn diagnostics_log_protects_unrelated_large_files_from_rotation_or_truncation() {
    let diag = sample_diagnostics();
    let test_dir = std::env::temp_dir().join(format!("toolkit_vr_diag_rot_{}", std::process::id()));
    let _ = fs::remove_dir_all(&test_dir);
    fs::create_dir_all(&test_dir).expect("create test dir");

    // 1. 10MB 超の無関係 JSONL ファイル: .old リネームも truncate も追記も一切行わないこと
    let unrelated_jsonl = test_dir.join("unrelated.jsonl");
    {
        let mut f = File::create(&unrelated_jsonl).expect("create unrelated jsonl");
        writeln!(f, r#"{{"userSecret":"do-not-touch","count":42}}"#).expect("write header");
        f.set_len(MAX_DIAGNOSTICS_LOG_BYTES + 1024)
            .expect("grow file over 10MB");
    }
    let orig_len = fs::metadata(&unrelated_jsonl).expect("meta").len();
    let err = append_diagnostics_log(&unrelated_jsonl.to_string_lossy(), &diag)
        .expect_err("unrelated 10MB+ jsonl must be skipped safely");
    assert!(err.to_string().contains("スキップ"));
    let unrelated_old =
        Path::new(&format!("{}.old", unrelated_jsonl.to_string_lossy())).to_path_buf();
    assert!(!unrelated_old.exists(), ".old must not be created");
    assert_eq!(
        fs::metadata(&unrelated_jsonl).expect("meta after").len(),
        orig_len,
        "unrelated file must not be truncated or appended"
    );

    // 2. 10MB 超の無関係テキスト .log ファイル: 同様に保護されること
    let unrelated_log = test_dir.join("unrelated.log");
    {
        let mut f = File::create(&unrelated_log).expect("create unrelated log");
        writeln!(f, "2026-12-07 INFO OtherApplication started").expect("write header");
        f.set_len(MAX_DIAGNOSTICS_LOG_BYTES + 1024)
            .expect("grow file over 10MB");
    }
    let orig_log_len = fs::metadata(&unrelated_log).expect("meta").len();
    append_diagnostics_log(&unrelated_log.to_string_lossy(), &diag)
        .expect_err("unrelated 10MB+ log must be skipped safely");
    let unrelated_log_old =
        Path::new(&format!("{}.old", unrelated_log.to_string_lossy())).to_path_buf();
    assert!(!unrelated_log_old.exists());
    assert_eq!(
        fs::metadata(&unrelated_log).expect("meta after").len(),
        orig_log_len
    );

    // 3. 10MB 超の正規 toolkit-vr JSONL ログは正常に .old へローテーションされること
    let valid_jsonl = test_dir.join("valid.jsonl");
    {
        let mut f = File::create(&valid_jsonl).expect("create valid jsonl");
        writeln!(f, "{}", serde_json::to_string(&diag).expect("serialize"))
            .expect("write valid header");
        f.set_len(MAX_DIAGNOSTICS_LOG_BYTES + 1024)
            .expect("grow valid file over 10MB");
    }
    append_diagnostics_log(&valid_jsonl.to_string_lossy(), &diag)
        .expect("valid toolkit-vr jsonl must rotate and write");
    let valid_old = Path::new(&format!("{}.old", valid_jsonl.to_string_lossy())).to_path_buf();
    assert!(valid_old.exists(), "valid log should be rotated to .old");
    let new_content = fs::read_to_string(&valid_jsonl).expect("read rotated fresh log");
    let parsed: OverlayDiagnostics =
        serde_json::from_str(new_content.lines().next().expect("line")).expect("parse");
    assert_eq!(parsed.timestamp_unix_ms, diag.timestamp_unix_ms);

    let _ = fs::remove_dir_all(&test_dir);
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

/// ワーカースレッド内パニック時の RAII ガード動作検証用バックエンド。
struct PanicOnPollBackend;

impl OverlayBackend for PanicOnPollBackend {
    fn backend_name(&self) -> String {
        "PanicOnPollBackend".to_string()
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn try_connect(&mut self, _dll_override: Option<&str>) -> Result<(), OverlayError> {
        Ok(())
    }

    fn disconnect(&mut self) {}

    fn ensure_overlay(&mut self, _key: &str, _name: &str) -> Result<(), OverlayError> {
        Ok(())
    }

    fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError> {
        panic!("simulated worker thread panic for RAII guard test");
    }

    fn set_overlay_transform_relative(
        &mut self,
        _device_index: u32,
        _transform: &Mat34,
    ) -> Result<(), OverlayError> {
        Ok(())
    }

    fn set_overlay_width_meters(&mut self, _width_m: f32) -> Result<(), OverlayError> {
        Ok(())
    }

    fn set_overlay_alpha(&mut self, _alpha: f32) -> Result<(), OverlayError> {
        Ok(())
    }

    fn set_overlay_sort_order(&mut self, _sort_order: u32) -> Result<(), OverlayError> {
        Ok(())
    }

    fn set_overlay_visible(&mut self, _visible: bool) -> Result<(), OverlayError> {
        Ok(())
    }

    fn upload_rgba_texture(
        &mut self,
        _width: u32,
        _height: u32,
        _rgba: &[u8],
    ) -> Result<(), OverlayError> {
        Ok(())
    }

    fn trigger_haptic_pulse(&mut self, _device_index: u32, _duration_us: u16) {}

    fn detect_external_overlays(&mut self, _extra_keys: &[String]) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn worker_panic_resets_running_flag_via_raii_guard() {
    let test_dir =
        std::env::temp_dir().join(format!("toolkit_vr_panic_guard_{}", std::process::id()));
    let _ = fs::remove_dir_all(&test_dir);

    let identity = AppIdentity {
        app_id: "panic-guard-app".to_string(),
        display_name: "Panic Guard".to_string(),
        short_label: "Guard".to_string(),
        accent_hex: "#006494".to_string(),
    };
    let spec = PanelSpec {
        title: "Guard".to_string(),
        subtitle: "Test".to_string(),
        accent_hex: "#006494".to_string(),
        badges: Vec::new(),
        buttons: Vec::new(),
        footer_note: None,
        image: None,
    };
    let config = OverlayConfig {
        peer_dir: Some(test_dir.to_string_lossy().to_string()),
        ..OverlayConfig::default()
    };

    let handle =
        VrOverlayManager::start_with_backend(identity, spec, config, PanicOnPollBackend, |_| {})
            .expect("start worker");

    // パニック巻き戻しにより RunningResetGuard::drop が実行され running=false になること
    let deadline = Instant::now() + Duration::from_secs(5);
    while handle.status().running && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(15));
    }

    let status = handle.status();
    assert!(
        !status.running,
        "running flag must be reset to false after worker panic"
    );
    assert!(!status.steamvr_connected);
    assert!(!status.visible);
    assert!(handle.diagnostics().is_none());

    handle.stop();
    let _ = fs::remove_dir_all(&test_dir);
}

#[test]
fn info_upload_errors_backoff_500ms_and_reconnect_after_five_failures() {
    let config = head_locked_config(HudInfoPosition::Above);
    let tracking = pointer_tracking(
        Mat34::from_translation(-0.2, 1.0, -0.3),
        Mat34::from_translation(0.2, 1.0, -0.3),
    );
    let mut backend = MockBackend::new(tracking);
    backend.fail_info_appearance_remaining = MAX_CONSECUTIVE_UPLOAD_ERRORS;

    let (mut worker, test_dir) = make_test_worker("info_backoff_reconnect", config, backend);
    let t0 = Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);

    // 1 回目の失敗: エラーを記録し、情報欄の描画キャッシュを保持する
    worker.step_frame(t0);
    assert_eq!(worker.backend.info_appearance_calls, 1);
    assert_eq!(worker.consecutive_upload_errors, 1);
    assert!(worker.backend.connected);
    assert!(worker.info_dirty);
    assert!(worker.last_error.is_some());
    let cached_ptr = worker
        .cached_info_panel
        .as_ref()
        .expect("cached info panel")
        .1
        .rgba
        .as_ptr();

    // 500ms 未満の間は毎フレーム連打されず、キャッシュも再描画されない
    for offset in [16, 100, 499] {
        worker.step_frame(ms(offset));
        assert_eq!(worker.backend.info_appearance_calls, 1);
        assert!(worker.last_error.is_some());
        assert_eq!(
            worker
                .cached_info_panel
                .as_ref()
                .expect("cached info panel kept")
                .1
                .rgba
                .as_ptr(),
            cached_ptr
        );
    }

    // 500ms 間隔で 2〜4 回目の失敗（4 回目時点ではまだ切断しない）
    for (attempt, base_ms) in [(2, 500_u64), (3, 1000), (4, 1500)] {
        worker.step_frame(ms(base_ms));
        assert_eq!(worker.backend.info_appearance_calls, attempt);
        assert_eq!(worker.consecutive_upload_errors, attempt);
        assert!(worker.backend.connected);
        assert_eq!(worker.backend.disconnect_calls, 0);
        // バックオフ中は再試行しない
        worker.step_frame(ms(base_ms + 499));
        assert_eq!(worker.backend.info_appearance_calls, attempt);
    }

    // 5 回目の失敗でセッションをクリーン切断し、キャッシュと失敗カウンタをリセットする
    worker.step_frame(ms(2000));
    assert_eq!(worker.backend.info_appearance_calls, 5);
    assert_eq!(worker.backend.disconnect_calls, 1);
    assert!(!worker.backend.connected);
    assert_eq!(worker.consecutive_upload_errors, 0);
    assert!(worker.last_upload_error_at.is_none());
    assert!(worker.cached_info_panel.is_none());
    assert!(worker.last_error.is_some());

    // RECONNECT_INTERVAL 未満の間は再接続しない
    worker.step_frame(ms(2016));
    assert!(!worker.backend.connected);
    assert_eq!(worker.backend.connect_calls, 0);

    // RECONNECT_INTERVAL 経過後に自動再接続し、正常復帰する
    worker.step_frame(ms(2000) + RECONNECT_INTERVAL);
    assert!(worker.backend.connected);
    assert_eq!(worker.backend.connect_calls, 1);
    assert_eq!(worker.backend.info_appearance_calls, 6);
    assert!(!worker.info_dirty);
    assert!(worker.last_error.is_none());
    assert!(worker.backend.info_pose.is_some());

    worker.coordinator.cleanup();
    let _ = fs::remove_dir_all(&test_dir);
}

#[test]
fn high_frequency_panel_updates_are_throttled_and_drain_events_every_tick() {
    let mut config = head_locked_config(HudInfoPosition::Above);
    config.watch_gesture.enabled = false;
    let tracking = pointer_tracking(
        Mat34::from_translation(-0.2, 1.0, -0.3),
        Mat34::from_translation(0.2, 1.0, -0.3),
    );
    let (mut worker, test_dir) =
        make_test_worker("hf_throttle", config, MockBackend::new(tracking));
    let t0 = Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);

    // 初回転送（Main + Info）と drain_events 呼び出し
    worker.step_frame(t0);
    assert_eq!(worker.backend.upload_calls, 1);
    assert_eq!(worker.backend.info_appearance_calls, 1);
    assert_eq!(worker.backend.drain_events_calls, 1);

    // 既定上限 30Hz（最小間隔 34ms）未満に連打してもアップロードされない
    let mut next_spec = worker.spec.clone();
    next_spec.title = "frame-1".to_string();
    worker.apply_panel_update(1, next_spec.clone());
    worker.step_frame(ms(16));
    assert_eq!(worker.backend.upload_calls, 1);
    assert_eq!(worker.backend.info_appearance_calls, 1);
    assert_eq!(worker.backend.drain_events_calls, 2);

    // 同一世代番号の再送は O(1) で無視される
    let prev_content_gen = worker.panel_content_gen;
    worker.apply_panel_update(1, next_spec.clone());
    assert_eq!(worker.panel_content_gen, prev_content_gen);

    // 34ms 経過前に別世代が届いても保留され、34ms 経過後に最新 1 回だけ転送される
    next_spec.title = "frame-2".to_string();
    worker.apply_panel_update(2, next_spec.clone());
    worker.step_frame(ms(33));
    assert_eq!(worker.backend.upload_calls, 1);
    assert_eq!(worker.backend.info_appearance_calls, 1);
    assert_eq!(worker.backend.drain_events_calls, 3);

    worker.step_frame(ms(34));
    assert_eq!(worker.backend.upload_calls, 2);
    assert_eq!(worker.backend.info_appearance_calls, 2);
    assert_eq!(worker.uploaded_panel_gen, worker.panel_content_gen);
    assert_eq!(worker.uploaded_info_gen, worker.info_content_gen);
    assert_eq!(worker.backend.drain_events_calls, 4);

    // max_upload_hz = 10（最小間隔 100ms）へ変更して厳密に守られること
    let mut slow_cfg = worker.config.clone();
    slow_cfg.max_upload_hz = Some(10);
    worker.apply_config_update(1, slow_cfg);
    worker.step_frame(ms(50));
    assert_eq!(worker.backend.upload_calls, 2);
    worker.step_frame(ms(133));
    assert_eq!(worker.backend.upload_calls, 2);
    worker.step_frame(ms(134));
    assert_eq!(worker.backend.upload_calls, 3);
    assert_eq!(worker.backend.info_appearance_calls, 3);

    worker.coordinator.cleanup();
    let _ = fs::remove_dir_all(&test_dir);
}

#[test]
fn update_panel_burst_never_blocks_and_renders_latest_preview() {
    let dir_name = format!("toolkit_vr_burst_{}", std::process::id());
    let test_dir = std::env::temp_dir().join(dir_name);
    let _ = fs::remove_dir_all(&test_dir);

    let identity = AppIdentity {
        app_id: "burst-app".to_string(),
        display_name: "Burst App".to_string(),
        short_label: "Burst".to_string(),
        accent_hex: "#006494".to_string(),
    };
    let base_spec = PanelSpec {
        title: "init".to_string(),
        subtitle: "sub".to_string(),
        accent_hex: "#006494".to_string(),
        badges: Vec::new(),
        buttons: Vec::new(),
        footer_note: None,
        image: None,
    };
    let config = OverlayConfig {
        peer_dir: Some(test_dir.to_string_lossy().to_string()),
        ..OverlayConfig::default()
    };

    let backend = NullBackend::with_tracking(TrackingSnapshot::default());
    let handle =
        VrOverlayManager::start_with_backend(identity, base_spec.clone(), config, backend, |_| {})
            .expect("start burst worker");

    for i in 1..=200_u32 {
        let mut spec = base_spec.clone();
        spec.title = format!("burst-{i}");
        handle
            .update_panel(spec)
            .expect("non-blocking update_panel");
    }

    let png = handle.render_preview_png().expect("preview after burst");
    assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);

    handle.stop();
    let _ = fs::remove_dir_all(&test_dir);
}

#[test]
fn cargo_toml_uses_single_mpl2_license() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cargo_toml = fs::read_to_string(root.join("Cargo.toml")).expect("read Cargo.toml");
    assert!(cargo_toml.contains(r#"license = "MPL-2.0""#));
    assert!(!cargo_toml.contains("GPL-3.0"));
    assert!(root.join("LICENSE").is_file());
    assert!(!root.join("LICENSE-MPL-2.0").exists());
    assert!(!root.join("LICENSE-GPL-3.0").exists());
    let license_text = fs::read_to_string(root.join("LICENSE")).expect("read LICENSE");
    assert!(license_text.starts_with("Mozilla Public License Version 2.0"));
}
