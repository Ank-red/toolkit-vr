//! OpenVR C-API 構造体・関数ポインタ型・FnTable スロット定義。

use std::ffi::{c_char, c_void};

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct HmdMatrix34 {
    pub(super) m: [[f32; 4]; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct HmdVector3 {
    pub(super) v: [f32; 3],
}

/// OpenVR `VRTextureBounds_t` C-ABI 構造体（UV 範囲）。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct VrTextureBounds {
    pub(super) u_min: f32,
    pub(super) v_min: f32,
    pub(super) u_max: f32,
    pub(super) v_max: f32,
}

/// OpenVR `TrackedDevicePose_t` C-ABI 構造体。
///
/// C 側が `bool` フィールドへ非 `0/1` ビットを書き込んでも未定義動作（UB）にならないよう
/// `u8` として受け取り、Rust 側で `!= 0` 判定する。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TrackedDevicePose {
    pub(super) device_to_absolute_tracking: HmdMatrix34,
    pub(super) velocity: HmdVector3,
    pub(super) angular_velocity: HmdVector3,
    pub(super) tracking_result: i32,
    pub(super) pose_is_valid: u8,
    pub(super) device_is_connected: u8,
}

/// OpenVR `VRControllerAxis_t`。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct VrControllerAxis {
    pub(super) x: f32,
    pub(super) y: f32,
}

/// OpenVR `VRControllerState_t`（旧来のコントローラ入力）。
///
/// OpenVR SDK は Linux / macOS でこの構造体を 4 バイト境界で詰めて定義しているため合わせる。
#[cfg_attr(not(windows), repr(C, packed(4)))]
#[cfg_attr(windows, repr(C))]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct VrControllerState {
    pub(super) packet_num: u32,
    pub(super) button_pressed: u64,
    pub(super) button_touched: u64,
    pub(super) axis: [VrControllerAxis; 5],
}

/// `k_EButton_SteamVR_Trigger`（`k_EButton_Axis1`）のボタン番号。
pub(super) const BUTTON_STEAMVR_TRIGGER: u32 = 33;
/// トリガーのアナログ値が入る `rAxis` の添字（`k_EButton_Axis1`）。
pub(super) const TRIGGER_AXIS_INDEX: usize = 1;

/// コントローラ入力状態からトリガーの押し込み量 (0.0..=1.0) を求める。
pub(super) fn trigger_value_from_state(state: &VrControllerState) -> f32 {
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
pub(super) struct RenderModelControllerModeState {
    pub(super) scroll_wheel_visible: u8,
}

/// OpenVR `RenderModel_ComponentState_t`。
///
/// Linux / macOS の OpenVR SDK は 4 バイト境界で詰めて定義しているため合わせる
/// （全フィールドが 4 バイト境界のため Windows でも同じ配置になる）。
#[repr(C, packed(4))]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RenderModelComponentState {
    pub(super) tracking_to_component_render_model: HmdMatrix34,
    pub(super) tracking_to_component_local: HmdMatrix34,
    pub(super) properties: u32,
}

/// OpenVR `Texture_t`。
#[cfg_attr(not(windows), allow(dead_code))]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(super) struct VrTexture {
    pub(super) handle: *mut c_void,
    pub(super) texture_type: i32,
    pub(super) color_space: i32,
}

/// `ETextureType::TextureType_DirectX`
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) const TEXTURE_TYPE_DIRECTX: i32 = 0;
/// `EColorSpace::ColorSpace_Auto`（8 bit 色はガンマ空間として扱われる）
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) const COLOR_SPACE_AUTO: i32 = 0;

/// `ETrackedDeviceProperty::Prop_RenderModelName_String`
pub(super) const PROP_RENDER_MODEL_NAME_STRING: i32 = 1003;
/// コントローラ先端部品名 (`k_pch_Controller_Component_Tip`)。
pub(super) const COMPONENT_TIP: &std::ffi::CStr = c"tip";
/// 描画モデル名の最大長（終端 NUL を含む）。
pub(super) const RENDER_MODEL_NAME_BUF: usize = 256;

// --- OpenVR 関数ポインタ型 ---

pub(super) type VrInitInternalFn = unsafe extern "C" fn(pe_error: *mut i32, e_type: i32) -> u32;
pub(super) type VrShutdownInternalFn = unsafe extern "C" fn();
pub(super) type VrGetGenericInterfaceFn =
    unsafe extern "C" fn(pch_interface_version: *const c_char, pe_error: *mut i32) -> *mut c_void;
