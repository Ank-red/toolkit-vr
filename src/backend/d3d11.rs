//! パネル画像を OpenVR へ GPU テクスチャとして渡すための最小限の Direct3D 11 ラッパー（Windows 専用）。
//!
//! `SetOverlayRaw` は呼び出しのたびにランタイム側で新しいテクスチャを作り直すため、
//! 更新が続くと表示が一瞬消えたり更新が反映されなくなったりする。
//! ここでは `d3d11.dll` を実行時に読み込み、2 枚のテクスチャへ交互に書き込んで
//! `SetOverlayTexture` へ渡せるようにする（追加の依存クレートは使わない）。

use std::ffi::c_void;
use std::path::Path;

use libloading::Library;

use super::openvr::load_system_library;

/// `D3D_DRIVER_TYPE_HARDWARE`
const D3D_DRIVER_TYPE_HARDWARE: i32 = 1;
/// `D3D11_SDK_VERSION`
const D3D11_SDK_VERSION: u32 = 7;
/// `DXGI_FORMAT_R8G8B8A8_UNORM`
const DXGI_FORMAT_R8G8B8A8_UNORM: u32 = 0x1c;
/// `D3D11_USAGE_DEFAULT`
const D3D11_USAGE_DEFAULT: u32 = 0;
/// `D3D11_BIND_SHADER_RESOURCE`
const D3D11_BIND_SHADER_RESOURCE: u32 = 0x8;

/// `IUnknown::Release` の vtable 位置。
const VTBL_RELEASE: usize = 2;
/// `ID3D11Device::CreateTexture2D` の vtable 位置。
const VTBL_DEVICE_CREATE_TEXTURE_2D: usize = 5;
/// `ID3D11DeviceContext::UpdateSubresource` の vtable 位置。
const VTBL_CONTEXT_UPDATE_SUBRESOURCE: usize = 48;
/// `ID3D11DeviceContext::Flush` の vtable 位置。
const VTBL_CONTEXT_FLUSH: usize = 111;

/// 交互に書き込むテクスチャの枚数。
const TEXTURE_COUNT: usize = 2;

type D3d11CreateDeviceFn = unsafe extern "system" fn(
    p_adapter: *mut c_void,
    driver_type: i32,
    software: *mut c_void,
    flags: u32,
    p_feature_levels: *const u32,
    feature_levels: u32,
    sdk_version: u32,
    pp_device: *mut *mut c_void,
    p_feature_level: *mut u32,
    pp_immediate_context: *mut *mut c_void,
) -> i32;
type ReleaseFn = unsafe extern "system" fn(this: *mut c_void) -> u32;
type CreateTexture2dFn = unsafe extern "system" fn(
    this: *mut c_void,
    p_desc: *const Texture2dDesc,
    p_initial_data: *const c_void,
    pp_texture: *mut *mut c_void,
) -> i32;
type UpdateSubresourceFn = unsafe extern "system" fn(
    this: *mut c_void,
    p_dst_resource: *mut c_void,
    dst_subresource: u32,
    p_dst_box: *const c_void,
    p_src_data: *const c_void,
    src_row_pitch: u32,
    src_depth_pitch: u32,
);
type FlushFn = unsafe extern "system" fn(this: *mut c_void);

/// `DXGI_SAMPLE_DESC`
#[repr(C)]
struct SampleDesc {
    count: u32,
    quality: u32,
}

/// `D3D11_TEXTURE2D_DESC`
#[repr(C)]
struct Texture2dDesc {
    width: u32,
    height: u32,
    mip_levels: u32,
    array_size: u32,
    format: u32,
    sample_desc: SampleDesc,
    usage: u32,
    bind_flags: u32,
    cpu_access_flags: u32,
    misc_flags: u32,
}

