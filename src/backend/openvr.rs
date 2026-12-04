//! `libloading` による SteamVR / OpenVR C-API 動的ロードバックエンド。
//!
//! すべての `unsafe` FFI 呼び出しを本モジュール内に隔離する。
//! `openvr_api.dll` が見つからない場合でも、SteamVR が標準インストールする
//! `vrclient_x64.dll`（`openvrpaths.vrpath` から自動検出）を直接ロードして動作する。

use std::ffi::{CString, c_char, c_void};
use std::fs;
use std::path::{Path, PathBuf};

use libloading::Library;
use serde::Deserialize;

use crate::backend::{OverlayBackend, TrackingSnapshot};
use crate::error::OverlayError;
use crate::math::Mat34;

/// `EVRApplicationType::VRApplication_Overlay`
const VR_APPLICATION_OVERLAY: i32 = 2;

/// `ETrackingUniverseOrigin::TrackingUniverseStanding`
const TRACKING_UNIVERSE_STANDING: i32 = 1;

/// `ETrackedControllerRole::TrackedControllerRole_LeftHand`
const CONTROLLER_ROLE_LEFT: i32 = 1;

/// `ETrackedControllerRole::TrackedControllerRole_RightHand`
const CONTROLLER_ROLE_RIGHT: i32 = 2;

/// OpenVR 最大トラッキングデバイス数 (`k_unMaxTrackedDeviceCount`)。
const MAX_TRACKED_DEVICES: usize = 64;

/// HMD の固定デバイスインデックス (`k_unTrackedDeviceIndex_Hmd`)。
const HMD_DEVICE_INDEX: usize = 0;

/// 無効なデバイスインデックス (`k_unTrackedDeviceIndexInvalid`)。
const INVALID_DEVICE_INDEX: u32 = 0xFFFF_FFFF;

/// 無効なオーバーレイハンドル (`k_ulOverlayHandleInvalid`)。
const INVALID_OVERLAY_HANDLE: u64 = 0;

/// 外部オーバーレイ自動検知の既知キー表 `(key, display_name)`。
const KNOWN_EXTERNAL_KEYS: &[(&str, &str)] = &[
    ("vrcx.overlay", "VRCX"),
    ("VRCX", "VRCX"),
    ("vrcx-0", "VRCX-0"),
    ("vrcx.wrist", "VRCX"),
    ("xsoverlay.wrist", "XSOverlay"),
    ("XSOverlay", "XSOverlay"),
    ("ovrtoolkit.wrist", "OVR Toolkit"),
    ("OVRToolkit", "OVR Toolkit"),
    ("steam.overlay.1009850", "OVR Advanced Settings"),
    ("elvissteinjr.DesktopPlus", "Desktop+"),
];

// --- OpenVR C-ABI 型定義 ---

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct HmdMatrix34 {
    m: [[f32; 4]; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct HmdVector3 {
    v: [f32; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct TrackedDevicePose {
    device_to_absolute_tracking: HmdMatrix34,
    velocity: HmdVector3,
    angular_velocity: HmdVector3,
    tracking_result: i32,
    pose_is_valid: bool,
    device_is_connected: bool,
}

// --- OpenVR 関数ポインタ型 ---

type VrInitInternalFn = unsafe extern "C" fn(pe_error: *mut i32, e_type: i32) -> u32;
type VrShutdownInternalFn = unsafe extern "C" fn();
type VrGetGenericInterfaceFn =
    unsafe extern "C" fn(pch_interface_version: *const c_char, pe_error: *mut i32) -> *mut c_void;
type VrClientCoreFactoryFn =
    unsafe extern "C" fn(p_interface_name: *const c_char, p_return_code: *mut i32) -> *mut c_void;

type ClientCoreInitFn = unsafe extern "system" fn(
    this: *mut c_void,
    e_application_type: i32,
    p_startup_info: *const c_char,
) -> i32;
type ClientCoreCleanupFn = unsafe extern "system" fn(this: *mut c_void);
type ClientCoreGetGenericInterfaceFn = unsafe extern "system" fn(
    this: *mut c_void,
    pch_name_and_version: *const c_char,
    pe_error: *mut i32,
) -> *mut c_void;

type GetDeviceToAbsoluteTrackingPoseFn = unsafe extern "system" fn(
    e_origin: i32,
    f_predicted_seconds_to_photons_from_now: f32,
    p_tracked_device_pose_array: *mut TrackedDevicePose,
    un_tracked_device_pose_array_count: u32,
);
type GetTrackedDeviceIndexForControllerRoleFn =
    unsafe extern "system" fn(un_device_type: i32) -> u32;
type TriggerHapticPulseFn = unsafe extern "system" fn(
    un_controller_device_index: u32,
    un_axis_id: u32,
    us_duration_micro_sec: u16,
);

type FindOverlayFn =
    unsafe extern "system" fn(pch_overlay_key: *const c_char, p_overlay_handle: *mut u64) -> i32;
type CreateOverlayFn = unsafe extern "system" fn(
    pch_overlay_key: *const c_char,
    pch_overlay_name: *const c_char,
    p_overlay_handle: *mut u64,
) -> i32;
type DestroyOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
type SetOverlayAlphaFn = unsafe extern "system" fn(ul_overlay_handle: u64, f_alpha: f32) -> i32;
type SetOverlaySortOrderFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, un_sort_order: u32) -> i32;
type SetOverlayWidthInMetersFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, f_width_in_meters: f32) -> i32;
type SetOverlayTransformTrackedDeviceRelativeFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    un_tracked_device: u32,
    p_tracked_device_to_overlay_transform: *const HmdMatrix34,
) -> i32;
type ShowOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
type HideOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
type SetOverlayRawFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    pv_buffer: *const c_void,
    un_width: u32,
    un_height: u32,
    un_bytes_per_pixel: u32,
) -> i32;

