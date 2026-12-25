//! OpenVR C-API 構造体・関数ポインタ型・FnTable スロット定義。

use std::ffi::{c_char, c_void};

/// OpenVR `HmdMatrix34_t` C-ABI 構造体（3x4 行優先剛体変換行列）。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct HmdMatrix34 {
    /// 変換行列の各要素（行優先）。
    pub(super) m: [[f32; 4]; 3],
}

/// OpenVR `HmdVector3_t` C-ABI 構造体（3 次元ベクトル）。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct HmdVector3 {
    /// ベクトル成分 `[x, y, z]`。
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

/// `VR_InitInternal` 関数ポインタ型。
pub(super) type VrInitInternalFn = unsafe extern "C" fn(pe_error: *mut i32, e_type: i32) -> u32;
/// `VR_ShutdownInternal` 関数ポインタ型。
pub(super) type VrShutdownInternalFn = unsafe extern "C" fn();
/// `VR_GetGenericInterface` 関数ポインタ型。
pub(super) type VrGetGenericInterfaceFn =
    unsafe extern "C" fn(pch_interface_version: *const c_char, pe_error: *mut i32) -> *mut c_void;
/// `VRClientCoreFactory` 関数ポインタ型。
pub(super) type VrClientCoreFactoryFn =
    unsafe extern "C" fn(p_interface_name: *const c_char, p_return_code: *mut i32) -> *mut c_void;

/// `IVRClientCore::Init` 関数ポインタ型。
pub(super) type ClientCoreInitFn = unsafe extern "system" fn(
    this: *mut c_void,
    e_application_type: i32,
    p_startup_info: *const c_char,
) -> i32;
/// `IVRClientCore::Cleanup` 関数ポインタ型。
pub(super) type ClientCoreCleanupFn = unsafe extern "system" fn(this: *mut c_void);
/// `IVRClientCore::GetGenericInterface` 関数ポインタ型。
pub(super) type ClientCoreGetGenericInterfaceFn = unsafe extern "system" fn(
    this: *mut c_void,
    pch_name_and_version: *const c_char,
    pe_error: *mut i32,
) -> *mut c_void;

/// `EVREventType::VREvent_Quit`（SteamVR からの終了要求）。
pub(super) const VR_EVENT_QUIT: u32 = 700;
/// `EVREventType::VREvent_ProcessQuit`。
pub(super) const VR_EVENT_PROCESS_QUIT: u32 = 701;
/// `EVREventType::VREvent_DriverRequestedQuit`。
pub(super) const VR_EVENT_DRIVER_REQUESTED_QUIT: u32 = 704;

/// OpenVR `VREvent_t` C-ABI 構造体（オーバーレイ／システムイベント排出用）。
///
/// Linux / macOS の OpenVR SDK は 4 バイト境界で詰めて定義しているため合わせる。
/// `VREvent_Data_t`（`VREvent_Reserved_t` = `uint64_t[6]` = 48 バイト）により、
/// Windows x64 は自然境界で 64 バイト、Linux / macOS は 60 バイトとなる。
#[cfg_attr(not(windows), repr(C, packed(4)))]
#[cfg_attr(windows, repr(C))]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct VrEvent {
    /// イベント種別（`EVREventType`）。
    pub(super) event_type: u32,
    /// 関連デバイス番号（`TrackedDeviceIndex_t`）。
    pub(super) _tracked_device_index: u32,
    /// イベント発生からの経過秒数。
    pub(super) _event_age_seconds: f32,
    /// イベント固有ペイロード（`VREvent_Data_t` = 48 バイト）。
    pub(super) _data: [u64; 6],
}

/// `IVRSystem::GetDXGIOutputInfo` 関数ポインタ型。
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) type GetDxgiOutputInfoFn = unsafe extern "system" fn(pn_adapter_index: *mut i32);
/// `IVRSystem::GetOutputDevice` 関数ポインタ型。
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) type GetOutputDeviceFn =
    unsafe extern "system" fn(pn_device: *mut u64, texture_type: i32, p_instance: *mut c_void);

