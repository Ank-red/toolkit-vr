//! `types` モジュールの単体テスト。

use super::*;

fn assert_eq_trait<T: Eq>(_value: &T) {}

#[test]
fn overlay_config_deserializes_legacy_json_with_defaults() {
    let legacy_json = r#"{
        "widthM": 0.16,
        "alpha": 0.9,
        "sortOrder": 80,
        "mountPreset": "leftInnerWrist",
        "coexistenceMode": "exclusiveTab",
        "customOffset": {
            "xM": 0.0,
            "yM": 0.0,
            "zM": 0.0,
            "pitchDeg": 0.0,
            "yawDeg": 0.0,
            "rollDeg": 0.0
        },
        "watchGesture": {
            "enabled": true,
            "showNormalAngleDeg": 55.0,
            "hideNormalAngleDeg": 65.0,
            "showGazeAngleDeg": 45.0,
            "hideGazeAngleDeg": 55.0,
            "minDistanceM": 0.15,
            "maxDistanceM": 0.85
        },
        "touch": {
            "hoverDepthM": 0.045,
            "pressDepthM": 0.012,
            "releaseDepthM": 0.025,
            "debounceMs": 350,
            "hapticPulseUs": 1800,
            "fingertipOffsetM": [0.0, 0.0, -0.055]
        },
        "openvrDllPath": null,
        "peerDir": null,
        "extraExternalKeys": []
    }"#;

    let parsed: OverlayConfig = serde_json::from_str(legacy_json).expect("legacy json parse");
    assert!((parsed.width_m - 0.16).abs() < 1e-6);
    assert_eq!(parsed.sort_order, 80);
    assert!(parsed.auto_evade_external);
    assert_eq!(parsed.evade_sort_order_boost, 200);
    assert!(!parsed.diagnostics_enabled);
    assert!(parsed.diagnostics_log_path.is_none());
    assert!(parsed.font_path.is_none());
    assert!(parsed.max_upload_hz.is_none());
    assert_eq!(parsed.sanitized_max_upload_hz(), DEFAULT_MAX_UPLOAD_HZ);
    assert_eq!(
        parsed.min_upload_interval(),
        std::time::Duration::from_millis(34)
    );
    // 旧形式の押し込み判定項目は無視し、指先オフセットは光線始点として引き継ぐ
    assert!((parsed.touch.ray_max_distance_m - 0.60).abs() < 1e-6);
    assert!((parsed.touch.pointer_offset_m[2] - (-0.055)).abs() < 1e-6);
}

#[test]
fn overlay_runtime_status_maintains_eq_and_legacy_json_compat() {
    let legacy_status_json = r#"{
        "running": true,
        "steamvrConnected": true,
        "backendName": "NullBackend",
        "visible": false,
        "isActivePeer": true,
        "activePeerId": "app-a",
        "peers": [],
        "externalConflicts": ["OVR Toolkit"],
        "hoveredButtonId": null,
        "mountPreset": "leftInnerWrist",
        "coexistenceMode": "exclusiveTab",
        "lastError": null
    }"#;

    let status: OverlayRuntimeStatus =
        serde_json::from_str(legacy_status_json).expect("legacy status parse");
    assert_eq_trait(&status);
    assert_eq!(status.effective_mount_preset, MountPreset::LeftInnerWrist);
    assert!(!status.auto_evaded);
    assert!(status.diagnostics_summary.is_none());

    let mut other = status.clone();
    other.diagnostics_summary = Some("vis=true mount=LeftForearm".to_string());
    assert_ne!(status, other);
}

