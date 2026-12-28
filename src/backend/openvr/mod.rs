//! `libloading` による SteamVR / OpenVR C-API 動的ロードバックエンド。
//!
//! すべての `unsafe` FFI 呼び出しを本モジュール内に隔離する。
//! `openvr_api.dll` が見つからない場合でも、SteamVR が標準インストールする
//! `vrclient_x64.dll`（`openvrpaths.vrpath` から自動検出）を直接ロードして動作する。

#[cfg(not(target_pointer_width = "64"))]
compile_error!("toolkit-vr OpenVR FFI requires a 64-bit target");

mod abi;
mod connect;
mod discovery;
mod ops;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use libloading::Library;

use abi::{
    ClientCoreCleanupFn, HmdMatrix34, OverlayApi, RenderModelsApi, SystemApi, TrackedDevicePose,
    VrShutdownInternalFn, VrTextureBounds,
};
use connect::connect_openvr;
#[cfg(test)]
use connect::{resolve_overlay_api, resolve_system_api};
pub use discovery::is_steamvr_running;
#[cfg(target_os = "windows")]
pub(super) use discovery::load_system_library;
#[cfg(test)]
use discovery::*;
use ops::{
    MAX_OVERLAY_EVENTS_PER_TICK, SlotAppearanceCache, apply_default_overlay_flags,
    apply_overlay_flag_best_effort, check_overlay_err, drain_overlay_events_with,
    drain_system_events_with, ensure_aux_overlay, extract_valid_pose, pointer_pose_from_tip,
    probe_overlay_exists, read_trigger_value, set_aux_appearance, set_aux_pose, to_cstring,
    valid_device_index,
};
#[cfg(windows)]
use ops::{TextureSlot, upload_via_gpu_texture};

use crate::backend::{OverlayBackend, OverlaySlot, TrackingSnapshot};
use crate::error::OverlayError;
use crate::math::Mat34;

/// `EVRApplicationType::VRApplication_Overlay`
pub(super) const VR_APPLICATION_OVERLAY: i32 = 2;

/// `ETrackingUniverseOrigin::TrackingUniverseStanding`
const TRACKING_UNIVERSE_STANDING: i32 = 1;

/// `ETrackedControllerRole::TrackedControllerRole_LeftHand`
const CONTROLLER_ROLE_LEFT: i32 = 1;

/// `ETrackedControllerRole::TrackedControllerRole_RightHand`
const CONTROLLER_ROLE_RIGHT: i32 = 2;

/// OpenVR 最大トラッキングデバイス数 (`k_unMaxTrackedDeviceCount`)。
pub(super) const MAX_TRACKED_DEVICES: usize = 64;

/// HMD の固定デバイスインデックス (`k_unTrackedDeviceIndex_Hmd`)。
const HMD_DEVICE_INDEX: usize = 0;

/// 無効なデバイスインデックス (`k_unTrackedDeviceIndexInvalid`)。
pub(super) const INVALID_DEVICE_INDEX: u32 = 0xFFFF_FFFF;

/// 無効なオーバーレイハンドル (`k_ulOverlayHandleInvalid`)。
pub(super) const INVALID_OVERLAY_HANDLE: u64 = 0;

/// `VROverlayInputMethod::VROverlayInputMethod_None`（レーザーマウス入力を受け付けない）。
pub(super) const VR_OVERLAY_INPUT_METHOD_NONE: i32 = 0;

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