/// `IVRSystem::GetDeviceToAbsoluteTrackingPose` 関数ポインタ型。
pub(super) type GetDeviceToAbsoluteTrackingPoseFn = unsafe extern "system" fn(
    e_origin: i32,
    f_predicted_seconds_to_photons_from_now: f32,
    p_tracked_device_pose_array: *mut TrackedDevicePose,
    un_tracked_device_pose_array_count: u32,
);
/// `IVRSystem::GetTrackedDeviceIndexForControllerRole` 関数ポインタ型。
pub(super) type GetTrackedDeviceIndexForControllerRoleFn =
    unsafe extern "system" fn(un_device_type: i32) -> u32;
/// `IVRSystem::GetControllerState` 関数ポインタ型。
///
/// C++ の `bool` 戻り値は 1 バイトとして受け取り、Rust 側で `!= 0` 判定する。
pub(super) type GetControllerStateFn = unsafe extern "system" fn(
    un_controller_device_index: u32,
    p_controller_state: *mut VrControllerState,
    un_controller_state_size: u32,
) -> u8;
/// `IVRSystem::TriggerHapticPulse` 関数ポインタ型。
pub(super) type TriggerHapticPulseFn = unsafe extern "system" fn(
    un_controller_device_index: u32,
    un_axis_id: u32,
    us_duration_micro_sec: u16,
);
/// `IVRSystem::PollNextEvent` 関数ポインタ型。
pub(super) type PollNextEventFn =
    unsafe extern "system" fn(p_event: *mut VrEvent, uncb_vr_event: u32) -> u8;
/// `IVRSystem::GetStringTrackedDeviceProperty` 関数ポインタ型。
pub(super) type GetStringTrackedDevicePropertyFn = unsafe extern "system" fn(
    un_device_index: u32,
    prop: i32,
    pch_value: *mut c_char,
    un_buffer_size: u32,
    p_error: *mut i32,
) -> u32;
/// `IVRRenderModels::GetComponentState` 関数ポインタ型。
///
/// C++ の `bool` 戻り値は 1 バイトとして受け取り、Rust 側で `!= 0` 判定する。
pub(super) type GetComponentStateFn = unsafe extern "system" fn(
    pch_render_model_name: *const c_char,
    pch_component_name: *const c_char,
    p_controller_state: *const VrControllerState,
    p_state: *const RenderModelControllerModeState,
    p_component_state: *mut RenderModelComponentState,
) -> u8;

/// `IVROverlay::FindOverlay` 関数ポインタ型。
pub(super) type FindOverlayFn =
    unsafe extern "system" fn(pch_overlay_key: *const c_char, p_overlay_handle: *mut u64) -> i32;
