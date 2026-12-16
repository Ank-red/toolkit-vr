//! `libloading` による SteamVR / OpenVR C-API 動的ロードバックエンド。
//!
//! すべての `unsafe` FFI 呼び出しを本モジュール内に隔離する。
//! `openvr_api.dll` が見つからない場合でも、SteamVR が標準インストールする
//! `vrclient_x64.dll`（`openvrpaths.vrpath` から自動検出）を直接ロードして動作する。

#[cfg(not(target_pointer_width = "64"))]
compile_error!("toolkit-vr OpenVR FFI requires a 64-bit target");

use std::ffi::{CString, c_char, c_void};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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

/// `VROverlayInputMethod::VROverlayInputMethod_None`（レーザーマウス入力を受け付けない）。
const VR_OVERLAY_INPUT_METHOD_NONE: i32 = 0;

/// `VROverlayFlags::VROverlayFlags_SortWithNonSceneOverlays` (`1 << 14 = 16384`)。
///
/// シーンアプリ側のオーバーレイであっても非シーンオーバーレイ群と同一のソート対象に含め、
/// `SetOverlaySortOrder` による手前描画制御を確実に機能させる。
pub const VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS: u32 = 1 << 14;

/// `VROverlayFlags::VROverlayFlags_HideLaserIntersection` (`1 << 19 = 524288`)。
///
/// コントローラレーザーの交点ドット表示を抑止し、手首パネル上のレーザー干渉を防ぐ。
pub const VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION: u32 = 1 << 19;

/// 外部手首オーバーレイ自動検知の既知キー表 `(key, display_name)`。
///
/// 手首パネルを持たないダッシュボード／デスクトップ系（OVR Advanced Settings・Desktop+ 等）は
/// 自動退避の誤発動を防ぐため対象外とし、手首装着型オーバーレイのみを検知する。
const KNOWN_EXTERNAL_KEYS: &[(&str, &str)] = &[
    ("vrcx.overlay", "VRCX"),
    ("VRCX", "VRCX"),
    ("vrcx-0", "VRCX-0"),
    ("vrcx.wrist", "VRCX"),
    ("VRCX.Wrist", "VRCX"),
    ("VRCX.Overlay", "VRCX"),
    ("xiexe.xsoverlay.wrist", "XSOverlay"),
    ("xiexe.xsoverlay", "XSOverlay"),
    ("xsoverlay.wrist", "XSOverlay"),
    ("XSOverlay", "XSOverlay"),
    ("OVRToolkit.Wrist", "OVR Toolkit"),
    ("OVRToolkit.Dashboard", "OVR Toolkit"),
    ("ovrtoolkit.wrist", "OVR Toolkit"),
    ("OVRToolkit", "OVR Toolkit"),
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

/// OpenVR `VRTextureBounds_t` C-ABI 構造体（UV 範囲）。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct VrTextureBounds {
    u_min: f32,
    v_min: f32,
    u_max: f32,
    v_max: f32,
}

/// OpenVR `TrackedDevicePose_t` C-ABI 構造体。
///
/// C 側が `bool` フィールドへ非 `0/1` ビットを書き込んでも未定義動作（UB）にならないよう
/// `u8` として受け取り、Rust 側で `!= 0` 判定する。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct TrackedDevicePose {
    device_to_absolute_tracking: HmdMatrix34,
    velocity: HmdVector3,
    angular_velocity: HmdVector3,
    tracking_result: i32,
    pose_is_valid: u8,
    device_is_connected: u8,
}

/// OpenVR `VRControllerAxis_t`。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct VrControllerAxis {
    x: f32,
    y: f32,
}

/// OpenVR `VRControllerState_t`（旧来のコントローラ入力）。
///
/// OpenVR SDK は Linux / macOS でこの構造体を 4 バイト境界で詰めて定義しているため合わせる。
#[cfg_attr(not(windows), repr(C, packed(4)))]
#[cfg_attr(windows, repr(C))]
#[derive(Debug, Clone, Copy, Default)]
struct VrControllerState {
    packet_num: u32,
    button_pressed: u64,
    button_touched: u64,
    axis: [VrControllerAxis; 5],
}

/// `k_EButton_SteamVR_Trigger`（`k_EButton_Axis1`）のボタン番号。
const BUTTON_STEAMVR_TRIGGER: u32 = 33;
/// トリガーのアナログ値が入る `rAxis` の添字（`k_EButton_Axis1`）。
const TRIGGER_AXIS_INDEX: usize = 1;

/// コントローラ入力状態からトリガーの押し込み量 (0.0..=1.0) を求める。
fn trigger_value_from_state(state: &VrControllerState) -> f32 {
    let axis = state.axis;
    let analog = axis[TRIGGER_AXIS_INDEX].x;
    let analog = if analog.is_finite() {
        analog.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let pressed = state.button_pressed;
    if pressed & (1_u64 << BUTTON_STEAMVR_TRIGGER) != 0 {
        1.0
    } else {
        analog
    }
}

/// OpenVR `RenderModel_ControllerMode_State_t`。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct RenderModelControllerModeState {
    scroll_wheel_visible: u8,
}

/// OpenVR `RenderModel_ComponentState_t`。
///
/// Linux / macOS の OpenVR SDK は 4 バイト境界で詰めて定義しているため合わせる
/// （全フィールドが 4 バイト境界のため Windows でも同じ配置になる）。
#[repr(C, packed(4))]
#[derive(Debug, Clone, Copy, Default)]
struct RenderModelComponentState {
    tracking_to_component_render_model: HmdMatrix34,
    tracking_to_component_local: HmdMatrix34,
    properties: u32,
}

/// OpenVR `Texture_t`。
#[cfg_attr(not(windows), allow(dead_code))]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct VrTexture {
    handle: *mut c_void,
    texture_type: i32,
    color_space: i32,
}

/// `ETextureType::TextureType_DirectX`
#[cfg_attr(not(windows), allow(dead_code))]
const TEXTURE_TYPE_DIRECTX: i32 = 0;
/// `EColorSpace::ColorSpace_Auto`（8 bit 色はガンマ空間として扱われる）
#[cfg_attr(not(windows), allow(dead_code))]
const COLOR_SPACE_AUTO: i32 = 0;

/// `ETrackedDeviceProperty::Prop_RenderModelName_String`
const PROP_RENDER_MODEL_NAME_STRING: i32 = 1003;
/// コントローラ先端部品名 (`k_pch_Controller_Component_Tip`)。
const COMPONENT_TIP: &std::ffi::CStr = c"tip";
/// 描画モデル名の最大長（終端 NUL を含む）。
const RENDER_MODEL_NAME_BUF: usize = 256;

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
/// C++ の `bool` 戻り値は 1 バイトとして受け取り、Rust 側で `!= 0` 判定する。
type GetControllerStateFn = unsafe extern "system" fn(
    un_controller_device_index: u32,
    p_controller_state: *mut VrControllerState,
    un_controller_state_size: u32,
) -> u8;
type TriggerHapticPulseFn = unsafe extern "system" fn(
    un_controller_device_index: u32,
    un_axis_id: u32,
    us_duration_micro_sec: u16,
);
type GetStringTrackedDevicePropertyFn = unsafe extern "system" fn(
    un_device_index: u32,
    prop: i32,
    pch_value: *mut c_char,
    un_buffer_size: u32,
    p_error: *mut i32,
) -> u32;
/// C++ の `bool` 戻り値は 1 バイトとして受け取り、Rust 側で `!= 0` 判定する。
type GetComponentStateFn = unsafe extern "system" fn(
    pch_render_model_name: *const c_char,
    pch_component_name: *const c_char,
    p_controller_state: *const VrControllerState,
    p_state: *const RenderModelControllerModeState,
    p_component_state: *mut RenderModelComponentState,
) -> u8;

type FindOverlayFn =
    unsafe extern "system" fn(pch_overlay_key: *const c_char, p_overlay_handle: *mut u64) -> i32;