/// `IVRClientCore_003` C++ vtable（メソッド 0..4 の先頭レイアウト）。
#[repr(C)]
struct VrClientCoreVtable {
    init: ClientCoreInitFn,
    cleanup: ClientCoreCleanupFn,
    _is_interface_version_valid: *const c_void,
    get_generic_interface: ClientCoreGetGenericInterfaceFn,
}

#[derive(Debug, Clone, Copy)]
struct SystemSlots {
    version: &'static str,
    get_device_to_absolute_tracking_pose: usize,
    get_tracked_device_index_for_controller_role: usize,
    trigger_haptic_pulse: usize,
}

#[derive(Debug, Clone, Copy)]
struct OverlaySlots {
    version: &'static str,
    find_overlay: usize,
    create_overlay: usize,
    destroy_overlay: usize,
    set_overlay_alpha: usize,
    set_overlay_sort_order: usize,
    set_overlay_width_in_meters: usize,
    set_overlay_transform_tracked_device_relative: usize,
    show_overlay: usize,
    hide_overlay: usize,
    set_overlay_raw: usize,
}

/// OpenVR `IVRSystem_026`（SteamVR 2.x 現行）の検証済み FnTable スロット番号。
const SYSTEM_SLOTS_026: SystemSlots = SystemSlots {
    version: "FnTable:IVRSystem_026",
    get_device_to_absolute_tracking_pose: 12,
    get_tracked_device_index_for_controller_role: 18,
    trigger_haptic_pulse: 39,
};

/// OpenVR `IVRSystem_022`（旧 SteamVR フォールバック）の検証済み FnTable スロット番号。
const SYSTEM_SLOTS_022: SystemSlots = SystemSlots {
    version: "FnTable:IVRSystem_022",
    get_device_to_absolute_tracking_pose: 11,
    get_tracked_device_index_for_controller_role: 17,
    trigger_haptic_pulse: 35,
};

/// OpenVR `IVROverlay_028`（SteamVR 2.x 現行）の検証済み FnTable スロット番号。
const OVERLAY_SLOTS_028: OverlaySlots = OverlaySlots {
    version: "FnTable:IVROverlay_028",
    find_overlay: 0,
    create_overlay: 1,
    destroy_overlay: 3,
    set_overlay_alpha: 16,
    set_overlay_sort_order: 20,
    set_overlay_width_in_meters: 22,
    set_overlay_transform_tracked_device_relative: 35,
    show_overlay: 43,
    hide_overlay: 44,
    set_overlay_raw: 62,
};

/// OpenVR `IVROverlay_027`（旧 SteamVR フォールバック）の検証済み FnTable スロット番号。
const OVERLAY_SLOTS_027: OverlaySlots = OverlaySlots {
    version: "FnTable:IVROverlay_027",
    find_overlay: 0,
    create_overlay: 1,
    destroy_overlay: 2,
    set_overlay_alpha: 15,
    set_overlay_sort_order: 19,
    set_overlay_width_in_meters: 21,
    set_overlay_transform_tracked_device_relative: 34,
    show_overlay: 41,
    hide_overlay: 42,
    set_overlay_raw: 60,
};