/// COM オブジェクトの vtable から指定位置の関数ポインタを読む。
///
/// # Safety
/// `obj` は有効な COM オブジェクトであり、`idx` はそのインタフェースの宣言順で正しい位置であること。
unsafe fn vtable_fn<T: Copy>(obj: *mut c_void, idx: usize) -> T {
    // SAFETY: COM オブジェクトの先頭ワードは vtable（関数ポインタ配列）へのポインタである。
    unsafe {
        let vtbl = *obj.cast::<*const *const c_void>();
        let raw = *vtbl.add(idx);
        std::mem::transmute_copy(&raw)
    }
}

/// COM オブジェクトの参照を 1 つ解放する。
///
/// # Safety
/// `obj` は NULL または有効な COM オブジェクトであること。
unsafe fn release(obj: *mut c_void) {
    if obj.is_null() {
        return;
    }
    // SAFETY: 呼び出し元が有効な COM オブジェクトであることを保証する。
    unsafe {
        let release_fn = vtable_fn::<ReleaseFn>(obj, VTBL_RELEASE);
        release_fn(obj);
    }
}

/// パネル画像用の単一 Direct3D 11 デバイスとイミディエイトコンテキスト。
///
/// 複数のオーバーレイスロット（[`D3d11TextureSlot`]）から共有して利用する。
pub(super) struct D3d11Device {
    device: *mut c_void,
    context: *mut c_void,
    // 重要: COM オブジェクトを解放した後に DLL を解放するため最後に宣言する。
    _lib: Library,
}

impl D3d11Device {
    /// ハードウェア D3D11 デバイスを作成する。作成できない環境ではエラーを返す。
    pub(super) fn new() -> Result<Self, String> {
        // SAFETY: System32 の d3d11.dll を安全な検索順序で読み込む。
        let lib = unsafe { load_system_library(Path::new("d3d11.dll")) }
            .map_err(|e| format!("d3d11.dll を読み込めません: {e}"))?;
        // SAFETY: d3d11.dll が公開する `D3D11CreateDevice` を解決する。
        let create_device: D3d11CreateDeviceFn = unsafe {
            *lib.get::<D3d11CreateDeviceFn>(b"D3D11CreateDevice\0")
                .map_err(|e| format!("D3D11CreateDevice を解決できません: {e}"))?
        };
        let mut device = std::ptr::null_mut();
        let mut context = std::ptr::null_mut();
        let mut feature_level = 0_u32;
        // SAFETY: 既定アダプタ・ハードウェアドライバで D3D11 デバイスを作成する。
        let hr = unsafe {
            create_device(
                std::ptr::null_mut(),
                D3D_DRIVER_TYPE_HARDWARE,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
                0,
                D3D11_SDK_VERSION,
                &mut device,
                &mut feature_level,
                &mut context,
            )
        };
        if hr < 0 || device.is_null() || context.is_null() {
            // SAFETY: 取得できたものだけを解放する。
            unsafe {
                release(context);
                release(device);
            }
            return Err(format!("D3D11CreateDevice が失敗しました (0x{hr:08x})"));
        }
        Ok(Self {
            device,
            context,
            _lib: lib,
        })
    }

    fn create_texture(&self, width: u32, height: u32) -> Result<*mut c_void, String> {
        let desc = Texture2dDesc {
            width,
            height,
            mip_levels: 1,
            array_size: 1,
            format: DXGI_FORMAT_R8G8B8A8_UNORM,
            sample_desc: SampleDesc {
                count: 1,
                quality: 0,
            },
            usage: D3D11_USAGE_DEFAULT,
            bind_flags: D3D11_BIND_SHADER_RESOURCE,
            cpu_access_flags: 0,
            misc_flags: 0,
        };
        let mut texture = std::ptr::null_mut();
        // SAFETY: 有効なデバイスに対し、初期データなしでテクスチャを作成する。
        let hr = unsafe {
            let create = vtable_fn::<CreateTexture2dFn>(self.device, VTBL_DEVICE_CREATE_TEXTURE_2D);
            create(self.device, &desc, std::ptr::null(), &mut texture)
        };
        if hr < 0 || texture.is_null() {
            return Err(format!("CreateTexture2D が失敗しました (0x{hr:08x})"));
        }
        Ok(texture)
    }