type CreateOverlayFn = unsafe extern "system" fn(
    pch_overlay_key: *const c_char,
    pch_overlay_name: *const c_char,
    p_overlay_handle: *mut u64,
) -> i32;
type DestroyOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
type SetOverlayFlagFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, e_overlay_flag: i32, b_enabled: u8) -> i32;
type SetOverlayAlphaFn = unsafe extern "system" fn(ul_overlay_handle: u64, f_alpha: f32) -> i32;
type SetOverlaySortOrderFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, un_sort_order: u32) -> i32;
type SetOverlayWidthInMetersFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, f_width_in_meters: f32) -> i32;
type SetOverlayTextureBoundsFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    p_overlay_texture_bounds: *const VrTextureBounds,
) -> i32;
type SetOverlayTransformTrackedDeviceRelativeFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    un_tracked_device: u32,
    p_tracked_device_to_overlay_transform: *const HmdMatrix34,
) -> i32;
type ShowOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
type HideOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
type SetOverlayInputMethodFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, e_input_method: i32) -> i32;
type SetOverlayTextureFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, p_texture: *const VrTexture) -> i32;
type ClearOverlayTextureFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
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
    get_string_tracked_device_property: usize,
    get_controller_state: usize,
    trigger_haptic_pulse: usize,
}

#[derive(Debug, Clone, Copy)]
struct OverlaySlots {
    version: &'static str,
    find_overlay: usize,
    create_overlay: usize,
    destroy_overlay: usize,
    set_overlay_flag: usize,
    set_overlay_alpha: usize,
    set_overlay_sort_order: usize,
    set_overlay_width_in_meters: usize,
    set_overlay_texture_bounds: usize,
    set_overlay_transform_tracked_device_relative: usize,
    show_overlay: usize,
    hide_overlay: usize,
    set_overlay_input_method: usize,
    set_overlay_texture: usize,
    clear_overlay_texture: usize,
    set_overlay_raw: usize,
}

/// OpenVR `IVRSystem_026`（SteamVR 2.x 現行）の `VR_IVRSystem_FnTable` スロット番号。
///
/// OpenVR C-API (`openvr_capi.h`) のメソッド宣言順に基づく 0 始まりの関数ポインタ添字:
/// - 12: `GetDeviceToAbsoluteTrackingPose`
/// - 18: `GetTrackedDeviceIndexForControllerRole`
/// - 28: `GetStringTrackedDeviceProperty`
/// - 37: `GetControllerState`
/// - 39: `TriggerHapticPulse`
const SYSTEM_SLOTS_026: SystemSlots = SystemSlots {
    version: "FnTable:IVRSystem_026",
    get_device_to_absolute_tracking_pose: 12,
    get_tracked_device_index_for_controller_role: 18,
    get_string_tracked_device_property: 28,
    get_controller_state: 37,
    trigger_haptic_pulse: 39,
};

/// OpenVR `IVRSystem_022`（旧 SteamVR フォールバック）の `VR_IVRSystem_FnTable` スロット番号。
///
/// OpenVR C-API (`openvr_capi.h`) のメソッド宣言順に基づく 0 始まりの関数ポインタ添字:
/// - 11: `GetDeviceToAbsoluteTrackingPose`
/// - 17: `GetTrackedDeviceIndexForControllerRole`
/// - 27: `GetStringTrackedDeviceProperty`
/// - 33: `GetControllerState`
/// - 35: `TriggerHapticPulse`
const SYSTEM_SLOTS_022: SystemSlots = SystemSlots {
    version: "FnTable:IVRSystem_022",
    get_device_to_absolute_tracking_pose: 11,
    get_tracked_device_index_for_controller_role: 17,
    get_string_tracked_device_property: 27,
    get_controller_state: 33,
    trigger_haptic_pulse: 35,
};

/// OpenVR `IVROverlay_028`（SteamVR 2.5+ 現行）の `VR_IVROverlay_FnTable` スロット番号。
///
/// OpenVR C-API (`openvr_capi.h`) のメソッド宣言順に基づく 0 始まりの関数ポインタ添字:
/// -  0: `FindOverlay`
/// -  1: `CreateOverlay`
/// -  3: `DestroyOverlay`（`027` からの +1 シフト）
/// - 11: `SetOverlayFlag`
/// - 16: `SetOverlayAlpha`
/// - 20: `SetOverlaySortOrder`
/// - 22: `SetOverlayWidthInMeters`
/// - 30: `SetOverlayTextureBounds`
/// - 35: `SetOverlayTransformTrackedDeviceRelative`
/// - 43: `ShowOverlay`（`027` からの +2 シフト）
/// - 44: `HideOverlay`
/// - 50: `SetOverlayInputMethod`
/// - 60: `SetOverlayTexture`
/// - 61: `ClearOverlayTexture`
/// - 62: `SetOverlayRaw`
const OVERLAY_SLOTS_028: OverlaySlots = OverlaySlots {
    version: "FnTable:IVROverlay_028",
    find_overlay: 0,
    create_overlay: 1,
    destroy_overlay: 3,
    set_overlay_flag: 11,
    set_overlay_alpha: 16,
    set_overlay_sort_order: 20,
    set_overlay_width_in_meters: 22,
    set_overlay_texture_bounds: 30,
    set_overlay_transform_tracked_device_relative: 35,
    show_overlay: 43,
    hide_overlay: 44,
    set_overlay_input_method: 50,
    set_overlay_texture: 60,
    clear_overlay_texture: 61,
    set_overlay_raw: 62,
};

/// OpenVR `IVROverlay_027`（SteamVR 2.0〜2.4 フォールバック）の `VR_IVROverlay_FnTable` スロット番号。
///
/// OpenVR C-API (`openvr_capi.h`) のメソッド宣言順に基づく 0 始まりの関数ポインタ添字:
/// -  0: `FindOverlay`
/// -  1: `CreateOverlay`
/// -  2: `DestroyOverlay`
/// - 10: `SetOverlayFlag`
/// - 15: `SetOverlayAlpha`
/// - 19: `SetOverlaySortOrder`
/// - 21: `SetOverlayWidthInMeters`
/// - 29: `SetOverlayTextureBounds`
/// - 34: `SetOverlayTransformTrackedDeviceRelative`
/// - 41: `ShowOverlay`
/// - 42: `HideOverlay`
/// - 48: `SetOverlayInputMethod`
/// - 58: `SetOverlayTexture`
/// - 59: `ClearOverlayTexture`
/// - 60: `SetOverlayRaw`
const OVERLAY_SLOTS_027: OverlaySlots = OverlaySlots {
    version: "FnTable:IVROverlay_027",
    find_overlay: 0,
    create_overlay: 1,
    destroy_overlay: 2,
    set_overlay_flag: 10,
    set_overlay_alpha: 15,
    set_overlay_sort_order: 19,
    set_overlay_width_in_meters: 21,
    set_overlay_texture_bounds: 29,
    set_overlay_transform_tracked_device_relative: 34,
    show_overlay: 41,
    hide_overlay: 42,
    set_overlay_input_method: 48,
    set_overlay_texture: 58,
    clear_overlay_texture: 59,
    set_overlay_raw: 60,
};

/// OpenVR `IVRRenderModels_006` の FnTable バージョン名。
const RENDER_MODELS_VERSION: &str = "FnTable:IVRRenderModels_006";
/// `IVRRenderModels_006` の `GetComponentState` スロット番号（`openvr_capi.h` の宣言順で 14）。
const RENDER_MODELS_GET_COMPONENT_STATE_SLOT: usize = 14;

struct SystemApi {
    get_poses: GetDeviceToAbsoluteTrackingPoseFn,
    get_controller_index: GetTrackedDeviceIndexForControllerRoleFn,
    get_string_property: GetStringTrackedDevicePropertyFn,
    get_controller_state: GetControllerStateFn,
    trigger_haptic: TriggerHapticPulseFn,
}

/// コントローラ先端部品の姿勢取得に使う `IVRRenderModels` の関数群。
struct RenderModelsApi {
    get_component_state: GetComponentStateFn,
}

