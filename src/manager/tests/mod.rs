//! オーバーレイマネージャ（起動・基本制御・座標判定・診断ログ・安全停止）の単体テスト。

mod diagnostics_and_lifecycle;
mod head_locked;
mod pointer_and_evade;

use std::fs;
use std::path::Path;
use std::sync::mpsc;

use super::*;
use crate::backend::{NullBackend, TrackingSnapshot};
use crate::error::OverlayError;
use crate::math::{Mat34, Vec3, compute_head_locked_layout};
use crate::renderer::{HUD_WIDTH, RenderContext, hud_buttons_height, hud_info_height};
use crate::types::{ButtonStyle, HudInfoPosition, MountPreset, OverlayButton, StatusBadge};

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
pub(super) struct MockBackend {
    pub(super) connected: bool,
    pub(super) tracking: TrackingSnapshot,
    pub(super) external_conflicts: Vec<String>,
    pub(super) fail_props_remaining: u32,
    pub(super) props_calls: u32,
    pub(super) upload_calls: u32,
    pub(super) applied_sort_orders: Vec<u32>,
    pub(super) applied_flags: Vec<(i32, bool)>,
    pub(super) last_transform: Option<Mat34>,
    pub(super) transform_calls: u32,
    pub(super) haptic_calls: u32,
    pub(super) cursor_appearance_calls: u32,
    pub(super) cursor_visible: bool,
    pub(super) last_transform_device: Option<u32>,
    pub(super) haptic_devices: Vec<u32>,
    pub(super) info_supported: bool,
    pub(super) info_appearance_calls: u32,
    pub(super) fail_info_appearance_remaining: u32,
    pub(super) info_pose: Option<Mat34>,
    pub(super) connect_calls: u32,
    pub(super) disconnect_calls: u32,
    pub(super) drain_events_calls: u32,
    pub(super) last_alpha: Option<f32>,
    pub(super) last_visible: Option<bool>,
}

impl MockBackend {
    pub(super) fn new(tracking: TrackingSnapshot) -> Self {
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

pub(super) fn make_test_worker(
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

/// 腕時計判定を切り、右手で左手首パネルを 10cm 手前から指すテスト用の構成を作る。
pub(super) fn pointer_test_setup() -> (OverlayConfig, Mat34, f32, f32) {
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

pub(super) fn pointer_tracking(left_pose: Mat34, right_pose: Mat34) -> TrackingSnapshot {
    TrackingSnapshot {
        hmd: Some(Mat34::from_translation(0.0, 1.5, 0.0)),
        left_controller_index: Some(1),
        right_controller_index: Some(2),
        left_pose: Some(left_pose),
        right_pose: Some(right_pose),
        ..TrackingSnapshot::default()
    }
}

pub(super) fn head_locked_config(info_position: HudInfoPosition) -> OverlayConfig {
    let mut config = OverlayConfig {
        placement: PanelPlacement::HeadLocked,
        ..OverlayConfig::default()
    };
    config.head_locked.info_position = info_position;
    config.touch.pointer_offset_m = [0.0, 0.0, 0.0];
    config
}

/// 視界固定時のボタン群（ボタン 1 個）のワールド姿勢と縦横寸法を返す。
pub(super) fn head_locked_panel(
    config: &OverlayConfig,
    hmd: &Mat34,
    spec: &PanelSpec,
) -> (Mat34, f32, f32) {
    let hud = config.head_locked.sanitized();
    let w = hud.buttons_width_m;
    let h = w * (hud_buttons_height(spec) as f32 / HUD_WIDTH as f32);
    let ih = hud.info_width_m * (hud_info_height(spec) as f32 / HUD_WIDTH as f32);
    let layout = compute_head_locked_layout(&hud, h, ih);
    (hmd.mul_mat(&layout.buttons), w, h)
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