struct SystemApi {
    get_poses: GetDeviceToAbsoluteTrackingPoseFn,
    get_controller_index: GetTrackedDeviceIndexForControllerRoleFn,
    trigger_haptic: TriggerHapticPulseFn,
}

struct OverlayApi {
    find_overlay: FindOverlayFn,
    create_overlay: CreateOverlayFn,
    destroy_overlay: DestroyOverlayFn,
    set_alpha: SetOverlayAlphaFn,
    set_sort_order: SetOverlaySortOrderFn,
    set_width: SetOverlayWidthInMetersFn,
    set_transform_relative: SetOverlayTransformTrackedDeviceRelativeFn,
    show: ShowOverlayFn,
    hide: HideOverlayFn,
    set_raw: SetOverlayRawFn,
}

enum RuntimeTransport {
    OpenVrApi {
        _lib: Library,
        shutdown_fn: VrShutdownInternalFn,
    },
    VrClientCore {
        _lib: Library,
        core_ptr: *mut c_void,
        cleanup_fn: ClientCoreCleanupFn,
    },
}

struct OpenVrSession {
    label: String,
    transport: RuntimeTransport,
    system: SystemApi,
    overlay: OverlayApi,
    overlay_handle: u64,
}

// SAFETY: `OpenVrSession` は単一の専用ワーカースレッドからのみ排他利用される。
unsafe impl Send for OpenVrSession {}

impl Drop for OpenVrSession {
    fn drop(&mut self) {
        if self.overlay_handle != INVALID_OVERLAY_HANDLE {
            // SAFETY: 有効なセッションとハンドルに対して破棄を呼ぶ。
            let _ = unsafe { (self.overlay.destroy_overlay)(self.overlay_handle) };
            self.overlay_handle = INVALID_OVERLAY_HANDLE;
        }
        match &self.transport {
            RuntimeTransport::OpenVrApi { shutdown_fn, .. } => {
                // SAFETY: `VR_InitInternal` 成功後に一度だけ終了処理を行う。
                unsafe { shutdown_fn() };
            }
            RuntimeTransport::VrClientCore {
                core_ptr,
                cleanup_fn,
                ..
            } => {
                // SAFETY: `IVRClientCore::Init` 成功後に一度だけ解放処理を行う。
                unsafe { cleanup_fn(*core_ptr) };
            }
        }
    }
}

/// SteamVR / OpenVR 動的ロードバックエンド本体。
#[derive(Default)]
pub struct OpenVrBackend {
    session: Option<OpenVrSession>,
}

impl OpenVrBackend {
    /// 未接続状態の `OpenVrBackend` を生成する。
    pub const fn new() -> Self {
        Self { session: None }
    }
}

impl OverlayBackend for OpenVrBackend {
    fn backend_name(&self) -> String {
        self.session
            .as_ref()
            .map(|s| s.label.clone())
            .unwrap_or_else(|| "OpenVR (未接続)".to_string())
    }

    fn is_connected(&self) -> bool {
        self.session.is_some()
    }

    fn try_connect(&mut self, dll_override: Option<&str>) -> Result<(), OverlayError> {
        if self.session.is_some() {
            return Ok(());
        }
        let session = connect_openvr(dll_override)?;
        self.session = Some(session);
        Ok(())
    }

    fn disconnect(&mut self) {
        self.session = None;
    }

    fn ensure_overlay(&mut self, key: &str, name: &str) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_mut() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        if sess.overlay_handle != INVALID_OVERLAY_HANDLE {
            return Ok(());
        }

        let key_c = to_cstring(key)?;
        let name_c = to_cstring(name)?;