struct OverlayApi {
    find_overlay: FindOverlayFn,
    create_overlay: CreateOverlayFn,
    destroy_overlay: DestroyOverlayFn,
    set_flag: SetOverlayFlagFn,
    set_alpha: SetOverlayAlphaFn,
    set_sort_order: SetOverlaySortOrderFn,
    set_width: SetOverlayWidthInMetersFn,
    set_texture_bounds: SetOverlayTextureBoundsFn,
    set_transform_relative: SetOverlayTransformTrackedDeviceRelativeFn,
    show: ShowOverlayFn,
    hide: HideOverlayFn,
    set_input_method: SetOverlayInputMethodFn,
    #[cfg_attr(not(windows), allow(dead_code))]
    set_texture: SetOverlayTextureFn,
    #[cfg_attr(not(windows), allow(dead_code))]
    clear_texture: ClearOverlayTextureFn,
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

/// プロセス内で同時に 1 つの OpenVR セッションのみ稼働を許可する排他フラグ。
///
/// OpenVR の `VR_InitInternal` / `VR_ShutdownInternal` はプロセスグローバルな単一状態を共有するため、
/// 2 重初期化および解放競合による Use-After-Free を RAII ガードで遮断する。
static OPENVR_SESSION_ACTIVE: AtomicBool = AtomicBool::new(false);

/// OpenVR セッションのプロセスグローバル排他ロックを保持する RAII ガード。
#[derive(Debug)]
struct SessionActiveGuard;

impl SessionActiveGuard {
    fn acquire() -> Result<Self, OverlayError> {
        OPENVR_SESSION_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| OverlayError::OpenVrInit {
                code: -1,
                message:
                    "同一プロセス内で既に OpenVR セッションが稼働中です（二重初期化を拒否しました）"
                        .to_string(),
            })
    }
}

impl Drop for SessionActiveGuard {
    fn drop(&mut self) {
        OPENVR_SESSION_ACTIVE.store(false, Ordering::Release);
    }
}

/// コントローラ先端部品の相対姿勢を取り直す間隔（描画モデルの読み込み遅れや差し替えに追従する）。
const TIP_REFRESH_INTERVAL: Duration = Duration::from_secs(3);

/// デバイス 1 台分のコントローラ先端部品の相対姿勢キャッシュ。
#[derive(Debug, Clone, Copy, Default)]
struct TipCacheEntry {
    /// デバイス基準の先端部品姿勢（取得できなかった場合は `None`）
    local: Option<Mat34>,
    /// 最後に取得を試みた時刻
    checked_at: Option<Instant>,
}

/// パネル画像を GPU テクスチャで渡すための状態。
///
/// Windows では D3D11 テクスチャを `SetOverlayTexture` へ渡し、使えない環境や
/// ランタイムが受け付けない場合は `SetOverlayRaw` へ切り替える。
#[derive(Default)]
struct PanelTextureState {
    #[cfg(windows)]
    textures: Option<super::d3d11::D3d11PanelTextures>,
    /// GPU テクスチャ経路を使わない（初期化や受け渡しに失敗した）
    #[cfg_attr(not(windows), allow(dead_code))]
    disabled: bool,
}

struct OpenVrSession {
    label: String,
    transport: RuntimeTransport,
    system: SystemApi,
    overlay: OverlayApi,
    render_models: Option<RenderModelsApi>,
    overlay_handle: u64,
    cursor_handle: u64,
    cursor_shown: bool,
    info_handle: u64,
    info_shown: bool,
    /// デバイス番号ごとのコントローラ先端部品の相対姿勢キャッシュ
    tip_cache: [TipCacheEntry; MAX_TRACKED_DEVICES],
    /// パネル画像を GPU テクスチャで渡すための状態
    panel_texture: PanelTextureState,
    // 重要: 最後に宣言することで `Drop::drop` による終了処理と `transport`（DLL 解放）が
    // 完了した後に排他フラグを解放する。
    _active_guard: SessionActiveGuard,
}

// SAFETY: `OpenVrSession` は単一の専用ワーカースレッドからのみ排他利用される。
unsafe impl Send for OpenVrSession {}

impl Drop for OpenVrSession {
    fn drop(&mut self) {
        if self.info_handle != INVALID_OVERLAY_HANDLE {
            // SAFETY: 有効なセッションとハンドルに対して破棄を呼ぶ。
            let _ = unsafe { (self.overlay.destroy_overlay)(self.info_handle) };
            self.info_handle = INVALID_OVERLAY_HANDLE;
        }
        if self.cursor_handle != INVALID_OVERLAY_HANDLE {
            // SAFETY: 有効なセッションとハンドルに対して破棄を呼ぶ。
            let _ = unsafe { (self.overlay.destroy_overlay)(self.cursor_handle) };
            self.cursor_handle = INVALID_OVERLAY_HANDLE;
        }
        if self.overlay_handle != INVALID_OVERLAY_HANDLE {
            // SAFETY: オーバーレイ破棄前に GPU テクスチャ参照を明示解除し、続いてハンドルを破棄する。
            let _ = unsafe { (self.overlay.clear_texture)(self.overlay_handle) };
            let _ = unsafe { (self.overlay.destroy_overlay)(self.overlay_handle) };
            self.overlay_handle = INVALID_OVERLAY_HANDLE;
        }
        // オーバーレイ参照を解除したあと、ランタイム終了前にパネル用の GPU テクスチャを解放する
        self.panel_texture = PanelTextureState::default();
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

        // 自前の光線判定で操作するオーバーレイとして OVR Toolkit / XSOverlay のレーザーフォーカスと
        // 干渉しないよう入力方式を None とし、明示的な UV 範囲 (0..1, 0..1) を初期設定する。
        let bounds = VrTextureBounds {
            u_min: 0.0,
            v_min: 0.0,
            u_max: 1.0,
            v_max: 1.0,
        };
        // SAFETY: 作成したばかりの有効なハンドルに対し入力方式を設定する。
        let input_code =
            unsafe { (sess.overlay.set_input_method)(handle, VR_OVERLAY_INPUT_METHOD_NONE) };
        check_overlay_err("SetOverlayInputMethod", input_code)?;
        // SAFETY: 作成したばかりの有効なハンドルに対し `VrTextureBounds` 参照を渡す。
        let bounds_code = unsafe { (sess.overlay.set_texture_bounds)(handle, &bounds) };
        check_overlay_err("SetOverlayTextureBounds", bounds_code)?;
        // ALVR / Virtual Desktop / OpenComposite 等の互換ランタイムで未実装なフラグがあっても
        // セッション切断ループに陥らないようベストエフォートで適用する。
        apply_default_overlay_flags(sess);
        Ok(())
    }

    fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError> {
        let Some(sess) = self.session.as_mut() else {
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
        let left_trigger = left_controller_index.map_or(0.0, |i| read_trigger_value(sess, i));
        let right_trigger = right_controller_index.map_or(0.0, |i| read_trigger_value(sess, i));
        let now = Instant::now();
        let left_pointer_pose = left_controller_index
            .zip(left_pose)
            .and_then(|(i, pose)| pointer_pose_from_tip(sess, i, &pose, now));
        let right_pointer_pose = right_controller_index
            .zip(right_pose)
            .and_then(|(i, pose)| pointer_pose_from_tip(sess, i, &pose, now));

        Ok(TrackingSnapshot {
            hmd,
            left_controller_index,
            right_controller_index,
            left_pose,
            right_pose,
            left_trigger,
            right_trigger,
            left_pointer_pose,
            right_pointer_pose,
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

    fn set_overlay_input_method_none(&mut self) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        if sess.overlay_handle == INVALID_OVERLAY_HANDLE {
            return Ok(());
        }
        // SAFETY: 有効なオーバーレイハンドルと `VROverlayInputMethod_None` を渡す。
        let code = unsafe {
            (sess.overlay.set_input_method)(sess.overlay_handle, VR_OVERLAY_INPUT_METHOD_NONE)
        };
        check_overlay_err("SetOverlayInputMethod", code)
    }

    fn set_overlay_texture_bounds(
        &mut self,
        u_min: f32,
        v_min: f32,
        u_max: f32,
        v_max: f32,
    ) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        if sess.overlay_handle == INVALID_OVERLAY_HANDLE {
            return Ok(());
        }
        let bounds = VrTextureBounds {
            u_min,
            v_min,
            u_max,
            v_max,
        };
        // SAFETY: 有効なオーバーレイハンドルと `VrTextureBounds` 参照を渡す。
        let code = unsafe { (sess.overlay.set_texture_bounds)(sess.overlay_handle, &bounds) };
        check_overlay_err("SetOverlayTextureBounds", code)
    }

    fn set_overlay_flag(&mut self, flag: i32, enabled: bool) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        apply_overlay_flag_best_effort(sess.overlay.set_flag, sess.overlay_handle, flag, enabled);
        Ok(())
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
        let Some(sess) = self.session.as_mut() else {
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
        #[cfg(windows)]
        if upload_via_gpu_texture(sess, width, height, rgba) {
            return Ok(());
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

    fn ensure_cursor_overlay(&mut self, key: &str, name: &str) -> Result<bool, OverlayError> {
        let Some(sess) = self.session.as_mut() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        ensure_aux_overlay(sess, AuxOverlay::Cursor, key, name)
    }

    fn set_cursor_appearance(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        width_m: f32,
        sort_order: u32,
    ) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        set_aux_appearance(
            sess,
            sess.cursor_handle,
            width,
            height,
            rgba,
            width_m,
            sort_order,
        )
    }

    fn set_cursor_pose(
        &mut self,
        device_index: u32,
        transform: Option<&Mat34>,
    ) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_mut() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        set_aux_pose(sess, AuxOverlay::Cursor, device_index, transform)
    }

    fn ensure_info_overlay(&mut self, key: &str, name: &str) -> Result<bool, OverlayError> {
        let Some(sess) = self.session.as_mut() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        ensure_aux_overlay(sess, AuxOverlay::Info, key, name)
    }

    fn set_info_appearance(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        width_m: f32,
        sort_order: u32,
    ) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_ref() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        set_aux_appearance(
            sess,
            sess.info_handle,
            width,
            height,
            rgba,
            width_m,
            sort_order,
        )
    }

    fn set_info_pose(
        &mut self,
        device_index: u32,
        transform: Option<&Mat34>,
    ) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_mut() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        set_aux_pose(sess, AuxOverlay::Info, device_index, transform)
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

/// パネル以外に重ねて表示する補助オーバーレイの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuxOverlay {
    /// カーソル
    Cursor,
    /// 視界固定時の情報欄
    Info,
}

impl AuxOverlay {
    /// セッションが保持する `(ハンドル, 表示中か)` への可変参照を返す。
    fn slots(self, sess: &mut OpenVrSession) -> (&mut u64, &mut bool) {
        match self {
            Self::Cursor => (&mut sess.cursor_handle, &mut sess.cursor_shown),
            Self::Info => (&mut sess.info_handle, &mut sess.info_shown),
        }
    }
}

/// 補助オーバーレイを作成する（既に存在する場合は再利用）。
fn ensure_aux_overlay(
    sess: &mut OpenVrSession,
    kind: AuxOverlay,
    key: &str,
    name: &str,
) -> Result<bool, OverlayError> {
    if *kind.slots(sess).0 != INVALID_OVERLAY_HANDLE {
        return Ok(true);
    }
    let key_c = to_cstring(key)?;
    let name_c = to_cstring(name)?;
    let mut handle = INVALID_OVERLAY_HANDLE;
    // SAFETY: NUL 終端文字列と有効な出力ポインタを渡す。
    let code =
        unsafe { (sess.overlay.create_overlay)(key_c.as_ptr(), name_c.as_ptr(), &mut handle) };
    if code != 0 {
        return Err(OverlayError::OpenVrOverlay {
            op: "CreateOverlay",
            code,
        });
    }
    {
        let (slot_handle, slot_shown) = kind.slots(sess);
        *slot_handle = handle;
        *slot_shown = false;
    }
    // SAFETY: 作成したばかりの有効なハンドルに対し入力方式を設定する。
    let input_code =
        unsafe { (sess.overlay.set_input_method)(handle, VR_OVERLAY_INPUT_METHOD_NONE) };
    check_overlay_err("SetOverlayInputMethod", input_code)?;
    apply_default_overlay_flags_with(sess.overlay.set_flag, handle);
    Ok(true)
}

/// 補助オーバーレイの画像・横幅・描画優先度を設定する。ハンドルが無効な場合は何もしない。
fn set_aux_appearance(
    sess: &OpenVrSession,
    handle: u64,
    width: u32,
    height: u32,
    rgba: &[u8],
    width_m: f32,
    sort_order: u32,
) -> Result<(), OverlayError> {
    if handle == INVALID_OVERLAY_HANDLE {
        return Ok(());
    }
    let expected_len = (width as usize) * (height as usize) * 4;
    if rgba.len() != expected_len {
        return Err(OverlayError::Render(
            "RGBA バッファ長が寸法と一致しません".into(),
        ));
    }
    // SAFETY: 有効なオーバーレイハンドルと幅を渡す。
    let width_code = unsafe { (sess.overlay.set_width)(handle, width_m) };
    check_overlay_err("SetOverlayWidthInMeters", width_code)?;
    // SAFETY: 有効なオーバーレイハンドルと優先度を渡す。
    let sort_code = unsafe { (sess.overlay.set_sort_order)(handle, sort_order) };
    check_overlay_err("SetOverlaySortOrder", sort_code)?;
    // SAFETY: `rgba` は `width * height * 4` バイトの連続メモリであり同期的に読み取られる。
    let code =
        unsafe { (sess.overlay.set_raw)(handle, rgba.as_ptr().cast::<c_void>(), width, height, 4) };
    check_overlay_err("SetOverlayRaw", code)
}

/// 補助オーバーレイを指定デバイスの相対姿勢へ置いて表示する。`None` で非表示にする。
fn set_aux_pose(
    sess: &mut OpenVrSession,
    kind: AuxOverlay,
    device_index: u32,
    transform: Option<&Mat34>,
) -> Result<(), OverlayError> {
    let hide_fn = sess.overlay.hide;
    let show_fn = sess.overlay.show;
    let set_transform_fn = sess.overlay.set_transform_relative;
    let (handle_ref, shown) = kind.slots(sess);
    let handle = *handle_ref;
    if handle == INVALID_OVERLAY_HANDLE {
        return Ok(());
    }
    let Some(transform) = transform else {
        if *shown {
            // SAFETY: 有効なオーバーレイハンドルを非表示にする。
            let code = unsafe { hide_fn(handle) };
            check_overlay_err("HideOverlay", code)?;
            *shown = false;
        }
        return Ok(());
    };
    let mat = HmdMatrix34 { m: transform.m };
    // SAFETY: 有効なオーバーレイハンドルと `HmdMatrix34` 参照を渡す。
    let code = unsafe { set_transform_fn(handle, device_index, &mat) };
    check_overlay_err("SetOverlayTransformTrackedDeviceRelative", code)?;
    if !*shown {
        // SAFETY: 有効なオーバーレイハンドルを表示する。
        let show_code = unsafe { show_fn(handle) };
        check_overlay_err("ShowOverlay", show_code)?;
        *shown = true;
    }
    Ok(())
}

/// 指定コントローラのトリガー押し込み量を読む。取得できない場合は `0.0` を返す。
fn read_trigger_value(sess: &OpenVrSession, device_index: u32) -> f32 {
    let mut state = VrControllerState::default();
    let size = u32::try_from(std::mem::size_of::<VrControllerState>()).unwrap_or(u32::MAX);
    // SAFETY: 有効なデバイス番号・構造体ポインタ・構造体サイズを渡す。
    let ok = unsafe { (sess.system.get_controller_state)(device_index, &mut state, size) };
    if ok == 0 {
        return 0.0;
    }
    trigger_value_from_state(&state)
}

/// パネル画像を D3D11 テクスチャへ書き込み `SetOverlayTexture` で渡す。
///
/// 渡せた場合は `true`。初期化や受け渡しに失敗した場合は以後この経路を使わず `false` を返す
/// （呼び出し元は `SetOverlayRaw` で送る）。
#[cfg(windows)]
fn upload_via_gpu_texture(sess: &mut OpenVrSession, width: u32, height: u32, rgba: &[u8]) -> bool {
    let state = &mut sess.panel_texture;
    if state.disabled {
        return false;
    }
    if state.textures.is_none() {
        match super::d3d11::D3d11PanelTextures::new() {
            Ok(textures) => state.textures = Some(textures),
            Err(e) => {
                eprintln!("[toolkit-vr] GPU テクスチャを使えないため従来方式で表示します: {e}");
                state.disabled = true;
                return false;
            }
        }
    }
    let Some(textures) = state.textures.as_mut() else {
        return false;
    };
    let current_size = textures.size();
    if current_size != (0, 0) && current_size != (width, height) {
        // SAFETY: リサイズで既存 D3D11 テクスチャを解放する前に、OpenVR 側の参照を明示解除する。
        let _ = unsafe { (sess.overlay.clear_texture)(sess.overlay_handle) };
    }
    let texture = match textures.write(width, height, rgba) {
        Ok(texture) => texture,
        Err(e) => {
            eprintln!(
                "[toolkit-vr] GPU テクスチャへの書き込みに失敗したため従来方式で表示します: {e}"
            );
            // SAFETY: D3D11 テクスチャを破棄する前に OpenVR 側の参照を解除する。
            let _ = unsafe { (sess.overlay.clear_texture)(sess.overlay_handle) };
            state.textures = None;
            state.disabled = true;
            return false;
        }
    };
    let vr_texture = VrTexture {
        handle: texture,
        texture_type: TEXTURE_TYPE_DIRECTX,
        color_space: COLOR_SPACE_AUTO,
    };
    // SAFETY: 有効なオーバーレイハンドルと、生存中の D3D11 テクスチャを指す `Texture_t` を渡す。
    let code = unsafe { (sess.overlay.set_texture)(sess.overlay_handle, &vr_texture) };
    if code != 0 {
        eprintln!(
            "[toolkit-vr] SetOverlayTexture がエラーコード {code} を返したため従来方式で表示します"
        );
        // SAFETY: D3D11 テクスチャを破棄する前に OpenVR 側の参照を解除する。
        let _ = unsafe { (sess.overlay.clear_texture)(sess.overlay_handle) };
        state.textures = None;
        state.disabled = true;
        return false;
    }
    true
}

/// コントローラ先端部品（指す位置）のワールド姿勢を求める。取得できない場合は `None`。
fn pointer_pose_from_tip(
    sess: &mut OpenVrSession,
    device_index: u32,
    device_pose: &Mat34,
    now: Instant,
) -> Option<Mat34> {
    let local = controller_tip_local(sess, device_index, now)?;
    let world = device_pose.mul_mat(&local);
    world.is_finite().then_some(world)
}

/// デバイス基準のコントローラ先端部品の姿勢を、キャッシュしつつ取得する。
fn controller_tip_local(
    sess: &mut OpenVrSession,
    device_index: u32,
    now: Instant,
) -> Option<Mat34> {
    let get_component_state = sess.render_models.as_ref()?.get_component_state;
    let get_string_property = sess.system.get_string_property;
    let entry = sess.tip_cache.get_mut(device_index as usize)?;
    if entry
        .checked_at
        .is_some_and(|t| now.duration_since(t) < TIP_REFRESH_INTERVAL)
    {
        return entry.local;
    }
    entry.checked_at = Some(now);
    entry.local = query_tip_local(get_string_property, get_component_state, device_index);
    entry.local
}

fn query_tip_local(
    get_string_property: GetStringTrackedDevicePropertyFn,
    get_component_state: GetComponentStateFn,
    device_index: u32,
) -> Option<Mat34> {
    let mut name_buf = [0 as c_char; RENDER_MODEL_NAME_BUF];
    let mut prop_err = 0_i32;
    // SAFETY: 有効なデバイス番号と、長さを明示したバッファを渡す。
    let len = unsafe {
        get_string_property(
            device_index,
            PROP_RENDER_MODEL_NAME_STRING,
            name_buf.as_mut_ptr(),
            RENDER_MODEL_NAME_BUF as u32,
            &mut prop_err,
        )
    };
    if prop_err != 0 || len <= 1 || len as usize > RENDER_MODEL_NAME_BUF {
        return None;
    }
    // 終端 NUL を保証する
    name_buf[RENDER_MODEL_NAME_BUF - 1] = 0;
    let controller_state = VrControllerState::default();
    let mode_state = RenderModelControllerModeState::default();
    let mut component = RenderModelComponentState::default();
    // SAFETY: NUL 終端済みの描画モデル名・部品名と、有効な構造体ポインタを渡す。
    let ok = unsafe {
        get_component_state(
            name_buf.as_ptr(),
            COMPONENT_TIP.as_ptr(),
            &controller_state,
            &mode_state,
            &mut component,
        )
    };
    if ok == 0 {
        return None;
    }
    let local = component.tracking_to_component_local;
    let mat = Mat34 { m: local.m };
    (mat.is_finite() && has_rotation(&mat)).then_some(mat)
}

/// 回転部分がすべて 0 の（値が入っていない）行列でないことを確かめる。
fn has_rotation(mat: &Mat34) -> bool {
    let sum: f32 = mat
        .m
        .iter()
        .flat_map(|row| row[..3].iter())
        .map(|v| v.abs())
        .sum();
    sum > 0.5
}

fn apply_default_overlay_flags(sess: &OpenVrSession) {
    apply_default_overlay_flags_with(sess.overlay.set_flag, sess.overlay_handle);
}

fn apply_default_overlay_flags_with(set_flag: SetOverlayFlagFn, overlay_handle: u64) {
    for flag in [
        VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS,
        VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION,
    ] {
        if let Ok(flag_i32) = i32::try_from(flag) {
            apply_overlay_flag_best_effort(set_flag, overlay_handle, flag_i32, true);
        }
    }
}

/// `SetOverlayFlag` をベストエフォートで適用する。
///
/// 互換ランタイム（ALVR / Virtual Desktop / OpenComposite 等）では一部フラグが
/// 未実装エラーを返す場合があるため、失敗時はログのみ出してセッションを継続する。
fn apply_overlay_flag_best_effort(
    set_flag: SetOverlayFlagFn,
    overlay_handle: u64,
    flag: i32,
    enabled: bool,
) -> bool {
    if overlay_handle == INVALID_OVERLAY_HANDLE {
        return true;
    }
    // SAFETY: 解決・非 NULL 検証済みの FnTable `SetOverlayFlag` スロットと有効なハンドルを渡す。
    let code = unsafe { set_flag(overlay_handle, flag, u8::from(enabled)) };
    if code != 0 {
        eprintln!(
            "[toolkit-vr] SetOverlayFlag(flag={flag}, enabled={enabled}) がエラーコード {code} を返しましたが、互換ランタイム対応のため継続します"
        );
        return false;
    }
    true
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
    if pose.device_is_connected != 0 && pose.pose_is_valid != 0 {
        Some(Mat34 {
            m: pose.device_to_absolute_tracking.m,
        })
    } else {
        None
    }
}

/// 動的ライブラリロード用に検証済みのパス種別。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ValidatedDllPath {
    /// ディレクトリ区切りを含まない単一ファイル名（例: `openvr_api.dll`）。
    BareFileName(PathBuf),
    /// UNC・相対パスを除外したローカル絶対パス。
    AbsoluteLocalPath(PathBuf),
}