/// `IVROverlay::CreateOverlay` 関数ポインタ型。
pub(super) type CreateOverlayFn = unsafe extern "system" fn(
    pch_overlay_key: *const c_char,
    pch_overlay_name: *const c_char,
    p_overlay_handle: *mut u64,
) -> i32;
/// `IVROverlay::DestroyOverlay` 関数ポインタ型。
pub(super) type DestroyOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
/// `IVROverlay::SetOverlayFlag` 関数ポインタ型。
pub(super) type SetOverlayFlagFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, e_overlay_flag: i32, b_enabled: u8) -> i32;
/// `IVROverlay::SetOverlayAlpha` 関数ポインタ型。
pub(super) type SetOverlayAlphaFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, f_alpha: f32) -> i32;
/// `IVROverlay::SetOverlaySortOrder` 関数ポインタ型。
pub(super) type SetOverlaySortOrderFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, un_sort_order: u32) -> i32;
/// `IVROverlay::SetOverlayWidthInMeters` 関数ポインタ型。
pub(super) type SetOverlayWidthInMetersFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, f_width_in_meters: f32) -> i32;
/// `IVROverlay::SetOverlayTextureBounds` 関数ポインタ型。
pub(super) type SetOverlayTextureBoundsFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    p_overlay_texture_bounds: *const VrTextureBounds,
) -> i32;
/// `IVROverlay::SetOverlayTransformTrackedDeviceRelative` 関数ポインタ型。
pub(super) type SetOverlayTransformTrackedDeviceRelativeFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    un_tracked_device: u32,
    p_tracked_device_to_overlay_transform: *const HmdMatrix34,
) -> i32;
/// `IVROverlay::ShowOverlay` 関数ポインタ型。
pub(super) type ShowOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
/// `IVROverlay::HideOverlay` 関数ポインタ型。
pub(super) type HideOverlayFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
/// `IVROverlay::PollNextOverlayEvent` 関数ポインタ型。
///
/// C++ の `bool` 戻り値は 1 バイトとして受け取り、Rust 側で `!= 0` 判定する。
pub(super) type PollNextOverlayEventFn = unsafe extern "system" fn(
    ul_overlay_handle: u64,
    p_event: *mut VrEvent,
    uncb_vr_event: u32,
) -> u8;
/// `IVROverlay::SetOverlayInputMethod` 関数ポインタ型。
pub(super) type SetOverlayInputMethodFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, e_input_method: i32) -> i32;
/// `IVROverlay::SetOverlayTexture` 関数ポインタ型。
pub(super) type SetOverlayTextureFn =
    unsafe extern "system" fn(ul_overlay_handle: u64, p_texture: *const VrTexture) -> i32;
/// `IVROverlay::ClearOverlayTexture` 関数ポインタ型。
pub(super) type ClearOverlayTextureFn = unsafe extern "system" fn(ul_overlay_handle: u64) -> i32;
/// `IVROverlay::SetOverlayRaw` 関数ポインタ型。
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
    /// `Init` スロット。
    pub(super) init: ClientCoreInitFn,
    /// `Cleanup` スロット。
    pub(super) cleanup: ClientCoreCleanupFn,
    /// `IsInterfaceVersionValid` スロット（未使用）。
    pub(super) _is_interface_version_valid: *const c_void,
    /// `GetGenericInterface` スロット。
    pub(super) get_generic_interface: ClientCoreGetGenericInterfaceFn,
}

/// `VR_IVRSystem_FnTable` のバージョン名とスロット番号定義。
#[derive(Debug, Clone, Copy)]
pub(super) struct SystemSlots {
    /// `FnTable:IVRSystem_XXX` インタフェースバージョン文字列。
    pub(super) version: &'static str,
    /// `GetDXGIOutputInfo` のスロット番号。
    pub(super) get_dxgi_output_info: usize,
    /// `GetOutputDevice` のスロット番号。
    pub(super) get_output_device: usize,
    /// `GetDeviceToAbsoluteTrackingPose` のスロット番号。
    pub(super) get_device_to_absolute_tracking_pose: usize,
    /// `GetTrackedDeviceIndexForControllerRole` のスロット番号。
    pub(super) get_tracked_device_index_for_controller_role: usize,
    /// `GetStringTrackedDeviceProperty` のスロット番号。
    pub(super) get_string_tracked_device_property: usize,
    /// `PollNextEvent` のスロット番号。
    pub(super) poll_next_event: usize,
    /// `GetControllerState` のスロット番号。
    pub(super) get_controller_state: usize,
    /// `TriggerHapticPulse` のスロット番号。
    pub(super) trigger_haptic_pulse: usize,
}