        let mut handle = INVALID_OVERLAY_HANDLE;
        let create_fn = sess.overlay.create_overlay;
        // SAFETY: NUL 終端文字列と有効な出力ポインタを渡す。
        let code = unsafe { create_fn(key_c.as_ptr(), name_c.as_ptr(), &mut handle) };
        if code != 0 {
            return Err(OverlayError::OpenVrOverlay {
                op: "CreateOverlay",
                code,
            });
        }
        sess.overlay_handle = handle;
        Ok(())
    }

    fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };

        let mut poses = [TrackedDevicePose::default(); MAX_TRACKED_DEVICES];
        // SAFETY: 64 要素の配列と要素数を渡して全デバイスの現在姿勢を取得する。
        unsafe {
            (sess.system.get_poses)(
                TRACKING_UNIVERSE_STANDING,
                0.0,
                poses.as_mut_ptr(),
                MAX_TRACKED_DEVICES as u32,
            );
        }

        // SAFETY: OpenVR 標準ロール定数を渡して左右コントローラ番号を取得する。
        let left_raw = unsafe { (sess.system.get_controller_index)(CONTROLLER_ROLE_LEFT) };
        let right_raw = unsafe { (sess.system.get_controller_index)(CONTROLLER_ROLE_RIGHT) };

        let hmd = extract_valid_pose(&poses, HMD_DEVICE_INDEX);
        let left_controller_index = valid_device_index(left_raw);
        let right_controller_index = valid_device_index(right_raw);
        let left_pose = left_controller_index.and_then(|i| extract_valid_pose(&poses, i as usize));
        let right_pose =
            right_controller_index.and_then(|i| extract_valid_pose(&poses, i as usize));

        Ok(TrackingSnapshot {
            hmd,
            left_controller_index,
            right_controller_index,
            left_pose,
            right_pose,
        })
    }

    fn set_overlay_transform_relative(
        &mut self,
        device_index: u32,
        transform: &Mat34,
    ) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        if sess.overlay_handle == INVALID_OVERLAY_HANDLE {
            return Ok(());
        }
        let mat = HmdMatrix34 { m: transform.m };
        // SAFETY: 有効なオーバーレイハンドルと `HmdMatrix34` 参照を渡す。
        let code = unsafe {
            (sess.overlay.set_transform_relative)(sess.overlay_handle, device_index, &mat)
        };
        check_overlay_err("SetOverlayTransformTrackedDeviceRelative", code)
    }

    fn set_overlay_width_meters(&mut self, width_m: f32) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        if sess.overlay_handle == INVALID_OVERLAY_HANDLE {
            return Ok(());
        }
        // SAFETY: 有効なオーバーレイハンドルと幅を渡す。
        let code = unsafe { (sess.overlay.set_width)(sess.overlay_handle, width_m) };
        check_overlay_err("SetOverlayWidthInMeters", code)
    }

    fn set_overlay_alpha(&mut self, alpha: f32) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        if sess.overlay_handle == INVALID_OVERLAY_HANDLE {
            return Ok(());
        }
        // SAFETY: 有効なオーバーレイハンドルと不透明度を渡す。
        let code = unsafe { (sess.overlay.set_alpha)(sess.overlay_handle, alpha.clamp(0.0, 1.0)) };
        check_overlay_err("SetOverlayAlpha", code)
    }

    fn set_overlay_sort_order(&mut self, sort_order: u32) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        if sess.overlay_handle == INVALID_OVERLAY_HANDLE {
            return Ok(());
        }
        // SAFETY: 有効なオーバーレイハンドルと優先度を渡す。
        let code = unsafe { (sess.overlay.set_sort_order)(sess.overlay_handle, sort_order) };
        check_overlay_err("SetOverlaySortOrder", code)
    }

    fn set_overlay_visible(&mut self, visible: bool) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        if sess.overlay_handle == INVALID_OVERLAY_HANDLE {
            return Ok(());
        }
        let code = if visible {
            // SAFETY: 有効なオーバーレイハンドルを表示する。
            unsafe { (sess.overlay.show)(sess.overlay_handle) }
        } else {
            // SAFETY: 有効なオーバーレイハンドルを非表示にする。
            unsafe { (sess.overlay.hide)(sess.overlay_handle) }
        };
        check_overlay_err(
            if visible {
                "ShowOverlay"
            } else {
                "HideOverlay"
            },
            code,
        )
    }

    fn upload_rgba_texture(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        if sess.overlay_handle == INVALID_OVERLAY_HANDLE {
            return Ok(());
        }
        let expected_len = (width as usize) * (height as usize) * 4;
        if rgba.len() != expected_len {
            return Err(OverlayError::Render(
                "RGBA バッファ長が寸法と一致しません".into(),
            ));
        }
        // SAFETY: `rgba` は `width * height * 4` バイトの連続メモリであり同期的に読み取られる。
        let code = unsafe {
            (sess.overlay.set_raw)(
                sess.overlay_handle,
                rgba.as_ptr().cast::<c_void>(),
                width,
                height,
                4,
            )
        };
        check_overlay_err("SetOverlayRaw", code)
    }

    fn trigger_haptic_pulse(&mut self, device_index: u32, duration_us: u16) {
        if duration_us == 0 {
            return;
        }
        if let Some(sess) = self.session.as_ref() {
            // SAFETY: OpenVR 標準軸 0 に対して短いハプティクス振動を送る。
            unsafe { (sess.system.trigger_haptic)(device_index, 0, duration_us) };
        }
    }

    fn detect_external_overlays(&mut self, extra_keys: &[String]) -> Vec<String> {
        let Some(sess) = self.session.as_ref() else {
            return Vec::new();
        };
        let mut detected = Vec::new();

        for (key, display_name) in KNOWN_EXTERNAL_KEYS {
            if probe_overlay_exists(sess.overlay.find_overlay, key)
                && !detected.iter().any(|name| name == display_name)
            {
                detected.push((*display_name).to_string());
            }
        }
        for key in extra_keys {
            let trimmed = key.trim();
            if !trimmed.is_empty()
                && probe_overlay_exists(sess.overlay.find_overlay, trimmed)
                && !detected.iter().any(|name| name == trimmed)
            {
                detected.push(trimmed.to_string());
            }
        }
        detected
    }
}