/// Windows 向け `LoadLibraryExW` の安全検索フラグ（CWD 除外・裸のファイル名用）。
#[cfg(target_os = "windows")]
const WIN_LOAD_FLAGS_BARE_NAME: u32 = 0x0000_0200 | 0x0000_0800 | 0x0000_0400; // LOAD_LIBRARY_SEARCH_APPLICATION_DIR | SYSTEM32 | USER_DIRS (0x0E00)

/// Windows 向け `LoadLibraryExW` の安全検索フラグ（絶対パス指定用）。
#[cfg(target_os = "windows")]
const WIN_LOAD_FLAGS_ABSOLUTE_PATH: u32 = 0x0000_0100 | 0x0000_1000; // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | DEFAULT_DIRS (0x1100)

/// パス文字列が UNC パス（`\\server\share`・`//server/share`・`\\?\UNC\`）または
/// 非ローカルの Windows デバイスパスに該当するか判定する。
fn is_unc_or_network_path(raw: &str) -> bool {
    let normalized = raw.replace('/', "\\");
    let upper = normalized.to_ascii_uppercase();
    if upper.starts_with(r"\\?\UNC\") || upper.starts_with(r"\\.\UNC\") {
        return true;
    }
    if let Some(rest) = normalized.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        let is_local_drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\';
        return !is_local_drive;
    }
    normalized.starts_with(r"\\")
}

