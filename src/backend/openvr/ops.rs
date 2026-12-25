//! OpenVR 補助オーバーレイ・先端部品キャッシュ・GPU テクスチャ転送・低レベルヘルパー。

use std::ffi::{CString, c_char, c_void};
use std::time::Instant;

#[cfg(windows)]
use super::abi::{COLOR_SPACE_AUTO, TEXTURE_TYPE_DIRECTX, VrTexture};
use super::abi::{
    COMPONENT_TIP, FindOverlayFn, GetComponentStateFn, GetStringTrackedDevicePropertyFn,
    HmdMatrix34, PROP_RENDER_MODEL_NAME_STRING, PollNextEventFn, PollNextOverlayEventFn,
    RENDER_MODEL_NAME_BUF, RenderModelComponentState, RenderModelControllerModeState,
    SetOverlayFlagFn, TrackedDevicePose, VR_EVENT_DRIVER_REQUESTED_QUIT, VR_EVENT_PROCESS_QUIT,
    VR_EVENT_QUIT, VrControllerState, VrEvent, VrTextureBounds, trigger_value_from_state,
};
use super::{
    INVALID_DEVICE_INDEX, INVALID_OVERLAY_HANDLE, MAX_TRACKED_DEVICES, OpenVrSession,
    TIP_REFRESH_INTERVAL, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION,
    VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS, VR_OVERLAY_INPUT_METHOD_NONE,
};
use crate::backend::OverlaySlot;
use crate::error::OverlayError;
use crate::math::Mat34;

/// 内部の GPU テクスチャスロット識別子（全 3 オーバーレイで共有プールを使う）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) enum TextureSlot {
    /// メインパネル（腕時計／視界固定ボタン群）。
    Main,
    /// 視界固定時の情報欄。
    Info,
    /// 光線カーソル専用オーバーレイ。
    Cursor,
}

#[cfg(windows)]
impl TextureSlot {
    const fn index(self) -> usize {
        match self {
            Self::Main => 0,
            Self::Info => 1,
            Self::Cursor => 2,
        }
    }
}

/// 補助オーバーレイごとの前回適用済み外観キャッシュ `(width_m.to_bits(), sort_order)`。
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SlotAppearanceCache {
    width_bits: Option<u32>,
    sort_order: Option<u32>,
}

/// 補助オーバーレイスロットの配列添字を返す。
const fn aux_slot_index(slot: OverlaySlot) -> usize {
    match slot {
        OverlaySlot::Cursor => 0,
        OverlaySlot::Info => 1,
    }
}

/// セッションが保持する指定スロットの `(ハンドル, 表示中か)` への可変参照を返す。
pub(super) fn aux_slot_mut(sess: &mut OpenVrSession, slot: OverlaySlot) -> (&mut u64, &mut bool) {
    match slot {
        OverlaySlot::Cursor => (&mut sess.cursor_handle, &mut sess.cursor_shown),
        OverlaySlot::Info => (&mut sess.info_handle, &mut sess.info_shown),
    }
}

/// 補助オーバーレイを作成する（既に存在する場合は再利用）。
pub(super) fn ensure_aux_overlay(
    sess: &mut OpenVrSession,
    slot: OverlaySlot,
    key: &str,
    name: &str,
) -> Result<bool, OverlayError> {
    if *aux_slot_mut(sess, slot).0 != INVALID_OVERLAY_HANDLE {
        return Ok(true);
    }
    let key_c = to_cstring(key)?;
    let name_c = to_cstring(name)?;
    let mut handle = INVALID_OVERLAY_HANDLE;
    // SAFETY: NUL 終端文字列と有効な出力ポインタを渡す。
    let code =
        unsafe { (sess.overlay.create_overlay)(key_c.as_ptr(), name_c.as_ptr(), &raw mut handle) };
    if code != 0 {
        return Err(OverlayError::OpenVrOverlay {
            op: "CreateOverlay",
            code,
        });
    }
    {
        let (slot_handle, slot_shown) = aux_slot_mut(sess, slot);
        *slot_handle = handle;
        *slot_shown = false;
    }
    sess.aux_appearance[aux_slot_index(slot)] = SlotAppearanceCache::default();
    // SAFETY: 作成したばかりの有効なハンドルに対し入力方式を設定する。
    let input_code =
        unsafe { (sess.overlay.set_input_method)(handle, VR_OVERLAY_INPUT_METHOD_NONE) };
    check_overlay_err("SetOverlayInputMethod", input_code)?;
    let bounds = VrTextureBounds {
        u_min: 0.0,
        v_min: 0.0,
        u_max: 1.0,
        v_max: 1.0,
    };
    // SAFETY: 作成したばかりの有効なハンドルに対し `VrTextureBounds` 参照を渡す。
    let bounds_code = unsafe { (sess.overlay.set_texture_bounds)(handle, &raw const bounds) };
    check_overlay_err("SetOverlayTextureBounds", bounds_code)?;
    apply_default_overlay_flags_with(sess.overlay.set_flag, handle);
    Ok(true)
}

