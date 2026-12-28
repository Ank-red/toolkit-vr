//! 第 25 次改修（`OverlayUiConfig`・Raw フレーム・`VREvent_Quit`・受動接続・推奨寸法）の単体テスト。

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::backend::{NullBackend, OverlayBackend, TrackingSnapshot};
use crate::error::OverlayError;
use crate::manager::VrOverlayManager;
use crate::renderer::{recommended_minimap_size, recommended_minimap_size_with_badges};
use crate::types::{
    AppIdentity, MINIMAP_RAW_HEADER_BYTES, OverlayConfig, OverlayRuntimeStatus, OverlayUiConfig,
    PanelImage, PanelPlacement, PanelSpec,
};

#[test]
fn overlay_ui_config_drops_path_fields_and_clamps_values() {
    let raw = r#"{
        "widthM": 99.0,
        "alpha": -5.0,
        "sortOrder": 999999,
        "openvrDllPath": "C:\\evil\\hijack.dll",
        "fontPath": "C:\\evil\\font.ttf",
        "peerDir": "C:\\evil\\peers",
        "diagnosticsLogPath": "C:\\evil\\out.jsonl",
        "maxUploadHz": 120
    }"#;

    let ui: OverlayUiConfig = serde_json::from_str(raw).expect("deserialize ui config");
    let mut cfg = OverlayConfig {
        openvr_dll_path: Some("C:\\safe\\openvr_api.dll".to_string()),
        font_path: Some("C:\\safe\\font.woff2".to_string()),
        peer_dir: Some("C:\\safe\\peers".to_string()),
        diagnostics_log_path: Some("C:\\safe\\diag.jsonl".to_string()),
        passive_connect: true,
        ..OverlayConfig::default()
    };

    cfg.apply_ui_config(ui);

    // パス項目・passive_connect は一切上書きされない
    assert_eq!(
        cfg.openvr_dll_path.as_deref(),
        Some("C:\\safe\\openvr_api.dll")
    );
    assert_eq!(cfg.font_path.as_deref(), Some("C:\\safe\\font.woff2"));
    assert_eq!(cfg.peer_dir.as_deref(), Some("C:\\safe\\peers"));
    assert_eq!(
        cfg.diagnostics_log_path.as_deref(),
        Some("C:\\safe\\diag.jsonl")
    );
    assert!(cfg.passive_connect);

    // 数値フィールドは安全範囲へクランプされる
    assert_eq!(cfg.width_m, 1.0);
    assert_eq!(cfg.alpha, 0.1);
    assert_eq!(cfg.sort_order, 10_000);
    assert_eq!(cfg.max_upload_hz, Some(60));
}