/// Windows の `fs::canonicalize` が付与する `\\?\C:\...` プレフィックスを通常パス長に限り除去する。
#[cfg(target_os = "windows")]
fn strip_verbatim_drive_prefix(path: PathBuf) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        let is_local_drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\';
        if is_local_drive && rest.len() < 260 {
            return PathBuf::from(rest);
        }
    }
    path
}

/// 動的ライブラリのロード対象パスを検証し、UNC パスおよび相対パスを拒否する。
fn validate_dll_path(path: &Path) -> Result<ValidatedDllPath, OverlayError> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err(OverlayError::RuntimeNotFound(
            "無効な DLL パスが指定されました".to_string(),
        ));
    }

    if is_unc_or_network_path(&raw) {
        return Err(OverlayError::RuntimeNotFound(format!(
            "UNC パスからの DLL ロードは禁止されています: {}",
            path.display()
        )));
    }

    let has_path_syntax = raw.contains(['/', '\\', ':']);
    if !has_path_syntax {
        if raw == "." || raw == ".." {
            return Err(OverlayError::RuntimeNotFound(format!(
                "相対パスからの DLL ロードは禁止されています: {}",
                path.display()
            )));
        }
        return Ok(ValidatedDllPath::BareFileName(path.to_path_buf()));
    }

    if !path.is_absolute() {
        return Err(OverlayError::RuntimeNotFound(format!(
            "相対パスからの DLL ロードは禁止されています: {}",
            path.display()
        )));
    }

    if let Ok(canonical) = fs::canonicalize(path) {
        let canonical_str = canonical.to_string_lossy();
        if is_unc_or_network_path(&canonical_str) {
            return Err(OverlayError::RuntimeNotFound(format!(
                "正規化後パスが UNC に解決されたため DLL ロードを拒否しました: {}",
                path.display()
            )));
        }
        #[cfg(target_os = "windows")]
        let resolved = strip_verbatim_drive_prefix(canonical);
        #[cfg(not(target_os = "windows"))]
        let resolved = canonical;
        return Ok(ValidatedDllPath::AbsoluteLocalPath(resolved));
    }

    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(OverlayError::RuntimeNotFound(format!(
            "未解決の '..' を含む DLL パスは許可されていません: {}",
            path.display()
        )));
    }

    Ok(ValidatedDllPath::AbsoluteLocalPath(path.to_path_buf()))
}

#[cfg(target_os = "windows")]
fn win_load_flags_for(validated: &ValidatedDllPath) -> u32 {
    match validated {
        ValidatedDllPath::BareFileName(_) => WIN_LOAD_FLAGS_BARE_NAME,
        ValidatedDllPath::AbsoluteLocalPath(_) => WIN_LOAD_FLAGS_ABSOLUTE_PATH,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateKind {
    OpenVrApi,
    VrClient,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RuntimeCandidate {
    path: PathBuf,
    kind: CandidateKind,
    require_exists: bool,
}

/// Windows では CWD を検索対象から完全除外した `LoadLibraryExW` フラグのみでロードする。
#[cfg(target_os = "windows")]
unsafe fn load_dynamic_library(path: &Path) -> Result<Library, OverlayError> {
    use libloading::os::windows::Library as WinLibrary;

    let validated = validate_dll_path(path)?;
    let flags = win_load_flags_for(&validated);
    let target = match validated {
        ValidatedDllPath::BareFileName(p) | ValidatedDllPath::AbsoluteLocalPath(p) => p,
    };

    // SAFETY: UNC・相対パス除外済みパスに対し、CWD 検索を無効化したフラグで LoadLibraryExW を呼ぶ。
    let lib = unsafe { WinLibrary::load_with_flags(&target, flags) }
        .map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))?;
    Ok(Library::from(lib))
}

/// System32 等の安全な検索順序でシステム DLL を読み込む（D3D11 テクスチャ経路用）。
///
/// # Safety
/// 読み込む DLL の初期化処理が実行される。
#[cfg(target_os = "windows")]
pub(super) unsafe fn load_system_library(path: &Path) -> Result<Library, OverlayError> {
    // SAFETY: 呼び出し元の責務をそのまま引き継ぐ。
    unsafe { load_dynamic_library(path) }
}

/// 非 Windows 環境では検証済みパスに対して動的ライブラリロードを行う。
#[cfg(not(target_os = "windows"))]
unsafe fn load_dynamic_library(path: &Path) -> Result<Library, OverlayError> {
    let target = match validate_dll_path(path)? {
        ValidatedDllPath::BareFileName(p) | ValidatedDllPath::AbsoluteLocalPath(p) => p,
    };
    // SAFETY: 検証済みパスに対して動的ライブラリをロードする。
    unsafe { Library::new(&target) }.map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))
}

struct OpenVrSessionParts {
    label: String,
    transport: RuntimeTransport,
    system: SystemApi,
    overlay: OverlayApi,
    render_models: Option<RenderModelsApi>,
}

/// `openvr_api.dll` または SteamVR の `vrclient_x64.dll` へ動的接続する。
fn connect_openvr(dll_override: Option<&str>) -> Result<OpenVrSession, OverlayError> {
    let active_guard = SessionActiveGuard::acquire()?;
    let mut first_init_err: Option<OverlayError> = None;
    let mut load_errors = Vec::new();

    for candidate in build_runtime_candidates(dll_override) {
        if is_unc_or_network_path(&candidate.path.to_string_lossy()) {
            load_errors.push(format!(
                "{}: UNC パスからの DLL ロードは禁止されています",
                candidate.path.display()
            ));
            continue;
        }
        if candidate.require_exists && !candidate.path.is_file() {
            continue;
        }
        let res = match candidate.kind {
            CandidateKind::OpenVrApi => try_connect_via_openvr_api(&candidate.path, &active_guard),
            CandidateKind::VrClient => try_connect_via_vrclient(&candidate.path, &active_guard),
        };
        match res {
            Ok(parts) => {
                return Ok(OpenVrSession {
                    label: parts.label,
                    transport: parts.transport,
                    system: parts.system,
                    overlay: parts.overlay,
                    render_models: parts.render_models,
                    overlay_handle: INVALID_OVERLAY_HANDLE,
                    cursor_handle: INVALID_OVERLAY_HANDLE,
                    cursor_shown: false,
                    info_handle: INVALID_OVERLAY_HANDLE,
                    info_shown: false,
                    tip_cache: [TipCacheEntry::default(); MAX_TRACKED_DEVICES],
                    panel_texture: PanelTextureState::default(),
                    _active_guard: active_guard,
                });
            }
            Err(err @ OverlayError::OpenVrInit { .. }) => {
                if first_init_err.is_none() {
                    first_init_err = Some(err);
                }
            }
            Err(e) => load_errors.push(format!("{}: {e}", candidate.path.display())),
        }
    }

    if let Some(init_err) = first_init_err {
        return Err(init_err);
    }

    let detail = if load_errors.is_empty() {
        "SteamVR ランタイムまたは openvr_api.dll が見つかりません（openvrpaths.vrpath / SteamLibrary を探索済み）"
            .to_string()
    } else {
        load_errors
            .into_iter()
            .take(3)
            .collect::<Vec<_>>()
            .join(" / ")
    };
    Err(OverlayError::RuntimeNotFound(detail))
}