fn to_cstring(value: &str) -> Result<CString, OverlayError> {
    CString::new(value)
        .map_err(|_| OverlayError::Manager("文字列に NUL 文字が含まれます".to_string()))
}

fn probe_overlay_exists(find_fn: FindOverlayFn, key: &str) -> bool {
    let Ok(c_key) = CString::new(key) else {
        return false;
    };
    let mut handle = INVALID_OVERLAY_HANDLE;
    // SAFETY: 読み取り専用の `FindOverlay` 検索であり、既存オーバーレイを変更しない。
    let err = unsafe { find_fn(c_key.as_ptr(), &mut handle) };
    err == 0 && handle != INVALID_OVERLAY_HANDLE
}

fn check_overlay_err(op: &'static str, code: i32) -> Result<(), OverlayError> {
    if code == 0 {
        Ok(())
    } else {
        Err(OverlayError::OpenVrOverlay { op, code })
    }
}

fn valid_device_index(idx: u32) -> Option<u32> {
    if idx != INVALID_DEVICE_INDEX && (idx as usize) < MAX_TRACKED_DEVICES {
        Some(idx)
    } else {
        None
    }
}

fn extract_valid_pose(poses: &[TrackedDevicePose], idx: usize) -> Option<Mat34> {
    let pose = poses.get(idx)?;
    if pose.device_is_connected && pose.pose_is_valid {
        Some(Mat34 {
            m: pose.device_to_absolute_tracking.m,
        })
    } else {
        None
    }
}

/// `openvr_api.dll` または SteamVR の `vrclient_x64.dll` へ動的接続する。
fn connect_openvr(dll_override: Option<&str>) -> Result<OpenVrSession, OverlayError> {
    let mut errors = Vec::new();

    // 1. openvr_api.dll / libopenvr_api.so を優先探索
    for candidate in openvr_api_candidates(dll_override) {
        match try_connect_via_openvr_api(&candidate) {
            Ok(session) => return Ok(session),
            Err(e) => errors.push(format!("{}: {e}", candidate.display())),
        }
    }

    // 2. フォールバック: SteamVR インストール済みの vrclient_x64.dll を直接ロード
    for candidate in vrclient_candidates() {
        match try_connect_via_vrclient(&candidate) {
            Ok(session) => return Ok(session),
            Err(e) => errors.push(format!("{}: {e}", candidate.display())),
        }
    }

    let detail = if errors.is_empty() {
        "SteamVR ランタイムまたは openvr_api.dll が見つかりません".to_string()
    } else {
        errors.into_iter().take(2).collect::<Vec<_>>().join(" / ")
    };
    Err(OverlayError::RuntimeNotFound(detail))
}