pub(super) type VrClientCoreFactoryFn =
    unsafe extern "C" fn(p_interface_name: *const c_char, p_return_code: *mut i32) -> *mut c_void;

pub(super) type ClientCoreInitFn = unsafe extern "system" fn(
    this: *mut c_void,
    e_application_type: i32,
    p_startup_info: *const c_char,
) -> i32;
pub(super) type ClientCoreCleanupFn = unsafe extern "system" fn(this: *mut c_void);
pub(super) type ClientCoreGetGenericInterfaceFn = unsafe extern "system" fn(
    this: *mut c_void,
    pch_name_and_version: *const c_char,
    pe_error: *mut i32,
) -> *mut c_void;

pub(super) type GetDeviceToAbsoluteTrackingPoseFn = unsafe extern "system" fn(
    e_origin: i32,
    f_predicted_seconds_to_photons_from_now: f32,
    p_tracked_device_pose_array: *mut TrackedDevicePose,
    un_tracked_device_pose_array_count: u32,
);
pub(super) type GetTrackedDeviceIndexForControllerRoleFn =
    unsafe extern "system" fn(un_device_type: i32) -> u32;
/// C++ の `bool` 戻り値は 1 バイトとして受け取り、Rust 側で `!= 0` 判定する。
pub(super) type GetControllerStateFn = unsafe extern "system" fn(
    un_controller_device_index: u32,
    p_controller_state: *mut VrControllerState,
    un_controller_state_size: u32,
) -> u8;
pub(super) type TriggerHapticPulseFn = unsafe extern "system" fn(
    un_controller_device_index: u32,
    un_axis_id: u32,
    us_duration_micro_sec: u16,
);
pub(super) type GetStringTrackedDevicePropertyFn = unsafe extern "system" fn(
    un_device_index: u32,
    prop: i32,
    pch_value: *mut c_char,
    un_buffer_size: u32,
    p_error: *mut i32,
) -> u32;
/// C++ の `bool` 戻り値は 1 バイトとして受け取り、Rust 側で `!= 0` 判定する。
pub(super) type GetComponentStateFn = unsafe extern "system" fn(
    pch_render_model_name: *const c_char,
    pch_component_name: *const c_char,
    p_controller_state: *const VrControllerState,
    p_state: *const RenderModelControllerModeState,
    p_component_state: *mut RenderModelComponentState,
) -> u8;

pub(super) type FindOverlayFn =
    unsafe extern "system" fn(pch_overlay_key: *const c_char, p_overlay_handle: *mut u64) -> i32;
pub(super) type CreateOverlayFn = unsafe extern "system" fn(
    pch_overlay_key: *const c_char,
    pch_overlay_name: *const c_char,
    p_overlay_handle: *mut u64,
) -> i32;
pub(super) type DestroyOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
pub(super) type SetOverlayFlagFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, e_overlay_flag: i32, b_enabled: u8) -> i32;
pub(super) type SetOverlayAlphaFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, f_alpha: f32) -> i32;
pub(super) type SetOverlaySortOrderFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, un_sort_order: u32) -> i32;
pub(super) type SetOverlayWidthInMetersFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, f_width_in_meters: f32) -> i32;
pub(super) type SetOverlayTextureBoundsFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    p_overlay_texture_bounds: *const VrTextureBounds,
) -> i32;
pub(super) type SetOverlayTransformTrackedDeviceRelativeFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    un_tracked_device: u32,
    p_tracked_device_to_overlay_transform: *const HmdMatrix34,
) -> i32;
pub(super) type ShowOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
pub(super) type HideOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
pub(super) type SetOverlayInputMethodFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, e_input_method: i32) -> i32;
pub(super) type SetOverlayTextureFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, p_texture: *const VrTexture) -> i32;
pub(super) type ClearOverlayTextureFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
pub(super) type SetOverlayRawFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    pv_buffer: *const c_void,
    un_width: u32,
    un_height: u32,
    un_bytes_per_pixel: u32,
) -> i32;

