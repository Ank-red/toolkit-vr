//! OpenVR ランタイム（`openvr_api.dll` / `vrclient_x64.dll`）への動的接続および `FnTable` 解決。

use std::ffi::{CString, c_void};
use std::path::Path;

use super::abi::{
    ClearOverlayTextureFn, CreateOverlayFn, DestroyOverlayFn, FindOverlayFn, GetComponentStateFn,
    GetControllerStateFn, GetDeviceToAbsoluteTrackingPoseFn, GetDxgiOutputInfoFn,
    GetOutputDeviceFn, GetStringTrackedDevicePropertyFn, GetTrackedDeviceIndexForControllerRoleFn,
    HideOverlayFn, OVERLAY_SLOTS_027, OVERLAY_SLOTS_028, OverlayApi, PollNextEventFn,
    PollNextOverlayEventFn, RENDER_MODELS_GET_COMPONENT_STATE_SLOT, RENDER_MODELS_VERSION,
    RenderModelsApi, SYSTEM_SLOTS_022, SYSTEM_SLOTS_026, SetOverlayAlphaFn, SetOverlayFlagFn,
    SetOverlayInputMethodFn, SetOverlayRawFn, SetOverlaySortOrderFn, SetOverlayTextureBoundsFn,
    SetOverlayTextureFn, SetOverlayTransformTrackedDeviceRelativeFn, SetOverlayWidthInMetersFn,
    ShowOverlayFn, SystemApi, TriggerHapticPulseFn, VrClientCoreFactoryFn, VrClientCoreVtable,
    VrGetGenericInterfaceFn, VrInitInternalFn, VrShutdownInternalFn,
};
use super::discovery::{
    CandidateKind, build_runtime_candidates, describe_init_error, is_unc_or_network_path,
    load_dynamic_library, validate_dll_path,
};
use super::ops::SlotAppearanceCache;
use super::{
    GpuTexturePool, INVALID_OVERLAY_HANDLE, MAX_TRACKED_DEVICES, OpenVrSession, RuntimeTransport,
    SessionActiveGuard, TipCacheEntry, VR_APPLICATION_OVERLAY,
};
use crate::error::OverlayError;

pub(super) struct OpenVrSessionParts {
    label: String,
    transport: RuntimeTransport,
    system: SystemApi,
    overlay: OverlayApi,
    render_models: Option<RenderModelsApi>,
}

/// `openvr_api.dll` または SteamVR の `vrclient_x64.dll` へ動的接続する。
pub(super) fn connect_openvr(dll_override: Option<&str>) -> Result<OpenVrSession, OverlayError> {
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
                    aux_appearance: [SlotAppearanceCache::default(); 2],
                    tip_cache: [TipCacheEntry::default(); MAX_TRACKED_DEVICES],
                    gpu_textures: GpuTexturePool::default(),
                    quit_requested: false,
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

    // SAFETY: ロード済み OpenVR 動的ライブラリ（セッション終了まで `_lib` として保持）から公式 C ABI 関数シンボルを解決する。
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
    let _token = unsafe { init_fn(&raw mut init_err, VR_APPLICATION_OVERLAY) };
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
        let ptr = unsafe { get_iface_fn(c_name.as_ptr(), &raw mut err) };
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

    // SAFETY: ロード済み vrclient 動的ライブラリ（セッション終了まで `_lib` として保持）から `VRClientCoreFactory` シンボルを解決する。
    let factory_fn: VrClientCoreFactoryFn = unsafe {
        let sym = lib
            .get::<VrClientCoreFactoryFn>(b"VRClientCoreFactory\0")
            .map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))?;
        *sym
    };

    let core_ver = c"IVRClientCore_003";
    let mut factory_err = 0_i32;
    // SAFETY: `IVRClientCore_003` インスタンスを取得する。
    let core_ptr = unsafe { factory_fn(core_ver.as_ptr(), &raw mut factory_err) };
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
        let ptr = unsafe { get_iface_fn(core_ptr, c_name.as_ptr(), &raw mut err) };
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

pub(super) fn resolve_system_api<F>(resolver: &F) -> Result<(SystemApi, &'static str), OverlayError>
where
    F: Fn(&str) -> Result<*const *const c_void, i32>,
{
    let mut last_code = -1;
    for slots in [SYSTEM_SLOTS_026, SYSTEM_SLOTS_022] {
        match resolver(slots.version) {
            Ok(table) => {
                // SAFETY: 要求バージョンと一致する検証済みスロット番号から関数ポインタを読む。
                let api = unsafe {
                    // アダプタヒント取得は補助機能のため、互換ランタイムで NULL でも接続継続する。
                    let get_dxgi_output_info =
                        load_fn_slot::<GetDxgiOutputInfoFn>(table, slots.get_dxgi_output_info).ok();
                    let get_output_device =
                        load_fn_slot::<GetOutputDeviceFn>(table, slots.get_output_device).ok();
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
                    // システムイベント排出は終了通知保護用であり、互換ランタイムで NULL でも接続継続する。
                    let poll_next_event =
                        load_fn_slot::<PollNextEventFn>(table, slots.poll_next_event).ok();
                    let get_controller_state =
                        load_fn_slot::<GetControllerStateFn>(table, slots.get_controller_state)?;
                    let trigger_haptic =
                        load_fn_slot::<TriggerHapticPulseFn>(table, slots.trigger_haptic_pulse)?;
                    SystemApi {
                        get_dxgi_output_info,
                        get_output_device,
                        get_poses,
                        get_controller_index,
                        get_string_property,
                        poll_next_event,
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

pub(super) fn resolve_overlay_api<F>(
    resolver: &F,
) -> Result<(OverlayApi, &'static str), OverlayError>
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
                    // イベント排出は補助保護のため、互換ランタイムで NULL でも接続継続する。
                    let poll_next_overlay_event = load_fn_slot::<PollNextOverlayEventFn>(
                        table,
                        slots.poll_next_overlay_event,
                    )
                    .ok();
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
                        poll_next_overlay_event,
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

/// `FnTable` 配列の指定スロットから非 NULL 関数ポインタを読み出す。
///
/// # Safety
/// `table` は要求した OpenVR インタフェースバージョンと一致する有効な `FnTable` であること。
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