fn try_connect_via_openvr_api(path: &Path) -> Result<OpenVrSession, OverlayError> {
    // SAFETY: 動的ライブラリをロードし OpenVR C-API シンボルを解決する。
    let lib =
        unsafe { Library::new(path) }.map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))?;

    let (init_fn, shutdown_fn, get_iface_fn) = unsafe {
        let init_sym = lib
            .get::<VrInitInternalFn>(b"VR_InitInternal\0")
            .map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))?;
        let shutdown_sym = lib
            .get::<VrShutdownInternalFn>(b"VR_ShutdownInternal\0")
            .map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))?;
        let iface_sym = lib
            .get::<VrGetGenericInterfaceFn>(b"VR_GetGenericInterface\0")
            .map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))?;
        (*init_sym, *shutdown_sym, *iface_sym)
    };

    let mut init_err = 0_i32;
    // SAFETY: Overlay アプリケーション種別で OpenVR を初期化する。
    let _token = unsafe { init_fn(&mut init_err, VR_APPLICATION_OVERLAY) };
    if init_err != 0 {
        return Err(OverlayError::OpenVrInit {
            code: init_err,
            message: describe_init_error(init_err),
        });
    }

    let resolver = |name: &str| -> Result<*const *const c_void, i32> {
        let Ok(c_name) = CString::new(name) else {
            return Err(-1);
        };
        let mut err = 0_i32;
        // SAFETY: `VR_InitInternal` 成功後に FnTable インタフェースを取得する。
        let ptr = unsafe { get_iface_fn(c_name.as_ptr(), &mut err) };
        if err != 0 || ptr.is_null() {
            Err(err)
        } else {
            Ok(ptr.cast::<*const c_void>())
        }
    };

    let result = resolve_system_and_overlay(&resolver);
    let (system, overlay, ver_label) = match result {
        Ok(ok) => ok,
        Err(err) => {
            // SAFETY: 初期化済みセッションを安全に解放してからエラーを返す。
            unsafe { shutdown_fn() };
            return Err(err);
        }
    };

    Ok(OpenVrSession {
        label: format!("OpenVR (openvr_api, {ver_label})"),
        transport: RuntimeTransport::OpenVrApi {
            _lib: lib,
            shutdown_fn,
        },
        system,
        overlay,
        overlay_handle: INVALID_OVERLAY_HANDLE,
    })
}

fn try_connect_via_vrclient(path: &Path) -> Result<OpenVrSession, OverlayError> {
    if !path.is_file() {
        return Err(OverlayError::RuntimeNotFound(
            "vrclient ライブラリが存在しません".to_string(),
        ));
    }
    // SAFETY: SteamVR ランタイムの vrclient ライブラリをロードしファクトリを取得する。
    let lib =
        unsafe { Library::new(path) }.map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))?;

    let factory_fn: VrClientCoreFactoryFn = unsafe {
        let sym = lib
            .get::<VrClientCoreFactoryFn>(b"VRClientCoreFactory\0")
            .map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))?;
        *sym
    };

    let core_ver = c"IVRClientCore_003";
    let mut factory_err = 0_i32;
    // SAFETY: `IVRClientCore_003` インスタンスを取得する。
    let core_ptr = unsafe { factory_fn(core_ver.as_ptr(), &mut factory_err) };
    if core_ptr.is_null() {
        return Err(OverlayError::OpenVrInit {
            code: factory_err,
            message: "IVRClientCore_003 の取得に失敗しました".to_string(),
        });
    }

    // SAFETY: `core_ptr` の先頭ワードは `VrClientCoreVtable` へのポインタである。
    let vtable_ptr = unsafe { *core_ptr.cast::<*const VrClientCoreVtable>() };
    if vtable_ptr.is_null() {
        return Err(OverlayError::OpenVrInit {
            code: -1,
            message: "IVRClientCore vtable が null です".to_string(),
        });
    }
    // SAFETY: SteamVR が返す静的な C++ vtable を参照する。
    let (init_fn, cleanup_fn, get_iface_fn) = unsafe {
        let vt = &*vtable_ptr;
        (vt.init, vt.cleanup, vt.get_generic_interface)
    };

    // SAFETY: Overlay アプリケーション種別で SteamVR クライアントコアを初期化する。
    let init_err = unsafe { init_fn(core_ptr, VR_APPLICATION_OVERLAY, std::ptr::null()) };
    if init_err != 0 {
        return Err(OverlayError::OpenVrInit {
            code: init_err,
            message: describe_init_error(init_err),
        });
    }

    let resolver = |name: &str| -> Result<*const *const c_void, i32> {
        let Ok(c_name) = CString::new(name) else {
            return Err(-1);
        };
        let mut err = 0_i32;
        // SAFETY: `IVRClientCore::Init` 成功後に FnTable を取得する。
        let ptr = unsafe { get_iface_fn(core_ptr, c_name.as_ptr(), &mut err) };
        if err != 0 || ptr.is_null() {
            Err(err)
        } else {
            Ok(ptr.cast::<*const c_void>())
        }
    };

    let result = resolve_system_and_overlay(&resolver);
    let (system, overlay, ver_label) = match result {
        Ok(ok) => ok,
        Err(err) => {
            // SAFETY: 初期化済みコアをクリーンアップしてからエラーを返す。
            unsafe { cleanup_fn(core_ptr) };
            return Err(err);
        }
    };

    Ok(OpenVrSession {
        label: format!("OpenVR (vrclient, {ver_label})"),
        transport: RuntimeTransport::VrClientCore {
            _lib: lib,
            core_ptr,
            cleanup_fn,
        },
        system,
        overlay,
        overlay_handle: INVALID_OVERLAY_HANDLE,
    })
}

