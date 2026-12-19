//! OpenVR 補助オーバーレイ・先端部品キャッシュ・GPU テクスチャ転送・低レベルヘルパー。

use std::ffi::{CString, c_char, c_void};
use std::time::Instant;

use super::abi::*;
use super::{
    INVALID_DEVICE_INDEX, INVALID_OVERLAY_HANDLE, MAX_TRACKED_DEVICES, OpenVrSession,
    TIP_REFRESH_INTERVAL, VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION,
    VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS, VR_OVERLAY_INPUT_METHOD_NONE,
};
use crate::backend::OverlaySlot;
use crate::error::OverlayError;
use crate::math::Mat34;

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
        unsafe { (sess.overlay.create_overlay)(key_c.as_ptr(), name_c.as_ptr(), &mut handle) };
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
    // SAFETY: 作成したばかりの有効なハンドルに対し入力方式を設定する。
    let input_code =
        unsafe { (sess.overlay.set_input_method)(handle, VR_OVERLAY_INPUT_METHOD_NONE) };
    check_overlay_err("SetOverlayInputMethod", input_code)?;
    apply_default_overlay_flags_with(sess.overlay.set_flag, handle);
    Ok(true)
}

/// 補助オーバーレイの画像・横幅・描画優先度を設定する。ハンドルが無効な場合は何もしない。
pub(super) fn set_aux_appearance(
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
pub(super) fn read_trigger_value(sess: &OpenVrSession, device_index: u32) -> f32 {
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
pub(super) fn upload_via_gpu_texture(
    sess: &mut OpenVrSession,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> bool {
    let state = &mut sess.panel_texture;
    if state.disabled {
        return false;
    }
    if state.textures.is_none() {
        match super::super::d3d11::D3d11PanelTextures::new() {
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
    let err = unsafe { find_fn(c_key.as_ptr(), &mut handle) };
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