    fn update_and_flush(&self, texture: *mut c_void, width: u32, rgba: &[u8]) {
        // SAFETY: 有効なデバイスコンテキストとテクスチャに、寸法どおりの連続 RGBA を書き込む。
        unsafe {
            let update =
                vtable_fn::<UpdateSubresourceFn>(self.context, VTBL_CONTEXT_UPDATE_SUBRESOURCE);
            update(
                self.context,
                texture,
                0,
                std::ptr::null(),
                rgba.as_ptr().cast::<c_void>(),
                width * 4,
                0,
            );
            let flush = vtable_fn::<FlushFn>(self.context, VTBL_CONTEXT_FLUSH);
            flush(self.context);
        }
    }
}

impl Drop for D3d11Device {
    fn drop(&mut self) {
        // SAFETY: 自身が作成したデバイスコンテキストとデバイスを context -> device の順で解放する。
        // `_lib` は本 `drop` 完了後に自動解放される。
        unsafe {
            release(self.context);
            release(self.device);
        }
        self.context = std::ptr::null_mut();
        self.device = std::ptr::null_mut();
    }
}

/// オーバーレイスロット 1 本分の交互書き込み用 D3D11 テクスチャ組（ダブルバッファ）。
///
/// 重要: 保持する `ID3D11Texture2D` は必ず共有元の [`D3d11Device`] より先に破棄すること。
pub(super) struct D3d11TextureSlot {
    textures: [*mut c_void; TEXTURE_COUNT],
    size: (u32, u32),
    next: usize,
}

impl Default for D3d11TextureSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl D3d11TextureSlot {
    /// 未確保状態のテクスチャスロットを作成する。
    pub(super) const fn new() -> Self {
        Self {
            textures: [std::ptr::null_mut(); TEXTURE_COUNT],
            size: (0, 0),
            next: 0,
        }
    }

    /// 現在の確保済みテクスチャ寸法 `(width, height)` を返す（未確保時は `(0, 0)`）。
    pub(super) const fn size(&self) -> (u32, u32) {
        self.size
    }

    /// RGBA 画像を次のテクスチャへ書き込み、そのテクスチャ（`ID3D11Texture2D*`）を返す。
    ///
    /// 寸法変更時は新テクスチャ 2 枚の確保がすべて成功してから旧 2 枚を解放する。
    pub(super) fn write(
        &mut self,
        dev: &D3d11Device,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<*mut c_void, String> {
        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4));
        if expected_len != Some(rgba.len()) || width == 0 || height == 0 {
            return Err("RGBA バッファ長が寸法と一致しません".to_string());
        }
        if self.size != (width, height) {
            let mut new_textures = [std::ptr::null_mut(); TEXTURE_COUNT];
            for slot in &mut new_textures {
                match dev.create_texture(width, height) {
                    Ok(tex) => *slot = tex,
                    Err(e) => {
                        for created in new_textures {
                            // SAFETY: 直前に自身が作成したテクスチャのみを解放する。
                            unsafe { release(created) };
                        }
                        return Err(e);
                    }
                }
            }
            self.release_textures();
            self.textures = new_textures;
            self.size = (width, height);
            self.next = 0;
        }
        let texture = self.textures[self.next];
        dev.update_and_flush(texture, width, rgba);
        self.next = (self.next + 1) % TEXTURE_COUNT;
        Ok(texture)
    }

    /// 確保済みのテクスチャ 2 枚を解放し、未確保状態に戻す。
    pub(super) fn release_textures(&mut self) {
        for slot in &mut self.textures {
            // SAFETY: 自身が作成したテクスチャのみを解放する。
            unsafe { release(*slot) };
            *slot = std::ptr::null_mut();
        }
        self.size = (0, 0);
        self.next = 0;
    }
}