/// `VR_IVROverlay_FnTable` のバージョン名とスロット番号定義。
#[derive(Debug, Clone, Copy)]
pub(super) struct OverlaySlots {
    /// `FnTable:IVROverlay_XXX` インタフェースバージョン文字列。
    pub(super) version: &'static str,
    /// `FindOverlay` のスロット番号。
    pub(super) find_overlay: usize,
    /// `CreateOverlay` のスロット番号。
    pub(super) create_overlay: usize,
    /// `DestroyOverlay` のスロット番号。
    pub(super) destroy_overlay: usize,
    /// `SetOverlayFlag` のスロット番号。
    pub(super) set_overlay_flag: usize,
    /// `SetOverlayAlpha` のスロット番号。
    pub(super) set_overlay_alpha: usize,
    /// `SetOverlaySortOrder` のスロット番号。
    pub(super) set_overlay_sort_order: usize,
    /// `SetOverlayWidthInMeters` のスロット番号。
    pub(super) set_overlay_width_in_meters: usize,
    /// `SetOverlayTextureBounds` のスロット番号。
    pub(super) set_overlay_texture_bounds: usize,
    /// `SetOverlayTransformTrackedDeviceRelative` のスロット番号。
    pub(super) set_overlay_transform_tracked_device_relative: usize,
    /// `ShowOverlay` のスロット番号。
    pub(super) show_overlay: usize,
    /// `HideOverlay` のスロット番号。
    pub(super) hide_overlay: usize,
    /// `PollNextOverlayEvent` のスロット番号。
    pub(super) poll_next_overlay_event: usize,
    /// `SetOverlayInputMethod` のスロット番号。
    pub(super) set_overlay_input_method: usize,
    /// `SetOverlayTexture` のスロット番号。
    pub(super) set_overlay_texture: usize,
    /// `ClearOverlayTexture` のスロット番号。
    pub(super) clear_overlay_texture: usize,
    /// `SetOverlayRaw` のスロット番号。
    pub(super) set_overlay_raw: usize,
}

/// OpenVR `IVRSystem_026`（SteamVR 2.x 現行）の `VR_IVRSystem_FnTable` スロット番号。
///
/// OpenVR C-API (`openvr_capi.h`) のメソッド宣言順に基づく 0 始まりの関数ポインタ添字:
/// -  8: `GetDXGIOutputInfo`
/// -  9: `GetOutputDevice`
/// - 12: `GetDeviceToAbsoluteTrackingPose`
/// - 18: `GetTrackedDeviceIndexForControllerRole`
/// - 28: `GetStringTrackedDeviceProperty`
/// - 37: `GetControllerState`
/// - 39: `TriggerHapticPulse`
pub(super) const SYSTEM_SLOTS_026: SystemSlots = SystemSlots {
    version: "FnTable:IVRSystem_026",
    get_dxgi_output_info: 8,
    get_output_device: 9,
    get_device_to_absolute_tracking_pose: 12,
    get_tracked_device_index_for_controller_role: 18,
    get_string_tracked_device_property: 28,
    poll_next_event: 30,
    get_controller_state: 37,
    trigger_haptic_pulse: 39,
};

/// OpenVR `IVRSystem_022`（旧 SteamVR フォールバック）の `VR_IVRSystem_FnTable` スロット番号。
///
/// OpenVR C-API (`openvr_capi.h`) のメソッド宣言順に基づく 0 始まりの関数ポインタ添字:
/// -  7: `GetDXGIOutputInfo`
/// -  8: `GetOutputDevice`
/// - 11: `GetDeviceToAbsoluteTrackingPose`
/// - 17: `GetTrackedDeviceIndexForControllerRole`
/// - 27: `GetStringTrackedDeviceProperty`
/// - 33: `GetControllerState`
/// - 35: `TriggerHapticPulse`
pub(super) const SYSTEM_SLOTS_022: SystemSlots = SystemSlots {
    version: "FnTable:IVRSystem_022",
    get_dxgi_output_info: 7,
    get_output_device: 8,
    get_device_to_absolute_tracking_pose: 11,
    get_tracked_device_index_for_controller_role: 17,
    get_string_tracked_device_property: 27,
    poll_next_event: 29,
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
/// - 48: `PollNextOverlayEvent`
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
    poll_next_overlay_event: 48,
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
/// - 46: `PollNextOverlayEvent`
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
    poll_next_overlay_event: 46,
    set_overlay_input_method: 48,
    set_overlay_texture: 58,
    clear_overlay_texture: 59,
    set_overlay_raw: 60,
};

