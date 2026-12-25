//! OpenVR バックエンド（ABI・探索・フラグ・セッション排他）の単体テスト。

use std::fs;
use std::path::{Path, PathBuf};

use super::abi::{
    BUTTON_STEAMVR_TRIGGER, HmdVector3, OVERLAY_SLOTS_027, OVERLAY_SLOTS_028,
    RenderModelComponentState, RenderModelControllerModeState, SYSTEM_SLOTS_022, SYSTEM_SLOTS_026,
    TRIGGER_AXIS_INDEX, VrControllerState, VrEvent, VrTexture, trigger_value_from_state,
};
use super::ops::{apply_default_overlay_flags_with, has_rotation};
use super::*;

#[test]
fn openvr_abi_struct_sizes_match_c_spec() {
    assert_eq!(std::mem::size_of::<HmdMatrix34>(), 48);
    assert_eq!(std::mem::size_of::<HmdVector3>(), 12);
    assert_eq!(std::mem::size_of::<VrTextureBounds>(), 16);
    assert_eq!(std::mem::size_of::<TrackedDevicePose>(), 80);
}

#[test]
fn controller_state_matches_openvr_layout_and_reads_trigger() {
    // OpenVR SDK: Windows は自然境界（64 バイト）、Linux / macOS は 4 バイト詰め（60 バイト）
    let expected = if cfg!(windows) { 64 } else { 60 };
    assert_eq!(std::mem::size_of::<VrControllerState>(), expected);

    // GetControllerState は IVRSystem の TriggerHapticPulse の 2 つ手前
    for slots in [SYSTEM_SLOTS_026, SYSTEM_SLOTS_022] {
        assert_eq!(slots.get_controller_state + 2, slots.trigger_haptic_pulse);
    }

    let mut state = VrControllerState::default();
    assert_eq!(trigger_value_from_state(&state), 0.0);
    state.axis[TRIGGER_AXIS_INDEX].x = 0.6;
    assert!((trigger_value_from_state(&state) - 0.6).abs() < 1e-6);
    state.axis[TRIGGER_AXIS_INDEX].x = f32::NAN;
    assert_eq!(trigger_value_from_state(&state), 0.0);
    state.button_pressed = 1_u64 << BUTTON_STEAMVR_TRIGGER;
    assert_eq!(trigger_value_from_state(&state), 1.0);
}

#[test]
fn overlay_fntable_slot_deltas_are_consistent() {
    // IVROverlay_027 -> IVROverlay_028:
    // スロット 2 に 1 メソッド追加 (+1)、ShowOverlay 前にさらに 1 メソッド追加 (+2)
    assert_eq!(
        OVERLAY_SLOTS_028.find_overlay,
        OVERLAY_SLOTS_027.find_overlay
    );
    assert_eq!(
        OVERLAY_SLOTS_028.create_overlay,
        OVERLAY_SLOTS_027.create_overlay
    );
    assert_eq!(
        OVERLAY_SLOTS_028.destroy_overlay,
        OVERLAY_SLOTS_027.destroy_overlay + 1
    );
    assert_eq!(
        OVERLAY_SLOTS_028.set_overlay_flag,
        OVERLAY_SLOTS_027.set_overlay_flag + 1
    );
    assert_eq!(
        OVERLAY_SLOTS_028.set_overlay_alpha,
        OVERLAY_SLOTS_027.set_overlay_alpha + 1
    );
    assert_eq!(
        OVERLAY_SLOTS_028.set_overlay_sort_order,
        OVERLAY_SLOTS_027.set_overlay_sort_order + 1
    );
    assert_eq!(
        OVERLAY_SLOTS_028.set_overlay_width_in_meters,
        OVERLAY_SLOTS_027.set_overlay_width_in_meters + 1
    );
    assert_eq!(
        OVERLAY_SLOTS_028.set_overlay_texture_bounds,
        OVERLAY_SLOTS_027.set_overlay_texture_bounds + 1
    );
    assert_eq!(
        OVERLAY_SLOTS_028.set_overlay_transform_tracked_device_relative,
        OVERLAY_SLOTS_027.set_overlay_transform_tracked_device_relative + 1
    );
    assert_eq!(
        OVERLAY_SLOTS_028.show_overlay,
        OVERLAY_SLOTS_027.show_overlay + 2
    );
    assert_eq!(
        OVERLAY_SLOTS_028.hide_overlay,
        OVERLAY_SLOTS_027.hide_overlay + 2
    );
    assert_eq!(
        OVERLAY_SLOTS_028.set_overlay_input_method,
        OVERLAY_SLOTS_027.set_overlay_input_method + 2
    );
    assert_eq!(
        OVERLAY_SLOTS_028.clear_overlay_texture,
        OVERLAY_SLOTS_027.clear_overlay_texture + 2
    );
    assert_eq!(
        OVERLAY_SLOTS_028.set_overlay_raw,
        OVERLAY_SLOTS_027.set_overlay_raw + 2
    );
    // SetOverlayTexture -> ClearOverlayTexture -> SetOverlayRaw の連番関係を確認
    for slots in [OVERLAY_SLOTS_028, OVERLAY_SLOTS_027] {
        assert_eq!(slots.set_overlay_texture + 1, slots.clear_overlay_texture);
        assert_eq!(slots.clear_overlay_texture + 1, slots.set_overlay_raw);
    }
}