#[test]
fn overlay_diagnostics_format_summary_and_serde_roundtrip() {
    let mut diag = OverlayDiagnostics {
        timestamp_unix_ms: 1_733_560_000_123,
        steamvr_connected: true,
        backend_name: "MockBackend".to_string(),
        visible: true,
        configured_mount_preset: MountPreset::LeftInnerWrist,
        effective_mount_preset: MountPreset::LeftForearm,
        auto_evaded: true,
        effective_sort_order: 250,
        hmd_pose: Some(PoseDiagnostics::from_matrix([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 1.6],
            [0.0, 0.0, 1.0, 0.0],
        ])),
        left_controller_index: Some(1),
        right_controller_index: Some(2),
        left_controller_pose: Some(PoseDiagnostics::from_matrix([
            [1.0, 0.0, 0.0, -0.1],
            [0.0, 1.0, 0.0, 1.35],
            [0.0, 0.0, 1.0, -0.35],
        ])),
        right_controller_pose: None,
        panel_world_pose: None,
        touch_local_u: Some(0.5),
        touch_local_v: Some(0.35),
        pointer_distance_m: Some(0.12),
        trigger_pressed: true,
        interaction_locked: true,
        cursor_pressing: true,
        hovered_button_id: Some("record".to_string()),
        watch_distance_m: Some(0.412),
        watch_normal_angle_deg: Some(14.5),
        watch_gaze_angle_deg: Some(9.2),
        external_conflicts: vec!["OVR Toolkit".to_string()],
        peers: Vec::new(),
        is_active_peer: true,
        active_peer_id: Some("test-app".to_string()),
        stack_index: 0,
        summary: String::new(),
    };
    diag.summary = diag.format_summary();

    assert!(diag.summary.contains("mount=LeftForearm"));
    assert!(diag.summary.contains("evaded=true"));
    assert!(diag.summary.contains("sort=250"));
    assert!(
        diag.summary
            .contains("u=0.500,v=0.350,dist=0.120m,trigger=true")
    );
    assert!(
        diag.summary
            .contains("dist=0.412m,norm=14.5deg,gaze=9.2deg")
    );
    assert!(diag.summary.contains("conflicts=[OVR Toolkit]"));

    let json = serde_json::to_string(&diag).expect("serialize diagnostics");
    let restored: OverlayDiagnostics =
        serde_json::from_str(&json).expect("deserialize diagnostics");
    assert_eq!(restored, diag);
}

#[test]
fn color_from_hex_parses_valid_and_rejects_non_ascii_without_panic() {
    assert_eq!(
        ColorRgba::from_hex("#006494"),
        Some(ColorRgba::rgb(0x00, 0x64, 0x94))
    );
    assert_eq!(
        ColorRgba::from_hex("  #11223344  "),
        Some(ColorRgba::rgba(0x11, 0x22, 0x33, 0x44))
    );
    // 6 バイト・8 バイトの非 ASCII 文字列でもマルチバイトスライスパニックしないこと
    assert_eq!(ColorRgba::from_hex("#赤色"), None);
    assert_eq!(ColorRgba::from_hex("赤色"), None);
    assert_eq!(ColorRgba::from_hex("#赤色ff"), None);
    assert_eq!(ColorRgba::from_hex("#😀😀"), None);
    assert_eq!(ColorRgba::from_hex("#日本語"), None);
    assert_eq!(ColorRgba::from_hex("#zzzzzz"), None);
    assert_eq!(ColorRgba::from_hex(""), None);
}