fn resolve_system_and_overlay<F>(
    resolver: &F,
) -> Result<(SystemApi, OverlayApi, String), OverlayError>
where
    F: Fn(&str) -> Result<*const *const c_void, i32>,
{
    let (sys_api, sys_ver) = resolve_system_api(resolver)?;
    let (ov_api, ov_ver) = resolve_overlay_api(resolver)?;
    Ok((sys_api, ov_api, format!("{sys_ver}/{ov_ver}")))
}

fn resolve_system_api<F>(resolver: &F) -> Result<(SystemApi, &'static str), OverlayError>
where
    F: Fn(&str) -> Result<*const *const c_void, i32>,
{
    let mut last_code = -1;
    for slots in [SYSTEM_SLOTS_026, SYSTEM_SLOTS_022] {
        match resolver(slots.version) {
            Ok(table) => {
                // SAFETY: 要求バージョンと一致する検証済みスロット番号から関数ポインタを読む。
                let api = unsafe {
                    let get_poses = load_fn_slot::<GetDeviceToAbsoluteTrackingPoseFn>(
                        table,
                        slots.get_device_to_absolute_tracking_pose,
                    )?;
                    let get_controller_index =
                        load_fn_slot::<GetTrackedDeviceIndexForControllerRoleFn>(
                            table,
                            slots.get_tracked_device_index_for_controller_role,
                        )?;
                    let trigger_haptic =
                        load_fn_slot::<TriggerHapticPulseFn>(table, slots.trigger_haptic_pulse)?;
                    SystemApi {
                        get_poses,
                        get_controller_index,
                        trigger_haptic,
                    }
                };
                return Ok((api, slots.version));
            }
            Err(code) => last_code = code,
        }
    }
    Err(OverlayError::OpenVrInit {
        code: last_code,
        message: "IVRSystem FnTable の取得に失敗しました".to_string(),
    })
}

fn resolve_overlay_api<F>(resolver: &F) -> Result<(OverlayApi, &'static str), OverlayError>
where
    F: Fn(&str) -> Result<*const *const c_void, i32>,
{
    let mut last_code = -1;
    for slots in [OVERLAY_SLOTS_028, OVERLAY_SLOTS_027] {
        match resolver(slots.version) {
            Ok(table) => {
                // SAFETY: 要求バージョンと一致する検証済みスロット番号から関数ポインタを読む。
                let api = unsafe {
                    let find_overlay = load_fn_slot::<FindOverlayFn>(table, slots.find_overlay)?;
                    let create_overlay =
                        load_fn_slot::<CreateOverlayFn>(table, slots.create_overlay)?;
                    let destroy_overlay =
                        load_fn_slot::<DestroyOverlayFn>(table, slots.destroy_overlay)?;
                    let set_alpha =
                        load_fn_slot::<SetOverlayAlphaFn>(table, slots.set_overlay_alpha)?;
                    let set_sort_order =
                        load_fn_slot::<SetOverlaySortOrderFn>(table, slots.set_overlay_sort_order)?;
                    let set_width = load_fn_slot::<SetOverlayWidthInMetersFn>(
                        table,
                        slots.set_overlay_width_in_meters,
                    )?;
                    let set_transform_relative =
                        load_fn_slot::<SetOverlayTransformTrackedDeviceRelativeFn>(
                            table,
                            slots.set_overlay_transform_tracked_device_relative,
                        )?;
                    let show = load_fn_slot::<ShowOverlayFn>(table, slots.show_overlay)?;
                    let hide = load_fn_slot::<HideOverlayFn>(table, slots.hide_overlay)?;
                    let set_raw = load_fn_slot::<SetOverlayRawFn>(table, slots.set_overlay_raw)?;
                    OverlayApi {
                        find_overlay,
                        create_overlay,
                        destroy_overlay,
                        set_alpha,
                        set_sort_order,
                        set_width,
                        set_transform_relative,
                        show,
                        hide,
                        set_raw,
                    }
                };
                return Ok((api, slots.version));
            }
            Err(code) => last_code = code,
        }
    }
    Err(OverlayError::OpenVrInit {
        code: last_code,
        message: "IVROverlay FnTable の取得に失敗しました".to_string(),
    })
}

/// FnTable 配列の指定スロットから非 NULL 関数ポインタを読み出す。
///
/// # Safety
/// `table` は要求した OpenVR インタフェースバージョンと一致する有効な FnTable であること。
unsafe fn load_fn_slot<T: Copy>(
    table: *const *const c_void,
    slot: usize,
) -> Result<T, OverlayError> {
    // SAFETY: 呼び出し元が FnTable のバージョンと長さを保証している。
    let raw = unsafe { *table.add(slot) };
    if raw.is_null() {
        return Err(OverlayError::OpenVrInit {
            code: -1,
            message: format!("FnTable スロット {slot} が NULL です"),
        });
    }
    // SAFETY: `T` は当該スロットの C ABI 関数ポインタ型でありポインタサイズと一致する。
    Ok(unsafe { std::mem::transmute_copy(&raw) })
}

fn openvr_api_candidates(dll_override: Option<&str>) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if let Some(p) = dll_override {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            list.push(PathBuf::from(trimmed));
        }
    }
    if let Ok(env_path) = std::env::var("OPENVR_API_PATH")
        && !env_path.trim().is_empty()
    {
        list.push(PathBuf::from(env_path.trim()));
    }

    #[cfg(target_os = "windows")]
    let lib_name = "openvr_api.dll";
    #[cfg(not(target_os = "windows"))]
    let lib_name = "libopenvr_api.so";

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join(lib_name);
        if beside.is_file() {
            list.push(beside);
        }
    }
    list.push(PathBuf::from(lib_name));
    list
}

