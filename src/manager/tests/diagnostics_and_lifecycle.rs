//! 診断ログ出力・セキュリティ保護・パニックガード・再接続バックオフ・高頻度スロットルテスト。

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use super::super::diagnostics_log::{MAX_DIAGNOSTICS_LOG_BYTES, append_diagnostics_log};
use super::super::*;
use super::{MockBackend, head_locked_config, make_test_worker, pointer_tracking};
use crate::backend::{NullBackend, TrackingSnapshot};
use crate::error::OverlayError;
use crate::math::{Mat34, Vec3};
use crate::types::{CustomOffset, HudInfoPosition, MountPreset, PoseDiagnostics};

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