/// 補助オーバーレイの画像・横幅・描画優先度を設定する。ハンドルが無効な場合は何もしない。
pub(super) fn set_aux_appearance(
    sess: &mut OpenVrSession,
    slot: OverlaySlot,
    width: u32,
    height: u32,
    rgba: &[u8],
    width_m: f32,
    sort_order: u32,
) -> Result<(), OverlayError> {
    let (handle, tex_slot) = match slot {
        OverlaySlot::Cursor => (sess.cursor_handle, TextureSlot::Cursor),
        OverlaySlot::Info => (sess.info_handle, TextureSlot::Info),
    };
    if handle == INVALID_OVERLAY_HANDLE {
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
    let cache_idx = aux_slot_index(slot);
    let width_bits = width_m.to_bits();
    if sess.aux_appearance[cache_idx].width_bits != Some(width_bits) {
        // SAFETY: 有効なオーバーレイハンドルと幅を渡す。
        let width_code = unsafe { (sess.overlay.set_width)(handle, width_m) };
        check_overlay_err("SetOverlayWidthInMeters", width_code)?;
        sess.aux_appearance[cache_idx].width_bits = Some(width_bits);
    }
    if sess.aux_appearance[cache_idx].sort_order != Some(sort_order) {
        // SAFETY: 有効なオーバーレイハンドルと優先度を渡す。
        let sort_code = unsafe { (sess.overlay.set_sort_order)(handle, sort_order) };
        check_overlay_err("SetOverlaySortOrder", sort_code)?;
        sess.aux_appearance[cache_idx].sort_order = Some(sort_order);
    }
    #[cfg(windows)]
    if upload_via_gpu_texture(sess, tex_slot, handle, width, height, rgba) {
        return Ok(());
    }
    #[cfg(not(windows))]
    let _ = tex_slot;
    // SAFETY: `rgba` は `width * height * 4` バイトの連続メモリであり同期的に読み取られる。
    let code =
        unsafe { (sess.overlay.set_raw)(handle, rgba.as_ptr().cast::<c_void>(), width, height, 4) };
    check_overlay_err("SetOverlayRaw", code)
}

/// 補助オーバーレイを指定デバイスの相対姿勢へ置いて表示する。`None` で非表示にする。
pub(super) fn set_aux_pose(
    sess: &mut OpenVrSession,
    slot: OverlaySlot,
    device_index: u32,
    transform: Option<&Mat34>,
) -> Result<(), OverlayError> {
    let hide_fn = sess.overlay.hide;
    let show_fn = sess.overlay.show;
    let set_transform_fn = sess.overlay.set_transform_relative;
    let (handle_ref, shown) = aux_slot_mut(sess, slot);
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
    let code = unsafe { set_transform_fn(handle, device_index, &raw const mat) };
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
pub(super) fn read_trigger_value(sess: &OpenVrSession, device_index: u32) -> f32 {
    let mut state = VrControllerState::default();
    let size = u32::try_from(std::mem::size_of::<VrControllerState>()).unwrap_or(u32::MAX);
    // SAFETY: 有効なデバイス番号・構造体ポインタ・構造体サイズを渡す。
    let ok = unsafe { (sess.system.get_controller_state)(device_index, &raw mut state, size) };
    if ok == 0 {
        return 0.0;
    }
    trigger_value_from_state(&state)
}

/// 1 ティック・1 オーバーレイハンドルあたりのイベント排出上限件数。
pub(super) const MAX_OVERLAY_EVENTS_PER_TICK: usize = 64;

/// イベント種別が SteamVR 終了要求に該当するか判定する。
pub(super) const fn is_quit_vr_event(event_type: u32) -> bool {
    matches!(
        event_type,
        VR_EVENT_QUIT | VR_EVENT_PROCESS_QUIT | VR_EVENT_DRIVER_REQUESTED_QUIT
    )
}

/// `IVRSystem::PollNextEvent` を上限件数付きで排出し、`(処理件数, 終了要求検知)` を返す。
pub(super) fn drain_system_events_with(
    poll_fn: PollNextEventFn,
    max_events: usize,
) -> (usize, bool) {
    if max_events == 0 {
        return (0, false);
    }
    let event_size = u32::try_from(std::mem::size_of::<VrEvent>()).unwrap_or(u32::MAX);
    let mut event = VrEvent::default();
    let mut drained = 0_usize;
    let mut quit_requested = false;
    for _ in 0..max_events {
        // SAFETY: 有効な `VrEvent` バッファと構造体サイズを渡す。
        let has_event = unsafe { poll_fn(&raw mut event, event_size) };
        if has_event == 0 {
            break;
        }
        if is_quit_vr_event(event.event_type) {
            quit_requested = true;
        }
        drained += 1;
    }
    (drained, quit_requested)
}

/// `PollNextOverlayEvent` を上限件数付きで呼び出し、内部イベントキューを排出する。
pub(super) fn drain_overlay_events_with(
    poll_fn: PollNextOverlayEventFn,
    handle: u64,
    max_events: usize,
) -> usize {
    if handle == INVALID_OVERLAY_HANDLE || max_events == 0 {
        return 0;
    }
    let event_size = u32::try_from(std::mem::size_of::<VrEvent>()).unwrap_or(u32::MAX);
    let mut event = VrEvent::default();
    let mut drained = 0_usize;
    for _ in 0..max_events {
        // SAFETY: 有効なオーバーレイハンドル、`VrEvent` バッファ、構造体サイズを渡す。
        let has_event = unsafe { poll_fn(handle, &raw mut event, event_size) };
        if has_event == 0 {
            break;
        }
        drained += 1;
    }
    drained
}

/// SteamVR が HMD 出力に利用中の GPU アダプタ識別ヒントを取得する。
#[cfg(windows)]
fn query_hmd_adapter_hint(sess: &OpenVrSession) -> super::super::d3d11::AdapterHint {
    let mut raw_luid = 0_u64;
    if let Some(get_output_device) = sess.system.get_output_device {
        // SAFETY: DirectX テクスチャ種別を指定し、出力先ポインタにアダプタ LUID を受け取る。
        unsafe {
            get_output_device(
                &raw mut raw_luid,
                TEXTURE_TYPE_DIRECTX,
                std::ptr::null_mut(),
            );
        }
    }
    let mut raw_index = -1_i32;
    if let Some(get_dxgi_output_info) = sess.system.get_dxgi_output_info {
        // SAFETY: 有効な `i32` 出力ポインタに DXGI アダプタインデックスを受け取る。
        unsafe {
            get_dxgi_output_info(&raw mut raw_index);
        }
    }
    super::super::d3d11::AdapterHint::from_raw(raw_luid, raw_index)
}

/// 指定スロットの画像を共有 D3D11 デバイスのテクスチャへ書き込み `SetOverlayTexture` で渡す。
///
/// 渡せた場合は `true`。初期化や受け渡しに失敗した場合は以後該当経路を使わず `false` を返す
/// （呼び出し元は `SetOverlayRaw` で送る）。
#[cfg(windows)]
pub(super) fn upload_via_gpu_texture(
    sess: &mut OpenVrSession,
    slot: TextureSlot,
    handle: u64,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> bool {
    let slot_idx = slot.index();
    let clear_texture = sess.overlay.clear_texture;
    let set_texture = sess.overlay.set_texture;
    let adapter_hint = sess
        .gpu_textures
        .device
        .is_none()
        .then(|| query_hmd_adapter_hint(sess));
    let pool = &mut sess.gpu_textures;
    if pool.disabled || pool.slot_disabled[slot_idx] {
        return false;
    }
    if pool.device.is_none() {
        let hint = adapter_hint.unwrap_or_default();
        match super::super::d3d11::D3d11Device::new_with_adapter_hint(hint) {
            Ok(dev) => pool.device = Some(dev),
            Err(e) => {
                eprintln!("[toolkit-vr] GPU テクスチャを使えないため従来方式で表示します: {e}");
                pool.disabled = true;
                return false;
            }
        }
    }
    let Some(dev) = pool.device.as_ref() else {
        return false;
    };
    let tex_slot = match slot {
        TextureSlot::Main => &mut pool.main,
        TextureSlot::Info => &mut pool.info,
        TextureSlot::Cursor => &mut pool.cursor,
    };
    let current_size = tex_slot.size();
    if current_size != (0, 0) && current_size != (width, height) {
        // SAFETY: リサイズで既存 D3D11 テクスチャを解放する前に、OpenVR 側の参照を明示解除する。
        let _ = unsafe { clear_texture(handle) };
    }
    let texture = match tex_slot.write(dev, width, height, rgba) {
        Ok(texture) => texture,
        Err(e) => {
            eprintln!(
                "[toolkit-vr] GPU テクスチャへの書き込みに失敗したため従来方式で表示します: {e}"
            );
            // SAFETY: D3D11 テクスチャを破棄する前に OpenVR 側の参照を解除する。
            let _ = unsafe { clear_texture(handle) };
            tex_slot.release_textures();
            pool.slot_disabled[slot_idx] = true;
            return false;
        }
    };
    let vr_texture = VrTexture {
        handle: texture,
        texture_type: TEXTURE_TYPE_DIRECTX,
        color_space: COLOR_SPACE_AUTO,
    };
    // SAFETY: 有効なオーバーレイハンドルと、生存中の D3D11 テクスチャを指す `Texture_t` を渡す。
    let code = unsafe { set_texture(handle, &raw const vr_texture) };
    if code != 0 {
        eprintln!(
            "[toolkit-vr] SetOverlayTexture がエラーコード {code} を返したため従来方式で表示します"
        );
        // SAFETY: D3D11 テクスチャを破棄する前に OpenVR 側の参照を解除する。
        let _ = unsafe { clear_texture(handle) };
        tex_slot.release_textures();
        pool.slot_disabled[slot_idx] = true;
        return false;
    }
    true
}

/// コントローラ先端部品（指す位置）のワールド姿勢を求める。取得できない場合は `None`。
pub(super) fn pointer_pose_from_tip(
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
        .is_some_and(|t| now.saturating_duration_since(t) < TIP_REFRESH_INTERVAL)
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
            &raw mut prop_err,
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
            &raw const controller_state,
            &raw const mode_state,
            &raw mut component,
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
pub(super) fn has_rotation(mat: &Mat34) -> bool {
    let sum: f32 = mat
        .m
        .iter()
        .flat_map(|row| row[..3].iter())
        .map(|v| v.abs())
        .sum();
    sum > 0.5
}

pub(super) fn apply_default_overlay_flags(sess: &OpenVrSession) {
    apply_default_overlay_flags_with(sess.overlay.set_flag, sess.overlay_handle);
}

pub(super) fn apply_default_overlay_flags_with(set_flag: SetOverlayFlagFn, overlay_handle: u64) {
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
pub(super) fn apply_overlay_flag_best_effort(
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

pub(super) fn to_cstring(value: &str) -> Result<CString, OverlayError> {
    CString::new(value)
        .map_err(|_| OverlayError::Manager("文字列に NUL 文字が含まれます".to_string()))
}

pub(super) fn probe_overlay_exists(find_fn: FindOverlayFn, key: &str) -> bool {
    let Ok(c_key) = CString::new(key) else {
        return false;
    };
    let mut handle = INVALID_OVERLAY_HANDLE;
    // SAFETY: 読み取り専用の `FindOverlay` 検索であり、既存オーバーレイを変更しない。
    let err = unsafe { find_fn(c_key.as_ptr(), &raw mut handle) };
    err == 0 && handle != INVALID_OVERLAY_HANDLE
}

pub(super) fn check_overlay_err(op: &'static str, code: i32) -> Result<(), OverlayError> {
    if code == 0 {
        Ok(())
    } else {
        Err(OverlayError::OpenVrOverlay { op, code })
    }
}

pub(super) fn valid_device_index(idx: u32) -> Option<u32> {
    if idx != INVALID_DEVICE_INDEX && (idx as usize) < MAX_TRACKED_DEVICES {
        Some(idx)
    } else {
        None
    }
}

pub(super) fn extract_valid_pose(poses: &[TrackedDevicePose], idx: usize) -> Option<Mat34> {
    let pose = poses.get(idx)?;
    if pose.device_is_connected != 0 && pose.pose_is_valid != 0 {
        Some(Mat34 {
            m: pose.device_to_absolute_tracking.m,
        })
    } else {
        None
    }
}