/// OpenVR `IVRRenderModels_006` の `FnTable` バージョン名。
pub(super) const RENDER_MODELS_VERSION: &str = "FnTable:IVRRenderModels_006";
/// `IVRRenderModels_006` の `GetComponentState` スロット番号（`openvr_capi.h` の宣言順で 14）。
pub(super) const RENDER_MODELS_GET_COMPONENT_STATE_SLOT: usize = 14;

/// 解決済みの `IVRSystem` 関数ポインタ群。
pub(super) struct SystemApi {
    /// DXGI アダプタインデックスを取得する（任意・非致命的）。
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) get_dxgi_output_info: Option<GetDxgiOutputInfoFn>,
    /// 出力 GPU デバイス（D3D ではアダプタ LUID）を取得する（任意・非致命的）。
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) get_output_device: Option<GetOutputDeviceFn>,
    /// 全デバイスのトラッキング姿勢を取得する。
    pub(super) get_poses: GetDeviceToAbsoluteTrackingPoseFn,
    /// ロール（左右手）に対応するデバイス番号を取得する。
    pub(super) get_controller_index: GetTrackedDeviceIndexForControllerRoleFn,
    /// デバイスの文字列プロパティを取得する。
    pub(super) get_string_property: GetStringTrackedDevicePropertyFn,
    /// システムイベントキューから次のイベントを取り出す（`VREvent_Quit` 検知用・任意）。
    pub(super) poll_next_event: Option<PollNextEventFn>,
    /// コントローラ入力状態を取得する。
    pub(super) get_controller_state: GetControllerStateFn,
    /// コントローラへ触覚パルスを送る。
    pub(super) trigger_haptic: TriggerHapticPulseFn,
}

/// コントローラ先端部品の姿勢取得に使う `IVRRenderModels` の関数群。
pub(super) struct RenderModelsApi {
    /// 描画モデル部品（`tip` 等）の相対姿勢を取得する。
    pub(super) get_component_state: GetComponentStateFn,
}

/// 解決済みの `IVROverlay` 関数ポインタ群。
pub(super) struct OverlayApi {
    /// 既存オーバーレイをキーで検索する。
    pub(super) find_overlay: FindOverlayFn,
    /// 新規オーバーレイを作成する。
    pub(super) create_overlay: CreateOverlayFn,
    /// オーバーレイを破棄する。
    pub(super) destroy_overlay: DestroyOverlayFn,
    /// オーバーレイフラグを設定する。
    pub(super) set_flag: SetOverlayFlagFn,
    /// オーバーレイ不透明度を設定する。
    pub(super) set_alpha: SetOverlayAlphaFn,
    /// オーバーレイ描画優先度を設定する。
    pub(super) set_sort_order: SetOverlaySortOrderFn,
    /// オーバーレイ横幅 [m] を設定する。
    pub(super) set_width: SetOverlayWidthInMetersFn,
    /// オーバーレイテクスチャ UV 範囲を設定する。
    pub(super) set_texture_bounds: SetOverlayTextureBoundsFn,
    /// デバイス相対姿勢を設定する。
    pub(super) set_transform_relative: SetOverlayTransformTrackedDeviceRelativeFn,
    /// オーバーレイを表示する。
    pub(super) show: ShowOverlayFn,
    /// オーバーレイを非表示にする。
    pub(super) hide: HideOverlayFn,
    /// オーバーレイイベントキューから次のイベントを取り出す（任意・非致命的）。
    pub(super) poll_next_overlay_event: Option<PollNextOverlayEventFn>,
    /// 入力方式を設定する。
    pub(super) set_input_method: SetOverlayInputMethodFn,
    /// GPU テクスチャを設定する。
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) set_texture: SetOverlayTextureFn,
    /// 割り当て済み GPU テクスチャ参照を解除する。
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) clear_texture: ClearOverlayTextureFn,
    /// 生 RGBA バッファをアップロードする。
    pub(super) set_raw: SetOverlayRawFn,
}