fn try_connect_via_openvr_api(
    path: &Path,
    _guard: &SessionActiveGuard,
) -> Result<OpenVrSessionParts, OverlayError> {
    // SAFETY: 動的ライブラリをロードし OpenVR C-API シンボルを解決する。
    let lib = unsafe { load_dynamic_library(path) }?;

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
    let (system, overlay, render_models, ver_label) = match result {
        Ok(ok) => ok,
        Err(err) => {
            // SAFETY: 初期化済みセッションを安全に解放してからエラーを返す。
            unsafe { shutdown_fn() };
            return Err(err);
        }
    };

    Ok(OpenVrSessionParts {
        label: format!("OpenVR (openvr_api, {ver_label})"),
        transport: RuntimeTransport::OpenVrApi {
            _lib: lib,
            shutdown_fn,
        },
        system,
        overlay,
        render_models,
    })
}

fn try_connect_via_vrclient(
    path: &Path,
    _guard: &SessionActiveGuard,
) -> Result<OpenVrSessionParts, OverlayError> {
    validate_dll_path(path)?;
    if !path.is_file() {
        return Err(OverlayError::RuntimeNotFound(
            "vrclient ライブラリが存在しません".to_string(),
        ));
    }
    // SAFETY: SteamVR ランタイムの vrclient ライブラリをロードしファクトリを取得する。
    let lib = unsafe { load_dynamic_library(path) }?;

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
    let (system, overlay, render_models, ver_label) = match result {
        Ok(ok) => ok,
        Err(err) => {
            // SAFETY: 初期化済みコアをクリーンアップしてからエラーを返す。
            unsafe { cleanup_fn(core_ptr) };
            return Err(err);
        }
    };

    Ok(OpenVrSessionParts {
        label: format!("OpenVR (vrclient, {ver_label})"),
        transport: RuntimeTransport::VrClientCore {
            _lib: lib,
            core_ptr,
            cleanup_fn,
        },
        system,
        overlay,
        render_models,
    })
}

type ResolvedApis = (SystemApi, OverlayApi, Option<RenderModelsApi>, String);

fn resolve_system_and_overlay<F>(resolver: &F) -> Result<ResolvedApis, OverlayError>
where
    F: Fn(&str) -> Result<*const *const c_void, i32>,
{
    let (sys_api, sys_ver) = resolve_system_api(resolver)?;
    let (ov_api, ov_ver) = resolve_overlay_api(resolver)?;
    // 先端部品の姿勢は補助情報のため、取得できなくても接続は継続する
    let render_models = resolve_render_models_api(resolver);
    Ok((
        sys_api,
        ov_api,
        render_models,
        format!("{sys_ver}/{ov_ver}"),
    ))
}

fn resolve_render_models_api<F>(resolver: &F) -> Option<RenderModelsApi>
where
    F: Fn(&str) -> Result<*const *const c_void, i32>,
{
    let table = resolver(RENDER_MODELS_VERSION).ok()?;
    // SAFETY: `IVRRenderModels_006` の FnTable から宣言順のスロット番号で関数ポインタを読む。
    let get_component_state = unsafe {
        load_fn_slot::<GetComponentStateFn>(table, RENDER_MODELS_GET_COMPONENT_STATE_SLOT)
    }
    .ok()?;
    Some(RenderModelsApi {
        get_component_state,
    })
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
                    let get_string_property = load_fn_slot::<GetStringTrackedDevicePropertyFn>(
                        table,
                        slots.get_string_tracked_device_property,
                    )?;
                    let get_controller_state =
                        load_fn_slot::<GetControllerStateFn>(table, slots.get_controller_state)?;
                    let trigger_haptic =
                        load_fn_slot::<TriggerHapticPulseFn>(table, slots.trigger_haptic_pulse)?;
                    SystemApi {
                        get_poses,
                        get_controller_index,
                        get_string_property,
                        get_controller_state,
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
                    let set_flag = load_fn_slot::<SetOverlayFlagFn>(table, slots.set_overlay_flag)?;
                    let set_alpha =
                        load_fn_slot::<SetOverlayAlphaFn>(table, slots.set_overlay_alpha)?;
                    let set_sort_order =
                        load_fn_slot::<SetOverlaySortOrderFn>(table, slots.set_overlay_sort_order)?;
                    let set_width = load_fn_slot::<SetOverlayWidthInMetersFn>(
                        table,
                        slots.set_overlay_width_in_meters,
                    )?;
                    let set_texture_bounds = load_fn_slot::<SetOverlayTextureBoundsFn>(
                        table,
                        slots.set_overlay_texture_bounds,
                    )?;
                    let set_transform_relative =
                        load_fn_slot::<SetOverlayTransformTrackedDeviceRelativeFn>(
                            table,
                            slots.set_overlay_transform_tracked_device_relative,
                        )?;
                    let show = load_fn_slot::<ShowOverlayFn>(table, slots.show_overlay)?;
                    let hide = load_fn_slot::<HideOverlayFn>(table, slots.hide_overlay)?;
                    let set_input_method = load_fn_slot::<SetOverlayInputMethodFn>(
                        table,
                        slots.set_overlay_input_method,
                    )?;
                    let set_texture =
                        load_fn_slot::<SetOverlayTextureFn>(table, slots.set_overlay_texture)?;
                    let clear_texture =
                        load_fn_slot::<ClearOverlayTextureFn>(table, slots.clear_overlay_texture)?;
                    let set_raw = load_fn_slot::<SetOverlayRawFn>(table, slots.set_overlay_raw)?;
                    OverlayApi {
                        find_overlay,
                        create_overlay,
                        destroy_overlay,
                        set_flag,
                        set_alpha,
                        set_sort_order,
                        set_width,
                        set_texture_bounds,
                        set_transform_relative,
                        show,
                        hide,
                        set_input_method,
                        set_texture,
                        clear_texture,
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

fn build_runtime_candidates(dll_override: Option<&str>) -> Vec<RuntimeCandidate> {
    let mut candidates = Vec::new();

    // 1. 明示指定（引数 / 環境変数）
    if let Some(p) = dll_override {
        candidates.extend(classify_override_candidates(p));
    }
    if let Ok(env_path) = std::env::var("OPENVR_API_PATH") {
        candidates.extend(classify_override_candidates(&env_path));
    }

    // 2. 実行ファイルと同階層の openvr_api.dll / libopenvr_api.so
    #[cfg(target_os = "windows")]
    let api_lib_name = "openvr_api.dll";
    #[cfg(not(target_os = "windows"))]
    let api_lib_name = "libopenvr_api.so";

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join(api_lib_name);
        if beside.is_file() {
            candidates.push(RuntimeCandidate {
                path: beside,
                kind: CandidateKind::OpenVrApi,
                require_exists: true,
            });
        }
    }

    // 3. openvrpaths.vrpath / Steam レジストリ / libraryfolders.vdf / フォールバックから検出したランタイム
    for root in discover_runtime_roots() {
        candidates.extend(runtime_root_candidates(&root, true));
    }

    // 4. システム PATH 上の openvr_api.dll / libopenvr_api.so
    candidates.push(RuntimeCandidate {
        path: PathBuf::from(api_lib_name),
        kind: CandidateKind::OpenVrApi,
        require_exists: false,
    });

    candidates
}

fn classify_override_candidates(raw: &str) -> Vec<RuntimeCandidate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let path = PathBuf::from(trimmed);
    // UNC パスに対して `is_dir()` を呼ぶと SMB 通信が発生するため事前に除外する。
    if !is_unc_or_network_path(trimmed) && path.is_dir() {
        return runtime_root_candidates(&path, false);
    }
    let is_vrclient = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().contains("vrclient"));
    vec![RuntimeCandidate {
        path,
        kind: if is_vrclient {
            CandidateKind::VrClient
        } else {
            CandidateKind::OpenVrApi
        },
        require_exists: false,
    }]
}

fn runtime_root_candidates(root: &Path, require_exists: bool) -> Vec<RuntimeCandidate> {
    #[cfg(target_os = "windows")]
    let (bin_sub, vrclient_name, api_name) = ("win64", "vrclient_x64.dll", "openvr_api.dll");
    #[cfg(not(target_os = "windows"))]
    let (bin_sub, vrclient_name, api_name) = ("linux64", "vrclient.so", "libopenvr_api.so");

    let bin_dir = root.join("bin").join(bin_sub);
    vec![
        RuntimeCandidate {
            path: bin_dir.join(vrclient_name),
            kind: CandidateKind::VrClient,
            require_exists,
        },
        RuntimeCandidate {
            path: bin_dir.join(api_name),
            kind: CandidateKind::OpenVrApi,
            require_exists,
        },
    ]
}