/// `IVRClientCore_003` C++ vtable（メソッド 0..4 の先頭レイアウト）。
#[repr(C)]
pub(super) struct VrClientCoreVtable {
    pub(super) init: ClientCoreInitFn,
    pub(super) cleanup: ClientCoreCleanupFn,
    pub(super) _is_interface_version_valid: *const c_void,
    pub(super) get_generic_interface: ClientCoreGetGenericInterfaceFn,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SystemSlots {
    pub(super) version: &'static str,
    pub(super) get_device_to_absolute_tracking_pose: usize,
    pub(super) get_tracked_device_index_for_controller_role: usize,
    pub(super) get_string_tracked_device_property: usize,
    pub(super) get_controller_state: usize,
    pub(super) trigger_haptic_pulse: usize,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct OverlaySlots {
    pub(super) version: &'static str,
    pub(super) find_overlay: usize,
    pub(super) create_overlay: usize,
    pub(super) destroy_overlay: usize,
    pub(super) set_overlay_flag: usize,
    pub(super) set_overlay_alpha: usize,
    pub(super) set_overlay_sort_order: usize,
    pub(super) set_overlay_width_in_meters: usize,
    pub(super) set_overlay_texture_bounds: usize,
    pub(super) set_overlay_transform_tracked_device_relative: usize,
    pub(super) show_overlay: usize,
    pub(super) hide_overlay: usize,
    pub(super) set_overlay_input_method: usize,
    pub(super) set_overlay_texture: usize,
    pub(super) clear_overlay_texture: usize,
    pub(super) set_overlay_raw: usize,
}

/// OpenVR `IVRSystem_026`（SteamVR 2.x 現行）の `VR_IVRSystem_FnTable` スロット番号。
///
/// OpenVR C-API (`openvr_capi.h`) のメソッド宣言順に基づく 0 始まりの関数ポインタ添字:
/// - 12: `GetDeviceToAbsoluteTrackingPose`
/// - 18: `GetTrackedDeviceIndexForControllerRole`
/// - 28: `GetStringTrackedDeviceProperty`
/// - 37: `GetControllerState`
/// - 39: `TriggerHapticPulse`
pub(super) const SYSTEM_SLOTS_026: SystemSlots = SystemSlots {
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
pub(super) const SYSTEM_SLOTS_022: SystemSlots = SystemSlots {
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
pub(super) const OVERLAY_SLOTS_028: OverlaySlots = OverlaySlots {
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
pub(super) const OVERLAY_SLOTS_027: OverlaySlots = OverlaySlots {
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
pub(super) const RENDER_MODELS_VERSION: &str = "FnTable:IVRRenderModels_006";
/// `IVRRenderModels_006` の `GetComponentState` スロット番号（`openvr_capi.h` の宣言順で 14）。
pub(super) const RENDER_MODELS_GET_COMPONENT_STATE_SLOT: usize = 14;

pub(super) struct SystemApi {
    pub(super) get_poses: GetDeviceToAbsoluteTrackingPoseFn,
    pub(super) get_controller_index: GetTrackedDeviceIndexForControllerRoleFn,
    pub(super) get_string_property: GetStringTrackedDevicePropertyFn,
    pub(super) get_controller_state: GetControllerStateFn,
    pub(super) trigger_haptic: TriggerHapticPulseFn,
}

/// コントローラ先端部品の姿勢取得に使う `IVRRenderModels` の関数群。
pub(super) struct RenderModelsApi {
    pub(super) get_component_state: GetComponentStateFn,
}

pub(super) struct OverlayApi {
    pub(super) find_overlay: FindOverlayFn,
    pub(super) create_overlay: CreateOverlayFn,
    pub(super) destroy_overlay: DestroyOverlayFn,
    pub(super) set_flag: SetOverlayFlagFn,
    pub(super) set_alpha: SetOverlayAlphaFn,
    pub(super) set_sort_order: SetOverlaySortOrderFn,
    pub(super) set_width: SetOverlayWidthInMetersFn,
    pub(super) set_texture_bounds: SetOverlayTextureBoundsFn,
    pub(super) set_transform_relative: SetOverlayTransformTrackedDeviceRelativeFn,
    pub(super) show: ShowOverlayFn,
    pub(super) hide: HideOverlayFn,
    pub(super) set_input_method: SetOverlayInputMethodFn,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) set_texture: SetOverlayTextureFn,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) clear_texture: ClearOverlayTextureFn,
    pub(super) set_raw: SetOverlayRawFn,
}