#[test]
fn config_sanitization_clamps_non_finite_and_out_of_range_values() {
    let cfg = OverlayConfig {
        width_m: f32::NAN,
        alpha: f32::INFINITY,
        custom_offset: CustomOffset {
            x_m: f32::NAN,
            y_m: 99.0,
            z_m: f32::NEG_INFINITY,
            pitch_deg: 1000.0,
            yaw_deg: f32::NAN,
            roll_deg: -900.0,
        },
        watch_gesture: WatchGestureConfig {
            enabled: true,
            show_normal_angle_deg: f32::NAN,
            hide_normal_angle_deg: 10.0,
            show_gaze_angle_deg: -5.0,
            hide_gaze_angle_deg: f32::INFINITY,
            min_distance_m: 2.0,
            max_distance_m: 0.5,
        },
        touch: TouchConfig {
            ray_max_distance_m: f32::NAN,
            debounce_ms: u64::MAX,
            haptic_pulse_us: u16::MAX,
            pointer_offset_m: [f32::NAN, 10.0, f32::NEG_INFINITY],
        },
        ..OverlayConfig::default()
    };

    assert!((cfg.sanitized_width_m() - 0.145).abs() < 1e-6);
    assert!((cfg.sanitized_alpha() - 0.94).abs() < 1e-6);

    let mut hz_cfg = OverlayConfig {
        max_upload_hz: Some(0),
        ..OverlayConfig::default()
    };
    assert_eq!(hz_cfg.sanitized_max_upload_hz(), DEFAULT_MAX_UPLOAD_HZ);
    hz_cfg.max_upload_hz = Some(240);
    assert_eq!(hz_cfg.sanitized_max_upload_hz(), 60);
    assert_eq!(
        hz_cfg.min_upload_interval(),
        std::time::Duration::from_millis(17)
    );
    hz_cfg.max_upload_hz = Some(10);
    assert_eq!(hz_cfg.sanitized_max_upload_hz(), 10);
    assert_eq!(
        hz_cfg.min_upload_interval(),
        std::time::Duration::from_millis(100)
    );

    let off = cfg.custom_offset.sanitized();
    assert_eq!(off.x_m, 0.0);
    assert_eq!(off.y_m, 2.0);
    assert_eq!(off.z_m, 0.0);
    assert_eq!(off.pitch_deg, 360.0);
    assert_eq!(off.yaw_deg, 0.0);
    assert_eq!(off.roll_deg, -360.0);

    let wg = cfg.watch_gesture.sanitized();
    assert!(wg.hide_normal_angle_deg >= wg.show_normal_angle_deg);
    assert!(wg.hide_gaze_angle_deg >= wg.show_gaze_angle_deg);
    assert!(wg.max_distance_m > wg.min_distance_m);

    let tc = cfg.touch.sanitized();
    assert!((tc.ray_max_distance_m - 0.60).abs() < 1e-6);
    assert!(tc.debounce_ms <= 60_000);
    assert!(tc.haptic_pulse_us <= 3_999);
    assert!(tc.pointer_offset_m.iter().all(|v| v.is_finite()));
}

#[test]
fn partial_json_deserializes_with_defaults_for_config_structs() {
    let empty_cfg: OverlayConfig = serde_json::from_str("{}").expect("empty OverlayConfig");
    assert_eq!(empty_cfg, OverlayConfig::default());

    let partial_json = r#"{
        "widthM": 0.2,
        "customOffset": { "xM": 0.05 },
        "watchGesture": { "enabled": false },
        "touch": { "debounceMs": 500 }
    }"#;
    let partial: OverlayConfig = serde_json::from_str(partial_json).expect("partial config");
    let defaults = OverlayConfig::default();
    assert!((partial.width_m - 0.2).abs() < 1e-6);
    assert!((partial.alpha - defaults.alpha).abs() < 1e-6);
    assert!((partial.custom_offset.x_m - 0.05).abs() < 1e-6);
    assert_eq!(partial.custom_offset.y_m, 0.0);
    assert!(!partial.watch_gesture.enabled);
    assert_eq!(
        partial.watch_gesture.show_normal_angle_deg,
        defaults.watch_gesture.show_normal_angle_deg
    );
    assert_eq!(partial.touch.debounce_ms, 500);
    assert_eq!(
        partial.touch.haptic_pulse_us,
        defaults.touch.haptic_pulse_us
    );
}

fn encode_test_png(
    width: u32,
    height: u32,
    color_type: png::ColorType,
    data: &[u8],
    palette: Option<&[u8]>,
    trns: Option<&[u8]>,
) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color_type);
        encoder.set_depth(png::BitDepth::Eight);
        if let Some(plte) = palette {
            encoder.set_palette(plte.to_vec());
        }
        if let Some(alpha) = trns {
            encoder.set_trns(alpha.to_vec());
        }
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(data).expect("png data");
    }
    out
}