#[derive(Debug, Deserialize)]
struct OpenVrPathsFile {
    #[serde(default)]
    runtime: Vec<String>,
}

fn vrclient_candidates() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    if let Some(vrpath_file) = openvr_paths_registry_file()
        && let Ok(raw) = fs::read_to_string(vrpath_file)
        && let Ok(parsed) = serde_json::from_str::<OpenVrPathsFile>(&raw)
    {
        for dir in parsed.runtime {
            if !dir.trim().is_empty() {
                roots.push(PathBuf::from(dir));
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        for fallback in [
            r"C:\Program Files (x86)\Steam\steamapps\common\SteamVR",
            r"C:\Program Files\Steam\steamapps\common\SteamVR",
            r"D:\SteamLibrary\steamapps\common\SteamVR",
            r"E:\SteamLibrary\steamapps\common\SteamVR",
        ] {
            let p = PathBuf::from(fallback);
            if !roots.contains(&p) {
                roots.push(p);
            }
        }
        roots
            .into_iter()
            .map(|r| r.join("bin").join("win64").join("vrclient_x64.dll"))
            .collect()
    }

    #[cfg(not(target_os = "windows"))]
    {
        roots
            .into_iter()
            .map(|r| r.join("bin").join("linux64").join("vrclient.so"))
            .collect()
    }
}

fn openvr_paths_registry_file() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let local = std::env::var("LOCALAPPDATA").ok()?;
        Some(
            PathBuf::from(local)
                .join("openvr")
                .join("openvrpaths.vrpath"),
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let home = std::env::var("HOME").ok()?;
        Some(
            PathBuf::from(home)
                .join(".config")
                .join("openvr")
                .join("openvrpaths.vrpath"),
        )
    }
}

fn describe_init_error(code: i32) -> String {
    match code {
        108 => "HMD が見つかりません（SteamVR 未接続）".to_string(),
        110 => "SteamVR ランタイムが起動していません".to_string(),
        126 => "SteamVR サーバーへの接続待機中です".to_string(),
        301 => "SteamVR が初期化中です".to_string(),
        _ => format!("OpenVR 初期化エラー ({code})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openvr_abi_struct_sizes_match_c_spec() {
        assert_eq!(std::mem::size_of::<HmdMatrix34>(), 48);
        assert_eq!(std::mem::size_of::<HmdVector3>(), 12);
        assert_eq!(std::mem::size_of::<TrackedDevicePose>(), 80);
    }
}