#[derive(Debug, Deserialize)]
struct OpenVrPathsFile {
    #[serde(default)]
    runtime: Option<Vec<String>>,
}

fn push_unique_path(list: &mut Vec<PathBuf>, candidate: PathBuf) {
    #[cfg(target_os = "windows")]
    let exists = list.iter().any(|p| {
        p.to_string_lossy()
            .eq_ignore_ascii_case(&candidate.to_string_lossy())
    });
    #[cfg(not(target_os = "windows"))]
    let exists = list.iter().any(|p| p == &candidate);

    if !exists {
        list.push(candidate);
    }
}

fn normalize_runtime_dir(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed.trim_end_matches(['/', '\\']);
    if stripped.is_empty() {
        Some(PathBuf::from(trimmed))
    } else if stripped.ends_with(':') {
        Some(PathBuf::from(format!("{stripped}\\")))
    } else {
        Some(PathBuf::from(stripped))
    }
}

/// `openvrpaths.vrpath`（JSON）から `runtime` 配列を抽出する（UTF-8 BOM / `null` 許容）。
fn parse_openvr_paths_json(raw: &str) -> Vec<PathBuf> {
    let cleaned = raw.trim_start_matches('\u{feff}');
    let Ok(parsed) = serde_json::from_str::<OpenVrPathsFile>(cleaned) else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for dir in parsed.runtime.unwrap_or_default() {
        if let Some(path) = normalize_runtime_dir(&dir) {
            push_unique_path(&mut roots, path);
        }
    }
    roots
}

/// Steam の `libraryfolders.vdf` から `"path"` エントリを抽出する。
fn parse_steam_library_folders_vdf(raw: &str) -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let tokens = extract_vdf_quoted_strings(trimmed);
        if tokens.len() >= 2 && tokens[0].eq_ignore_ascii_case("path") {
            let unescaped = tokens[1].replace("\\\\", "\\");
            if let Some(path) = normalize_runtime_dir(&unescaped) {
                push_unique_path(&mut libraries, path);
            }
        }
    }
    libraries
}

fn extract_vdf_quoted_strings(line: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            let mut value = String::new();
            while let Some(inner) = chars.next() {
                if inner == '\\'
                    && let Some(&next) = chars.peek()
                {
                    if next == '"' {
                        value.push('"');
                        let _ = chars.next();
                        continue;
                    }
                    if next == '\\' {
                        value.push('\\');
                        value.push('\\');
                        let _ = chars.next();
                        continue;
                    }
                }
                if inner == '"' {
                    break;
                }
                value.push(inner);
            }
            result.push(value);
        }
    }
    result
}

fn discover_runtime_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    // 1. 最優先: openvrpaths.vrpath の runtime 配列
    for vrpath_file in openvr_paths_registry_files() {
        if let Ok(raw) = fs::read_to_string(vrpath_file) {
            for dir in parse_openvr_paths_json(&raw) {
                push_unique_path(&mut roots, dir);
            }
        }
    }

    // 2. フォールバック: Steam インストール先および libraryfolders.vdf 配下の SteamVR
    for steam_root in discover_steam_install_roots() {
        push_unique_path(
            &mut roots,
            steam_root.join("steamapps").join("common").join("SteamVR"),
        );
        for vdf_rel in [
            Path::new("steamapps").join("libraryfolders.vdf"),
            Path::new("config").join("libraryfolders.vdf"),
        ] {
            let vdf_path = steam_root.join(vdf_rel);
            if let Ok(raw) = fs::read_to_string(vdf_path) {
                for lib_root in parse_steam_library_folders_vdf(&raw) {
                    push_unique_path(
                        &mut roots,
                        lib_root.join("steamapps").join("common").join("SteamVR"),
                    );
                }
            }
        }
    }

    // 3. 既定インストール先の静的フォールバック
    #[cfg(target_os = "windows")]
    {
        for fallback in [
            r"C:\Program Files (x86)\Steam\steamapps\common\SteamVR",
            r"C:\Program Files\Steam\steamapps\common\SteamVR",
            r"D:\SteamLibrary\steamapps\common\SteamVR",
            r"E:\SteamLibrary\steamapps\common\SteamVR",
        ] {
            push_unique_path(&mut roots, PathBuf::from(fallback));
        }
    }

    roots
}

fn openvr_paths_registry_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA")
            && !local.trim().is_empty()
        {
            files.push(
                PathBuf::from(local)
                    .join("openvr")
                    .join("openvrpaths.vrpath"),
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            push_unique_path(
                &mut files,
                PathBuf::from(xdg).join("openvr").join("openvrpaths.vrpath"),
            );
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            push_unique_path(
                &mut files,
                PathBuf::from(home)
                    .join(".config")
                    .join("openvr")
                    .join("openvrpaths.vrpath"),
            );
        }
    }
    files
}

fn discover_steam_install_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(target_os = "windows")]
    {
        const HKEY_CURRENT_USER: usize = 0x8000_0001;
        const HKEY_LOCAL_MACHINE: usize = 0x8000_0002;

        let reg_queries = [
            (
                HKEY_CURRENT_USER as *mut c_void,
                r"Software\Valve\Steam",
                "SteamPath",
            ),
            (
                HKEY_LOCAL_MACHINE as *mut c_void,
                r"SOFTWARE\WOW6432Node\Valve\Steam",
                "InstallPath",
            ),
            (
                HKEY_LOCAL_MACHINE as *mut c_void,
                r"SOFTWARE\Valve\Steam",
                "InstallPath",
            ),
        ];
        for (hkey, subkey, value) in reg_queries {
            if let Some(raw) = read_registry_sz(hkey, subkey, value)
                && let Some(path) = normalize_runtime_dir(&raw)
            {
                push_unique_path(&mut roots, path);
            }
        }
        for fallback in [r"C:\Program Files (x86)\Steam", r"C:\Program Files\Steam"] {
            push_unique_path(&mut roots, PathBuf::from(fallback));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            let home_path = PathBuf::from(home);
            push_unique_path(
                &mut roots,
                home_path.join(".local").join("share").join("Steam"),
            );
            push_unique_path(&mut roots, home_path.join(".steam").join("steam"));
            push_unique_path(&mut roots, home_path.join(".steam").join("root"));
        }
    }
    roots
}

#[cfg(target_os = "windows")]
fn read_registry_sz(hkey: *mut c_void, subkey: &str, value: &str) -> Option<String> {
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            hkey: *mut c_void,
            lp_sub_key: *const u16,
            lp_value: *const u16,
            dw_flags: u32,
            pdw_type: *mut u32,
            pv_data: *mut c_void,
            pcb_data: *mut u32,
        ) -> i32;
    }

    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const ERROR_SUCCESS: i32 = 0;

    let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let value_w: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let mut cb_data: u32 = 0;

    // SAFETY: 出力バッファ長のみを問い合わせる読み取り専用レジストリ参照。
    let status = unsafe {
        RegGetValueW(
            hkey,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut cb_data,
        )
    };
    if status != ERROR_SUCCESS || cb_data == 0 {
        return None;
    }

    let mut buf = vec![0u16; (cb_data as usize).div_ceil(2) + 1];
    let mut byte_len = (buf.len() * 2) as u32;
    // SAFETY: 十分なサイズの UTF-16 バッファを渡してレジストリ文字列を取得する。
    let status = unsafe {
        RegGetValueW(
            hkey,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast::<c_void>(),
            &mut byte_len,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }

    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let decoded = String::from_utf16_lossy(&buf[..end]);
    (!decoded.trim().is_empty()).then_some(decoded)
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

        assert!(parse_openvr_paths_json(r#"{"runtime": null}"#).is_empty());
        assert!(parse_openvr_paths_json(r#"{}"#).is_empty());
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

        assert!(classify_override_candidates("   ").is_empty());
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
}