#[test]
fn panel_image_from_raw_le_frame_validates_header_and_length() {
    let mut frame = vec![0u8; MINIMAP_RAW_HEADER_BYTES + 2 * 2 * 4];
    frame[0..4].copy_from_slice(&2u32.to_le_bytes());
    frame[4..8].copy_from_slice(&2u32.to_le_bytes());
    frame[8] = 255;

    let img = PanelImage::from_raw_le_frame(&frame, Some("map".to_string())).expect("valid frame");
    assert_eq!((img.width, img.height), (2, 2));
    assert_eq!(img.rgba.len(), 16);
    assert_eq!(img.rgba[0], 255);
    assert_eq!(img.caption.as_deref(), Some("map"));

    assert!(PanelImage::from_raw_le_frame(&[1, 2, 3], None).is_err());
    let mut overflow = vec![0u8; 8];
    overflow[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
    overflow[4..8].copy_from_slice(&2u32.to_le_bytes());
    assert!(PanelImage::from_raw_le_frame(&overflow, None).is_err());
}

#[test]
fn recommended_minimap_size_and_status_helpers_match_layout() {
    assert_eq!(
        recommended_minimap_size(PanelPlacement::Wrist, 0, false),
        (464, 471)
    );
    assert_eq!(
        recommended_minimap_size(PanelPlacement::Wrist, 2, false),
        (464, 417)
    );
    assert_eq!(
        recommended_minimap_size_with_badges(PanelPlacement::Wrist, 0, false, 2),
        (464, 427)
    );
    assert_eq!(
        recommended_minimap_size(PanelPlacement::Wrist, 0, true),
        (464, 164)
    );
    assert_eq!(
        recommended_minimap_size(PanelPlacement::HeadLocked, 0, false),
        (472, 340)
    );

    let cfg = OverlayConfig::default();
    let waiting = OverlayRuntimeStatus::waiting(&cfg);
    assert!(waiting.running);
    assert!(!waiting.steamvr_connected);
    let stopped = OverlayRuntimeStatus::stopped(&cfg);
    assert!(!stopped.running);

    let mut null = NullBackend::with_tracking(TrackingSnapshot::default());
    assert!(null.is_runtime_available());
    assert!(!null.take_quit_requested());
    let _ = std::ptr::null::<c_void>();
}

struct PassiveMockBackend {
    connected: bool,
    available: Arc<AtomicBool>,
    quit_flag: Arc<AtomicBool>,
    connect_count: Arc<std::sync::atomic::AtomicU32>,
}

impl OverlayBackend for PassiveMockBackend {
    fn backend_name(&self) -> String {
        "PassiveMock".to_string()
    }
    fn is_connected(&self) -> bool {
        self.connected
    }
    fn try_connect(&mut self, _dll_override: Option<&str>) -> Result<(), OverlayError> {
        self.connected = true;
        self.connect_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn disconnect(&mut self) {
        self.connected = false;
    }
    fn ensure_overlay(&mut self, _key: &str, _name: &str) -> Result<(), OverlayError> {
        Ok(())
    }
    fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError> {
        Ok(TrackingSnapshot::default())
    }
    fn set_overlay_transform_relative(
        &mut self,
        _device_index: u32,
        _transform: &crate::math::Mat34,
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
    fn is_runtime_available(&self) -> bool {
        self.available.load(Ordering::Acquire)
    }
    fn take_quit_requested(&mut self) -> bool {
        self.quit_flag.swap(false, Ordering::AcqRel)
    }
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

#[test]
fn passive_connect_waits_handles_quit_reconnects_and_serves_preview() {
    let test_dir = std::env::temp_dir().join(format!("toolkit_vr_passive_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&test_dir);

    let available = Arc::new(AtomicBool::new(false));
    let quit_flag = Arc::new(AtomicBool::new(false));
    let connect_count = Arc::new(std::sync::atomic::AtomicU32::new(0));

    let backend = PassiveMockBackend {
        connected: false,
        available: Arc::clone(&available),
        quit_flag: Arc::clone(&quit_flag),
        connect_count: Arc::clone(&connect_count),
    };
    let identity = AppIdentity {
        app_id: "passive-op25".to_string(),
        display_name: "Passive OP25".to_string(),
        short_label: "Passive".to_string(),
        accent_hex: "#006494".to_string(),
    };
    let spec = PanelSpec {
        title: "Passive".to_string(),
        subtitle: "Wait".to_string(),
        accent_hex: "#006494".to_string(),
        badges: Vec::new(),
        buttons: Vec::new(),
        footer_note: None,
        image: None,
    };
    let config = OverlayConfig {
        peer_dir: Some(test_dir.to_string_lossy().to_string()),
        passive_connect: true,
        ..OverlayConfig::default()
    };

    let handle = VrOverlayManager::start_with_backend(identity, spec, config, backend, |_| {})
        .expect("start passive worker");

    // 1. ランタイム未起動中は接続せず待機し、並行プレビューも応答できること
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(connect_count.load(Ordering::SeqCst), 0);
    assert!(!handle.status().steamvr_connected);
    let preview = handle.render_preview_png().expect("preview while waiting");
    assert!(preview.starts_with(&[0x89, b'P', b'N', b'G']));

    // 2. ランタイム起動検知で自動接続されること
    available.store(true, Ordering::Release);
    assert!(wait_until(Duration::from_secs(3), || {
        handle.status().steamvr_connected
    }));
    assert_eq!(connect_count.load(Ordering::SeqCst), 1);

    // 3. VREvent_Quit で即座に切断し、ランタイム稼働中は終了待機ガードで再接続しないこと
    quit_flag.store(true, Ordering::Release);
    assert!(wait_until(Duration::from_secs(2), || {
        !handle.status().steamvr_connected
    }));
    assert_eq!(connect_count.load(Ordering::SeqCst), 1);

    // 4. 一度プロセス停止を観測して再起動すると再接続されること
    available.store(false, Ordering::Release);
    std::thread::sleep(Duration::from_millis(120));
    available.store(true, Ordering::Release);
    assert!(wait_until(Duration::from_secs(4), || {
        handle.status().steamvr_connected && connect_count.load(Ordering::SeqCst) == 2
    }));

    handle.stop();
    let _ = std::fs::remove_dir_all(&test_dir);
}