pub(super) enum RuntimeTransport {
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
pub(super) struct SessionActiveGuard;

impl SessionActiveGuard {
    pub(super) fn acquire() -> Result<Self, OverlayError> {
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
pub(super) const TIP_REFRESH_INTERVAL: Duration = Duration::from_secs(3);

/// デバイス 1 台分のコントローラ先端部品の相対姿勢キャッシュ。
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TipCacheEntry {
    /// デバイス基準の先端部品姿勢（取得できなかった場合は `None`）
    pub(super) local: Option<Mat34>,
    /// 最後に取得を試みた時刻
    pub(super) checked_at: Option<Instant>,
}

/// 全 3 オーバーレイスロットで単一 D3D11 デバイスを共有する GPU テクスチャプール。
///
/// Windows では各スロットの D3D11 テクスチャを `SetOverlayTexture` へ渡し、
/// 使えない環境や受け付けないランタイムでは `SetOverlayRaw` へ切り替える。
#[derive(Default)]
pub(super) struct GpuTexturePool {
    // 重要: すべての ID3D11Texture2D を先に Release してから ID3D11Device と d3d11.dll を解放する。
    #[cfg(windows)]
    pub(super) main: super::d3d11::D3d11TextureSlot,
    #[cfg(windows)]
    pub(super) info: super::d3d11::D3d11TextureSlot,
    #[cfg(windows)]
    pub(super) cursor: super::d3d11::D3d11TextureSlot,
    #[cfg(windows)]
    pub(super) device: Option<super::d3d11::D3d11Device>,
    /// D3D11 デバイス作成不能等で GPU テクスチャ経路全体を無効化したか
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) disabled: bool,
    /// スロット単位で GPU テクスチャ経路を無効化したか `[Main, Info, Cursor]`
    #[cfg(windows)]
    pub(super) slot_disabled: [bool; 3],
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
    /// 補助オーバーレイ（Cursor / Info）の直近適用済み外観キャッシュ
    aux_appearance: [SlotAppearanceCache; 2],
    /// デバイス番号ごとのコントローラ先端部品の相対姿勢キャッシュ
    tip_cache: [TipCacheEntry; MAX_TRACKED_DEVICES],
    /// 全 3 オーバーレイスロット共有の GPU テクスチャプール
    gpu_textures: GpuTexturePool,
    /// `IVRSystem::PollNextEvent` で終了要求イベントを検知したか
    quit_requested: bool,
    // 重要: 最後に宣言することで `Drop::drop` による終了処理と `transport`（DLL 解放）が
    // 完了した後に排他フラグを解放する。
    _active_guard: SessionActiveGuard,
}

// SAFETY: `OpenVrSession` と内部の `D3d11Device` / `ID3D11DeviceContext` は、
// 単一の専用ワーカースレッドからのみ生成・利用・破棄される（クロススレッド共有しない）。
unsafe impl Send for OpenVrSession {}

impl Drop for OpenVrSession {
    fn drop(&mut self) {
        for handle_ref in [
            &mut self.info_handle,
            &mut self.cursor_handle,
            &mut self.overlay_handle,
        ] {
            if *handle_ref != INVALID_OVERLAY_HANDLE {
                // SAFETY: 全 3 ハンドルとも破棄前に GPU テクスチャ参照を明示解除し、続いて破棄する。
                unsafe {
                    let _ = (self.overlay.clear_texture)(*handle_ref);
                    let _ = (self.overlay.destroy_overlay)(*handle_ref);
                }
                *handle_ref = INVALID_OVERLAY_HANDLE;
            }
        }
        // 全オーバーレイの参照を解除したあと、ランタイム終了前に GPU リソースを解放する。
        self.gpu_textures = GpuTexturePool::default();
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
            .map_or_else(|| "OpenVR (未接続)".to_string(), |s| s.label.clone())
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
        let code = unsafe { create_fn(key_c.as_ptr(), name_c.as_ptr(), &raw mut handle) };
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
        let bounds_code = unsafe { (sess.overlay.set_texture_bounds)(handle, &raw const bounds) };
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
        let (left_raw, right_raw) = unsafe {
            (
                (sess.system.get_controller_index)(CONTROLLER_ROLE_LEFT),
                (sess.system.get_controller_index)(CONTROLLER_ROLE_RIGHT),
            )
        };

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
            (sess.overlay.set_transform_relative)(sess.overlay_handle, device_index, &raw const mat)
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
        let code =
            unsafe { (sess.overlay.set_texture_bounds)(sess.overlay_handle, &raw const bounds) };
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
        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4));
        if expected_len != Some(rgba.len()) {
            return Err(OverlayError::Render(
                "RGBA バッファ長が寸法と一致しません".into(),
            ));
        }
        #[cfg(windows)]
        if upload_via_gpu_texture(
            sess,
            TextureSlot::Main,
            sess.overlay_handle,
            width,
            height,
            rgba,
        ) {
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

    fn ensure_slot_overlay(
        &mut self,
        slot: OverlaySlot,
        key: &str,
        name: &str,
    ) -> Result<bool, OverlayError> {
        let Some(sess) = self.session.as_mut() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        ensure_aux_overlay(sess, slot, key, name)
    }

    fn set_slot_appearance(
        &mut self,
        slot: OverlaySlot,
        width: u32,
        height: u32,
        rgba: &[u8],
        width_m: f32,
        sort_order: u32,
    ) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_mut() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        set_aux_appearance(sess, slot, width, height, rgba, width_m, sort_order)
    }

    fn set_slot_pose(
        &mut self,
        slot: OverlaySlot,
        device_index: u32,
        transform: Option<&Mat34>,
    ) -> Result<(), OverlayError> {
        let Some(sess) = self.session.as_mut() else {
            return Err(OverlayError::RuntimeNotFound("未接続".to_string()));
        };
        set_aux_pose(sess, slot, device_index, transform)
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

    fn drain_events(&mut self) -> usize {
        let Some(sess) = self.session.as_mut() else {
            return 0;
        };
        let mut total = 0_usize;
        if let Some(poll_sys) = sess.system.poll_next_event {
            let (sys_drained, quit) =
                drain_system_events_with(poll_sys, MAX_OVERLAY_EVENTS_PER_TICK);
            total += sys_drained;
            if quit {
                sess.quit_requested = true;
            }
        }
        if let Some(poll_fn) = sess.overlay.poll_next_overlay_event {
            for handle in [sess.overlay_handle, sess.cursor_handle, sess.info_handle] {
                total += drain_overlay_events_with(poll_fn, handle, MAX_OVERLAY_EVENTS_PER_TICK);
            }
        }
        total
    }

    fn is_runtime_available(&self) -> bool {
        is_steamvr_running()
    }

    fn take_quit_requested(&mut self) -> bool {
        let Some(sess) = self.session.as_mut() else {
            return false;
        };
        std::mem::take(&mut sess.quit_requested)
    }
}

#[cfg(test)]
mod tests;