#[test]
fn render_model_and_texture_structs_match_openvr_layout() {
    // RenderModel_ComponentState_t: HmdMatrix34_t x 2 + uint32_t（4 バイト詰め）
    assert_eq!(std::mem::size_of::<RenderModelComponentState>(), 100);
    assert_eq!(std::mem::size_of::<RenderModelControllerModeState>(), 1);
    // Texture_t: void* + enum x 2
    assert_eq!(std::mem::size_of::<VrTexture>(), 16);
    // GetStringTrackedDeviceProperty は GetControllerState の手前（IVRSystem_026 で 9、022 で 6）
    assert_eq!(SYSTEM_SLOTS_026.get_string_tracked_device_property, 28);
    assert_eq!(SYSTEM_SLOTS_022.get_string_tracked_device_property, 27);
}

#[test]
fn rejects_empty_tip_matrix() {
    assert!(!has_rotation(&Mat34 { m: [[0.0; 4]; 3] }));
    assert!(has_rotation(&Mat34::identity()));
}

#[test]
fn known_external_keys_cover_major_ovr_tools() {
    let keys: Vec<&str> = KNOWN_EXTERNAL_KEYS.iter().map(|(k, _)| *k).collect();
    for required in [
        "xiexe.xsoverlay.wrist",
        "xiexe.xsoverlay",
        "OVRToolkit.Wrist",
        "OVRToolkit.Dashboard",
        "VRCX",
    ] {
        assert!(
            keys.contains(&required),
            "KNOWN_EXTERNAL_KEYS に {required} が含まれること"
        );
    }
}