#[test]
fn panel_image_from_png_decodes_rgb_rgba_indexed_grayscale_and_gray_alpha() {
    // RGB -> RGBA (alpha=255)
    let rgb_png = encode_test_png(
        2,
        1,
        png::ColorType::Rgb,
        &[10, 20, 30, 40, 50, 60],
        None,
        None,
    );
    let rgb_img = PanelImage::from_png_bytes(&rgb_png, Some("次の案内".to_string())).expect("rgb");
    assert_eq!((rgb_img.width, rgb_img.height), (2, 1));
    assert_eq!(rgb_img.caption.as_deref(), Some("次の案内"));
    assert_eq!(rgb_img.rgba, vec![10, 20, 30, 255, 40, 50, 60, 255]);

    // RGBA -> RGBA
    let rgba_png = encode_test_png(1, 1, png::ColorType::Rgba, &[12, 34, 56, 128], None, None);
    let rgba_img = PanelImage::from_png_bytes(&rgba_png, None).expect("rgba");
    assert_eq!(rgba_img.rgba, vec![12, 34, 56, 128]);
    assert!(rgba_img.caption.is_none());

    // Indexed + tRNS -> RGBA
    let indexed_png = encode_test_png(
        2,
        1,
        png::ColorType::Indexed,
        &[0, 1],
        Some(&[200, 10, 20, 30, 40, 220]),
        Some(&[255, 100]),
    );
    let indexed_img = PanelImage::from_png_bytes(&indexed_png, None).expect("indexed");
    assert_eq!(indexed_img.rgba, vec![200, 10, 20, 255, 30, 40, 220, 100]);

    // Grayscale -> RGBA
    let gray_png = encode_test_png(2, 1, png::ColorType::Grayscale, &[0, 180], None, None);
    let gray_img = PanelImage::from_png_bytes(&gray_png, None).expect("gray");
    assert_eq!(gray_img.rgba, vec![0, 0, 0, 255, 180, 180, 180, 255]);

    // GrayscaleAlpha -> RGBA
    let ga_png = encode_test_png(1, 1, png::ColorType::GrayscaleAlpha, &[90, 200], None, None);
    let ga_img = PanelImage::from_png_bytes(&ga_png, None).expect("gray alpha");
    assert_eq!(ga_img.rgba, vec![90, 90, 90, 200]);
}

#[test]
fn panel_image_from_png_rejects_invalid_bytes_and_oversized_dimensions() {
    assert!(PanelImage::from_png_bytes(&[], None).is_err());
    assert!(PanelImage::from_png_bytes(b"not a png", None).is_err());

    let wide = vec![0_u8; (MAX_PANEL_IMAGE_DIM + 1) as usize * 3];
    let oversized_w = encode_test_png(
        MAX_PANEL_IMAGE_DIM + 1,
        1,
        png::ColorType::Rgb,
        &wide,
        None,
        None,
    );
    assert!(PanelImage::from_png_bytes(&oversized_w, None).is_err());

    let tall = vec![0_u8; (MAX_PANEL_IMAGE_DIM + 1) as usize * 3];
    let oversized_h = encode_test_png(
        1,
        MAX_PANEL_IMAGE_DIM + 1,
        png::ColorType::Rgb,
        &tall,
        None,
        None,
    );
    assert!(PanelImage::from_png_bytes(&oversized_h, None).is_err());

    // image フィールドのない旧 JSON の PanelSpec が互換デシリアライズできること
    let legacy_spec_json = r##"{
        "title": "Demo",
        "subtitle": "Sub",
        "accentHex": "#006494",
        "badges": [],
        "buttons": [],
        "footerNote": null
    }"##;
    let parsed: PanelSpec = serde_json::from_str(legacy_spec_json).expect("legacy spec");
    assert!(parsed.image.is_none());
}