impl Drop for D3d11TextureSlot {
    fn drop(&mut self) {
        self.release_textures();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_desc_matches_d3d11_layout() {
        assert_eq!(std::mem::size_of::<SampleDesc>(), 8);
        assert_eq!(std::mem::size_of::<Texture2dDesc>(), 44);
    }

    #[test]
    fn writes_alternate_between_two_textures_when_a_device_is_available() {
        // GPU のない CI 環境ではデバイスを作れないため、その場合は検証を省略する
        let dev = match D3d11Device::new() {
            Ok(dev) => dev,
            Err(e) => {
                eprintln!("D3D11 デバイスを作れないため検証を省略します: {e}");
                return;
            }
        };
        let mut slot = D3d11TextureSlot::new();
        let rgba = vec![255_u8; 8 * 4 * 4];
        let first = slot.write(&dev, 8, 4, &rgba).expect("first write");
        let second = slot.write(&dev, 8, 4, &rgba).expect("second write");
        let third = slot.write(&dev, 8, 4, &rgba).expect("third write");
        assert_ne!(first, second);
        assert_eq!(first, third);
        assert!(slot.write(&dev, 8, 4, &rgba[..10]).is_err());
    }

    #[test]
    fn shared_device_drives_three_independent_slots_with_resize() {
        // GPU のない CI 環境ではデバイスを作れないため、その場合は検証を省略する
        let dev = match D3d11Device::new() {
            Ok(dev) => dev,
            Err(e) => {
                eprintln!("D3D11 デバイスを作れないため検証を省略します: {e}");
                return;
            }
        };
        let mut main_slot = D3d11TextureSlot::new();
        let mut info_slot = D3d11TextureSlot::new();
        let mut cursor_slot = D3d11TextureSlot::new();

        let main_rgba = vec![200_u8; 512 * 484 * 4];
        let info_rgba = vec![150_u8; 512 * 642 * 4];
        let cursor_rgba = vec![255_u8; 28 * 28 * 4];

        let m1 = main_slot
            .write(&dev, 512, 484, &main_rgba)
            .expect("main write 1");
        let m2 = main_slot
            .write(&dev, 512, 484, &main_rgba)
            .expect("main write 2");
        let i1 = info_slot
            .write(&dev, 512, 642, &info_rgba)
            .expect("info write 1");
        let i2 = info_slot
            .write(&dev, 512, 642, &info_rgba)
            .expect("info write 2");
        let c1 = cursor_slot
            .write(&dev, 28, 28, &cursor_rgba)
            .expect("cursor write 1");
        let c2 = cursor_slot
            .write(&dev, 28, 28, &cursor_rgba)
            .expect("cursor write 2");

        // 各スロットのダブルバッファは独立し、6 枚のポインタがすべて異なること
        let all = [m1, m2, i1, i2, c1, c2];
        for (idx, a) in all.iter().enumerate() {
            for b in &all[idx + 1..] {
                assert_ne!(a, b);
            }
        }
        assert_eq!(main_slot.size(), (512, 484));
        assert_eq!(info_slot.size(), (512, 642));
        assert_eq!(cursor_slot.size(), (28, 28));

        // info スロットをリサイズしても他スロットのサイズと交互バッファが維持されること
        let resized_rgba = vec![100_u8; 512 * 320 * 4];
        let ir1 = info_slot
            .write(&dev, 512, 320, &resized_rgba)
            .expect("info resize 1");
        let ir2 = info_slot
            .write(&dev, 512, 320, &resized_rgba)
            .expect("info resize 2");
        assert_ne!(ir1, ir2);
        assert_eq!(info_slot.size(), (512, 320));
        assert_eq!(main_slot.size(), (512, 484));
        assert_eq!(cursor_slot.size(), (28, 28));
        assert_eq!(
            main_slot
                .write(&dev, 512, 484, &main_rgba)
                .expect("main write 3"),
            m1
        );
        assert_eq!(
            cursor_slot
                .write(&dev, 28, 28, &cursor_rgba)
                .expect("cursor write 3"),
            c1
        );

        // 明示的にスロットをデバイスより先に破棄して安全な解放を確認する
        drop(cursor_slot);
        drop(info_slot);
        drop(main_slot);
        drop(dev);
    }
}