#[test]
fn parse_openvr_paths_json_handles_bom_null_and_dedup() {
    let bom_json = "\u{feff}{\"runtime\":[\"F:\\\\SteamLibrary\\\\steamapps\\\\common\\\\SteamVR\\\\\",\"F:\\\\SteamLibrary\\\\steamapps\\\\common\\\\SteamVR\",\"  \"]}";
    let roots = parse_openvr_paths_json(bom_json);
    assert_eq!(
        roots,
        vec![PathBuf::from(r"F:\SteamLibrary\steamapps\common\SteamVR")]
    );

    assert_eq!(
        parse_openvr_paths_json(r#"{"runtime": null}"#),
        Vec::<PathBuf>::new()
    );
    assert_eq!(parse_openvr_paths_json(r"{}"), Vec::<PathBuf>::new());
}

#[test]
fn parse_steam_library_folders_vdf_extracts_escaped_paths() {
    let vdf = r#"
"libraryfolders"
{
    // comment
    "0"
    {
        "path"      "C:\\Program Files (x86)\\Steam"
        "label"     ""
    }
    "1"
    {
        "path"      "F:\\Games\\SteamLibrary\\"
    }
    "2"
    {
        "path"      "F:\\Games\\SteamLibrary"
    }
}
"#;
    let libs = parse_steam_library_folders_vdf(vdf);
    assert_eq!(
        libs,
        vec![
            PathBuf::from(r"C:\Program Files (x86)\Steam"),
            PathBuf::from(r"F:\Games\SteamLibrary"),
        ]
    );
}

#[test]
fn classify_override_candidates_distinguishes_vrclient_and_openvr_api() {
    let vr = classify_override_candidates(r"D:\SteamVR\bin\win64\vrclient_x64.dll");
    assert_eq!(vr.len(), 1);
    assert_eq!(vr[0].kind, CandidateKind::VrClient);

    let api = classify_override_candidates(r"D:\SteamVR\bin\win64\openvr_api.dll");
    assert_eq!(api.len(), 1);
    assert_eq!(api[0].kind, CandidateKind::OpenVrApi);

    assert_eq!(classify_override_candidates("   "), []);
}

#[test]
fn overlay_flag_bitmask_constants_match_openvr_c_spec() {
    assert_eq!(VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS, 1 << 14);
    assert_eq!(VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS, 16_384);
    assert_eq!(VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION, 1 << 19);
    assert_eq!(VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION, 524_288);
    assert_eq!(
        VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS & VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION,
        0
    );
}

#[test]
fn resolve_overlay_api_verifies_set_overlay_flag_slot_and_rejects_null() {
    use std::sync::Mutex;

    static RECORDED_FLAGS: Mutex<Vec<(u64, i32, u8)>> = Mutex::new(Vec::new());

    unsafe extern "system" fn stub_fn() -> i32 {
        0
    }
    unsafe extern "system" fn mock_set_flag(handle: u64, flag: i32, enabled: u8) -> i32 {
        RECORDED_FLAGS
            .lock()
            .expect("lock")
            .push((handle, flag, enabled));
        0
    }

    // 1. 全スロット非 NULL の IVROverlay_028 FnTable を模擬
    let mut fntable_028: [*const c_void; 64] = [stub_fn as *const c_void; 64];
    fntable_028[OVERLAY_SLOTS_028.set_overlay_flag] = mock_set_flag as *const c_void;

    let resolver_ok = |name: &str| -> Result<*const *const c_void, i32> {
        if name == OVERLAY_SLOTS_028.version {
            Ok(fntable_028.as_ptr())
        } else {
            Err(-1)
        }
    };
    let (api, ver) = resolve_overlay_api(&resolver_ok).expect("resolve 028");
    assert_eq!(ver, "FnTable:IVROverlay_028");

    RECORDED_FLAGS.lock().expect("lock").clear();
    // SAFETY: テスト内のモック FnTable に設定した関数ポインタを検証呼び出しする。
    unsafe {
        assert_eq!(
            (api.set_flag)(42, VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS as i32, 1),
            0
        );
        assert_eq!(
            (api.set_flag)(42, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION as i32, 1),
            0
        );
    }
    let recorded = RECORDED_FLAGS.lock().expect("lock").clone();
    assert_eq!(recorded, vec![(42, 16_384, 1), (42, 524_288, 1)]);

    // 2. IVROverlay_027 フォールバックでも SetOverlayFlag スロット (10) が解決されること
    let mut fntable_027: [*const c_void; 64] = [stub_fn as *const c_void; 64];
    fntable_027[OVERLAY_SLOTS_027.set_overlay_flag] = mock_set_flag as *const c_void;
    let resolver_027 = |name: &str| -> Result<*const *const c_void, i32> {
        if name == OVERLAY_SLOTS_027.version {
            Ok(fntable_027.as_ptr())
        } else {
            Err(-1)
        }
    };
    let (api_027, ver_027) = resolve_overlay_api(&resolver_027).expect("resolve 027");
    assert_eq!(ver_027, "FnTable:IVROverlay_027");
    RECORDED_FLAGS.lock().expect("lock").clear();
    // SAFETY: テスト内のモック FnTable に設定した関数ポインタを検証呼び出しする。
    unsafe {
        assert_eq!(
            (api_027.set_flag)(99, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION as i32, 1),
            0
        );
    }
    assert_eq!(
        *RECORDED_FLAGS.lock().expect("lock"),
        vec![(99, 524_288, 1)]
    );

    // 3. SetOverlayFlag スロットが NULL の FnTable は検証で拒否されること
    let mut fntable_null_flag: [*const c_void; 64] = [stub_fn as *const c_void; 64];
    fntable_null_flag[OVERLAY_SLOTS_028.set_overlay_flag] = std::ptr::null();
    let resolver_null = |name: &str| -> Result<*const *const c_void, i32> {
        if name == OVERLAY_SLOTS_028.version {
            Ok(fntable_null_flag.as_ptr())
        } else {
            Err(-1)
        }
    };
    let err = resolve_overlay_api(&resolver_null)
        .err()
        .expect("must fail");
    let msg = err.to_string();
    assert!(msg.contains("スロット 11"), "unexpected error: {msg}");
    assert!(msg.contains("NULL"), "unexpected error: {msg}");
}

#[test]
fn known_external_keys_exclude_non_wrist_overlays() {
    let keys: Vec<&str> = KNOWN_EXTERNAL_KEYS.iter().map(|(k, _)| *k).collect();
    let names: Vec<&str> = KNOWN_EXTERNAL_KEYS.iter().map(|(_, n)| *n).collect();
    for excluded_key in ["steam.overlay.1009850", "elvissteinjr.DesktopPlus"] {
        assert!(
            !keys.contains(&excluded_key),
            "非手首オーバーレイ {excluded_key} は自動退避対象から除外されること"
        );
    }
    for excluded_name in ["OVR Advanced Settings", "Desktop+"] {
        assert!(
            !names.contains(&excluded_name),
            "非手首オーバーレイ {excluded_name} は自動退避対象から除外されること"
        );
    }
}

#[test]
fn session_active_guard_blocks_double_init_and_releases_on_drop() {
    use std::sync::Mutex;

    static TEST_GUARD_LOCK: Mutex<()> = Mutex::new(());
    let _serial = TEST_GUARD_LOCK.lock().expect("lock");

    assert!(!OPENVR_SESSION_ACTIVE.load(Ordering::Acquire));

    let guard = SessionActiveGuard::acquire().expect("first acquire must succeed");
    assert!(OPENVR_SESSION_ACTIVE.load(Ordering::Acquire));

    let second = SessionActiveGuard::acquire();
    assert!(second.is_err(), "second acquire while active must fail");

    let mut backend = OpenVrBackend::new();
    let connect_err = backend.try_connect(None).expect_err("double init blocked");
    assert!(
        connect_err.to_string().contains("既に OpenVR セッション"),
        "unexpected error: {connect_err}"
    );

    drop(guard);
    assert!(!OPENVR_SESSION_ACTIVE.load(Ordering::Acquire));

    let reacquired = SessionActiveGuard::acquire().expect("reacquire after drop");
    drop(reacquired);
    assert!(!OPENVR_SESSION_ACTIVE.load(Ordering::Acquire));
}

#[test]
fn validate_dll_path_rejects_unc_and_relative_paths_and_allows_safe_paths() {
    // UNC パス（\\・//・\\?\UNC\ 等）は即拒否
    for unc in [
        r"\\attacker\share\openvr_api.dll",
        "//attacker/share/openvr_api.dll",
        r"\\?\UNC\attacker\share\openvr_api.dll",
        r"\\?\unc\attacker\share\openvr_api.dll",
        "//?/UNC/attacker/share/openvr_api.dll",
        r"\\.\UNC\attacker\share\openvr_api.dll",
        r"\\.\pipe\openvr_api.dll",
    ] {
        let err = validate_dll_path(Path::new(unc))
            .expect_err(&format!("UNC パス {unc} は拒否されること"));
        assert!(
            err.to_string().contains("UNC"),
            "UNC エラー詳細が含まれること ({unc}): {err}"
        );
    }

    // 相対パスは即拒否
    for rel in [
        r".\openvr_api.dll",
        "./openvr_api.dll",
        r"..\openvr_api.dll",
        "../openvr_api.dll",
        r"bin\openvr_api.dll",
        "bin/openvr_api.dll",
        "C:openvr_api.dll",
        ".",
        "..",
        "   ",
    ] {
        assert!(
            validate_dll_path(Path::new(rel)).is_err(),
            "相対・不正パス {rel} は拒否されること"
        );
    }

    // 裸のファイル名は許可
    let bare = validate_dll_path(Path::new("openvr_api.dll")).expect("bare filename allowed");
    assert_eq!(
        bare,
        ValidatedDllPath::BareFileName(PathBuf::from("openvr_api.dll"))
    );

    #[cfg(target_os = "windows")]
    {
        assert_eq!(win_load_flags_for(&bare), 0x0000_0E00);
        assert!(
            validate_dll_path(Path::new(r"\openvr_api.dll")).is_err(),
            "ドライブ未指定のルート相対パスは拒否されること"
        );

        let abs = validate_dll_path(Path::new(
            r"C:\Program Files (x86)\Steam\steamapps\common\SteamVR\bin\win64\openvr_api.dll",
        ))
        .expect("absolute windows path allowed");
        assert!(matches!(abs, ValidatedDllPath::AbsoluteLocalPath(_)));
        assert_eq!(win_load_flags_for(&abs), 0x0000_1100);
    }

    #[cfg(not(target_os = "windows"))]
    {
        let abs = validate_dll_path(Path::new("/usr/lib/libopenvr_api.so"))
            .expect("absolute unix path allowed");
        assert!(matches!(abs, ValidatedDllPath::AbsoluteLocalPath(_)));
    }

    // 実在するローカル一時ファイルは正規化後も許可される
    let tmp_file = std::env::temp_dir().join(format!(
        "toolkit_vr_dll_path_test_{}.tmp",
        std::process::id()
    ));
    fs::write(&tmp_file, b"stub").expect("write temp file");
    let canonical_ok = validate_dll_path(&tmp_file).expect("existing local file allowed");
    assert!(matches!(
        canonical_ok,
        ValidatedDllPath::AbsoluteLocalPath(_)
    ));
    let _ = fs::remove_file(&tmp_file);
}

#[test]
fn extract_valid_pose_handles_non_binary_c_bool_bytes_safely() {
    let mut pose = TrackedDevicePose::default();
    pose.device_to_absolute_tracking.m[0][3] = 1.25;

    // 0 は false
    pose.device_is_connected = 0;
    pose.pose_is_valid = 1;
    assert!(extract_valid_pose(&[pose], 0).is_none());

    pose.device_is_connected = 1;
    pose.pose_is_valid = 0;
    assert!(extract_valid_pose(&[pose], 0).is_none());

    // C 側からの非 0/1 ビット (2, 0xFF) でも UB にならず true として扱われる
    pose.device_is_connected = 2;
    pose.pose_is_valid = 0xFF;
    let mat = extract_valid_pose(&[pose], 0).expect("non-zero u8 flags must be valid");
    assert!((mat.m[0][3] - 1.25).abs() < f32::EPSILON);
}

#[test]
fn set_overlay_flag_is_best_effort_on_compat_runtime_errors() {
    use std::sync::Mutex;

    static CALL_LOG: Mutex<Vec<(u64, i32, u8)>> = Mutex::new(Vec::new());

    unsafe extern "system" fn failing_set_flag(handle: u64, flag: i32, enabled: u8) -> i32 {
        CALL_LOG.lock().expect("lock").push((handle, flag, enabled));
        // ALVR / Virtual Desktop 等の未実装エラー応答を模擬
        10
    }

    CALL_LOG.lock().expect("lock").clear();
    apply_default_overlay_flags_with(failing_set_flag, 77);

    let calls = CALL_LOG.lock().expect("lock").clone();
    assert_eq!(
        calls,
        vec![
            (77, VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS as i32, 1),
            (77, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION as i32, 1),
        ]
    );
}

#[test]
fn vr_event_layout_and_new_fntable_slots_match_openvr_spec() {
    let expected = if cfg!(windows) { 64 } else { 60 };
    assert_eq!(std::mem::size_of::<VrEvent>(), expected);
    assert_eq!(std::mem::size_of::<[u64; 6]>(), 48);

    // GetDXGIOutputInfo / GetOutputDevice のスロット番号と相対位置
    assert_eq!(SYSTEM_SLOTS_026.get_dxgi_output_info, 8);
    assert_eq!(SYSTEM_SLOTS_026.get_output_device, 9);
    assert_eq!(SYSTEM_SLOTS_022.get_dxgi_output_info, 7);
    assert_eq!(SYSTEM_SLOTS_022.get_output_device, 8);
    for slots in [SYSTEM_SLOTS_026, SYSTEM_SLOTS_022] {
        assert_eq!(slots.get_dxgi_output_info + 1, slots.get_output_device);
        assert_eq!(
            slots.get_output_device + 3,
            slots.get_device_to_absolute_tracking_pose
        );
    }

    // PollNextOverlayEvent は SetOverlayInputMethod の 2 つ手前
    assert_eq!(OVERLAY_SLOTS_028.poll_next_overlay_event, 48);
    assert_eq!(OVERLAY_SLOTS_027.poll_next_overlay_event, 46);
    for slots in [OVERLAY_SLOTS_028, OVERLAY_SLOTS_027] {
        assert_eq!(
            slots.poll_next_overlay_event + 2,
            slots.set_overlay_input_method
        );
    }
}

#[test]
fn optional_adapter_and_event_slots_degrade_gracefully_when_null() {
    unsafe extern "system" fn stub_fn() -> i32 {
        0
    }

    // IVRSystem_026 でアダプタ取得・PollNextEvent スロットが NULL でも接続継続すること
    let mut sys_table: [*const c_void; 48] = [stub_fn as *const c_void; 48];
    sys_table[SYSTEM_SLOTS_026.get_dxgi_output_info] = std::ptr::null();
    sys_table[SYSTEM_SLOTS_026.get_output_device] = std::ptr::null();
    sys_table[SYSTEM_SLOTS_026.poll_next_event] = std::ptr::null();
    let sys_resolver = |name: &str| -> Result<*const *const c_void, i32> {
        if name == SYSTEM_SLOTS_026.version {
            Ok(sys_table.as_ptr())
        } else {
            Err(-1)
        }
    };
    let (sys_api, sys_ver) = resolve_system_api(&sys_resolver).expect("resolve system 026");
    assert_eq!(sys_ver, "FnTable:IVRSystem_026");
    assert!(sys_api.get_dxgi_output_info.is_none());
    assert!(sys_api.get_output_device.is_none());
    assert!(sys_api.poll_next_event.is_none());
    assert_eq!(SYSTEM_SLOTS_026.poll_next_event, 30);
    assert_eq!(SYSTEM_SLOTS_022.poll_next_event, 29);

    // IVROverlay_028 で PollNextOverlayEvent が NULL でも接続継続すること
    let mut ov_table: [*const c_void; 64] = [stub_fn as *const c_void; 64];
    ov_table[OVERLAY_SLOTS_028.poll_next_overlay_event] = std::ptr::null();
    let ov_resolver = |name: &str| -> Result<*const *const c_void, i32> {
        if name == OVERLAY_SLOTS_028.version {
            Ok(ov_table.as_ptr())
        } else {
            Err(-1)
        }
    };
    let (ov_api, ov_ver) = resolve_overlay_api(&ov_resolver).expect("resolve overlay 028");
    assert_eq!(ov_ver, "FnTable:IVROverlay_028");
    assert!(ov_api.poll_next_overlay_event.is_none());
}

#[test]
fn drain_overlay_events_respects_per_tick_limit_and_handles_invalid_handle() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static REMAINING: AtomicUsize = AtomicUsize::new(0);
    static CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn mock_poll(handle: u64, p_event: *mut VrEvent, size: u32) -> u8 {
        assert_eq!(handle, 55);
        assert!(!p_event.is_null());
        assert_eq!(size as usize, std::mem::size_of::<VrEvent>());
        CALLS.fetch_add(1, Ordering::SeqCst);
        let prev = REMAINING.load(Ordering::SeqCst);
        if prev > 0 {
            REMAINING.store(prev - 1, Ordering::SeqCst);
            // 非 0/1 バイトでも UB にならず true として扱われる
            2
        } else {
            0
        }
    }

    // 無効ハンドル・上限 0 は即リターン
    CALLS.store(0, Ordering::SeqCst);
    assert_eq!(
        drain_overlay_events_with(mock_poll, INVALID_OVERLAY_HANDLE, 64),
        0
    );
    assert_eq!(drain_overlay_events_with(mock_poll, 55, 0), 0);
    assert_eq!(CALLS.load(Ordering::SeqCst), 0);

    // 3 件だけ溜まっている場合は 4 回目で終了し 3 を返す
    REMAINING.store(3, Ordering::SeqCst);
    CALLS.store(0, Ordering::SeqCst);
    assert_eq!(drain_overlay_events_with(mock_poll, 55, 64), 3);
    assert_eq!(CALLS.load(Ordering::SeqCst), 4);
    assert_eq!(REMAINING.load(Ordering::SeqCst), 0);

    // 大量に溜まっている場合は上限件数で打ち切る
    REMAINING.store(1000, Ordering::SeqCst);
    CALLS.store(0, Ordering::SeqCst);
    assert_eq!(
        drain_overlay_events_with(mock_poll, 55, MAX_OVERLAY_EVENTS_PER_TICK),
        MAX_OVERLAY_EVENTS_PER_TICK
    );
    assert_eq!(CALLS.load(Ordering::SeqCst), MAX_OVERLAY_EVENTS_PER_TICK);
    assert_eq!(
        REMAINING.load(Ordering::SeqCst),
        1000 - MAX_OVERLAY_EVENTS_PER_TICK
    );
}
