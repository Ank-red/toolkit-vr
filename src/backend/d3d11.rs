//! パネル画像を OpenVR へ GPU テクスチャとして渡すための最小限の Direct3D 11 ラッパー（Windows 専用）。
//!
//! `SetOverlayRaw` は呼び出しのたびにランタイム側で新しいテクスチャを作り直すため、
//! 高頻度更新が続くと表示が一瞬消えたり更新が詰まったりする。
//! ここでは `d3d11.dll` / `dxgi.dll` を実行時に読み込み、以下を行う：
//!
//! - SteamVR（OpenVR）が HMD 出力に利用中の GPU アダプタ（DXGI LUID / インデックス）と
//!   同一アダプタ上で D3D11 デバイスを作成する（ハイブリッド GPU でのアダプタ跨ぎストール防止）。
//! - `ID3D10Multithread::SetMultithreadProtected(TRUE)` を有効化し、ランタイム側の参照と競合させない。
//! - 各オーバーレイスロットを 3 枚リングバッファ（トリプルバッファ）で運用し、
//!   SteamVR コンポジタ参照中のテクスチャ上書きブロックを解消する。
//!
//! 本モジュールは追加の依存クレートを使わず、`D3d11Device` は `!Send + !Sync` のまま
//! 単一の専用ワーカースレッドからのみ生成・利用・破棄される。

use std::ffi::c_void;
use std::path::Path;

use libloading::Library;

use super::openvr::load_system_library;

/// `D3D_DRIVER_TYPE_UNKNOWN`（明示的に `IDXGIAdapter` を指定するときに必須）。
const D3D_DRIVER_TYPE_UNKNOWN: i32 = 0;
/// `D3D_DRIVER_TYPE_HARDWARE`（既定アダプタへのフォールバック用）。
const D3D_DRIVER_TYPE_HARDWARE: i32 = 1;
/// `D3D11_SDK_VERSION`
const D3D11_SDK_VERSION: u32 = 7;
/// `DXGI_FORMAT_R8G8B8A8_UNORM`
const DXGI_FORMAT_R8G8B8A8_UNORM: u32 = 0x1c;
/// `D3D11_USAGE_DEFAULT`
const D3D11_USAGE_DEFAULT: u32 = 0;
/// `D3D11_BIND_SHADER_RESOURCE`
const D3D11_BIND_SHADER_RESOURCE: u32 = 0x8;
/// DXGI アダプタ列挙の上限ガード（無限ループ防止）。
const MAX_DXGI_ADAPTERS: u32 = 64;

/// `IUnknown::QueryInterface` の vtable 位置。
const VTBL_QUERY_INTERFACE: usize = 0;
/// `IUnknown::Release` の vtable 位置。
const VTBL_RELEASE: usize = 2;
/// `ID3D11Device::CreateTexture2D` の vtable 位置。
const VTBL_DEVICE_CREATE_TEXTURE_2D: usize = 5;
/// `ID3D11DeviceContext::UpdateSubresource` の vtable 位置。
const VTBL_CONTEXT_UPDATE_SUBRESOURCE: usize = 48;
/// `ID3D11DeviceContext::Flush` の vtable 位置。
const VTBL_CONTEXT_FLUSH: usize = 111;
/// `ID3D10Multithread::SetMultithreadProtected` の vtable 位置。
const VTBL_MT_SET_MULTITHREAD_PROTECTED: usize = 5;
/// `ID3D10Multithread::GetMultithreadProtected` の vtable 位置。
#[cfg(test)]
const VTBL_MT_GET_MULTITHREAD_PROTECTED: usize = 6;
/// `IDXGIFactory1::EnumAdapters1` の vtable 位置。
const VTBL_DXGI_FACTORY1_ENUM_ADAPTERS1: usize = 12;
/// `IDXGIAdapter1::GetDesc1` の vtable 位置。
const VTBL_DXGI_ADAPTER1_GET_DESC1: usize = 10;

/// リング状に書き込むテクスチャの枚数（トリプルバッファ）。
pub(super) const TEXTURE_COUNT: usize = 3;

/// `IID_ID3D10Multithread` (`9b7e4e00-342c-4106-a19f-4f2704f689f0`)。
const IID_ID3D10_MULTITHREAD: Guid = Guid {
    data1: 0x9b7e_4e00,
    data2: 0x342c,
    data3: 0x4106,
    data4: [0xa1, 0x9f, 0x4f, 0x27, 0x04, 0xf6, 0x89, 0xf0],
};

/// `IID_IDXGIFactory1` (`770aae78-f26f-4dba-a829-253c83d1b387`)。
const IID_IDXGIFACTORY1: Guid = Guid {
    data1: 0x770a_ae78,
    data2: 0xf26f,
    data3: 0x4dba,
    data4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
};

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
type CreateDxgiFactory1Fn =
    unsafe extern "system" fn(riid: *const Guid, pp_factory: *mut *mut c_void) -> i32;
type QueryInterfaceFn = unsafe extern "system" fn(
    this: *mut c_void,
    riid: *const Guid,
    ppv_object: *mut *mut c_void,
) -> i32;
type ReleaseFn = unsafe extern "system" fn(this: *mut c_void) -> u32;
type SetMultithreadProtectedFn =
    unsafe extern "system" fn(this: *mut c_void, b_mt_protect: i32) -> i32;
#[cfg(test)]
type GetMultithreadProtectedFn = unsafe extern "system" fn(this: *mut c_void) -> i32;
type EnumAdapters1Fn =
    unsafe extern "system" fn(this: *mut c_void, adapter: u32, pp_adapter: *mut *mut c_void) -> i32;
type GetDesc1Fn =
    unsafe extern "system" fn(this: *mut c_void, p_desc: *mut DxgiAdapterDesc1) -> i32;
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

/// Windows `GUID`。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

/// Windows `LUID`。
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Luid {
    low_part: u32,
    high_part: i32,
}

impl Luid {
    const fn to_u64(self) -> u64 {
        ((self.high_part as u32 as u64) << 32) | (self.low_part as u64)
    }
}

/// `DXGI_ADAPTER_DESC1`（x64 で 312 バイト、`adapter_luid` オフセット 296）。
#[repr(C)]
struct DxgiAdapterDesc1 {
    description: [u16; 128],
    vendor_id: u32,
    device_id: u32,
    sub_sys_id: u32,
    revision: u32,
    dedicated_video_memory: usize,
    dedicated_system_memory: usize,
    shared_system_memory: usize,
    adapter_luid: Luid,
    flags: u32,
}

impl Default for DxgiAdapterDesc1 {
    fn default() -> Self {
        Self {
            description: [0; 128],
            vendor_id: 0,
            device_id: 0,
            sub_sys_id: 0,
            revision: 0,
            dedicated_video_memory: 0,
            dedicated_system_memory: 0,
            shared_system_memory: 0,
            adapter_luid: Luid::default(),
            flags: 0,
        }
    }
}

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

/// SteamVR が HMD 出力に利用中の GPU アダプタ識別ヒント。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct AdapterHint {
    /// `IVRSystem::GetOutputDevice(..., TextureType_DirectX, NULL)` の返却 LUID。
    pub(super) luid: Option<u64>,
    /// `IVRSystem::GetDXGIOutputInfo` の返却 DXGI アダプタインデックス。
    pub(super) index: Option<u32>,
}

impl AdapterHint {
    /// OpenVR の生返却値（LUID `0` および負のインデックスは未取得扱い）を正規化する。
    pub(super) fn from_raw(raw_luid: u64, raw_index: i32) -> Self {
        Self {
            luid: (raw_luid != 0).then_some(raw_luid),
            index: u32::try_from(raw_index).ok(),
        }
    }

    /// アダプタ識別情報が 1 つも取得できていないかを返す。
    pub(super) const fn is_empty(self) -> bool {
        self.luid.is_none() && self.index.is_none()
    }
}

/// `dxgi.dll` から取得した HMD 一致アダプタと所有オブジェクト（破棄順を厳守）。
struct SelectedAdapter {
    adapter: *mut c_void,
    factory: *mut c_void,
    // 重要: COM オブジェクトを解放した後に DLL を解放するため最後に宣言する。
    _dxgi_lib: Library,
}

impl Drop for SelectedAdapter {
    fn drop(&mut self) {
        // SAFETY: adapter -> factory の順で解放し、その後 `_dxgi_lib` が自動解放される。
        unsafe {
            release(self.adapter);
            release(self.factory);
        }
        self.adapter = std::ptr::null_mut();
        self.factory = std::ptr::null_mut();
    }
}

/// トリプルバッファの次スロット番号を返す。
pub(super) const fn next_ring_index(current: usize) -> usize {
    (current + 1) % TEXTURE_COUNT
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

/// `ID3D10Multithread::SetMultithreadProtected(TRUE)` を試みる（失敗時は非致命的）。
fn enable_multithread_protection(device: *mut c_void) -> bool {
    let mut mt_ptr = std::ptr::null_mut();
    // SAFETY: 有効な D3D11 デバイスに対して `IID_ID3D10_MULTITHREAD` を問い合わせる。
    let hr = unsafe {
        let qi = vtable_fn::<QueryInterfaceFn>(device, VTBL_QUERY_INTERFACE);
        qi(device, &IID_ID3D10_MULTITHREAD, &raw mut mt_ptr)
    };
    if hr < 0 || mt_ptr.is_null() {
        return false;
    }
    // SAFETY: 取得した `ID3D10Multithread` に対して保護フラグを有効化し、直後に解放する。
    unsafe {
        let set_mt =
            vtable_fn::<SetMultithreadProtectedFn>(mt_ptr, VTBL_MT_SET_MULTITHREAD_PROTECTED);
        let _prev = set_mt(mt_ptr, 1);
        release(mt_ptr);
    }
    true
}

/// `dxgi.dll` で HMD 出力 GPU に一致する `IDXGIAdapter1` を探索する（失敗時は `None`）。
fn try_resolve_dxgi_adapter(hint: AdapterHint) -> Option<SelectedAdapter> {
    if hint.is_empty() {
        return None;
    }
    // SAFETY: System32 の dxgi.dll を安全な検索順序で読み込む。
    let dxgi_lib = unsafe { load_system_library(Path::new("dxgi.dll")) }.ok()?;
    // SAFETY: dxgi.dll が公開する `CreateDXGIFactory1` を解決する。
    let create_factory: CreateDxgiFactory1Fn = unsafe {
        *dxgi_lib
            .get::<CreateDxgiFactory1Fn>(b"CreateDXGIFactory1\0")
            .ok()?
    };
    let mut factory = std::ptr::null_mut();
    // SAFETY: 有効な IID と出力ポインタを渡して `IDXGIFactory1` を生成する。
    let hr = unsafe { create_factory(&IID_IDXGIFACTORY1, &raw mut factory) };
    if hr < 0 || factory.is_null() {
        return None;
    }

    let adapter = find_matching_adapter(factory, hint);
    if let Some(adapter) = adapter {
        Some(SelectedAdapter {
            adapter,
            factory,
            _dxgi_lib: dxgi_lib,
        })
    } else {
        // SAFETY: 一致アダプタが見つからなかったため factory を解放する。
        unsafe { release(factory) };
        None
    }
}

/// `IDXGIFactory1::EnumAdapters1` で LUID 一致を優先探索し、無ければインデックス指定を試す。
fn find_matching_adapter(factory: *mut c_void, hint: AdapterHint) -> Option<*mut c_void> {
    if let Some(target_luid) = hint.luid {
        for idx in 0..MAX_DXGI_ADAPTERS {
            let mut adapter = std::ptr::null_mut();
            // SAFETY: 有効な `IDXGIFactory1` に対して順番にアダプタを列挙する。
            let hr = unsafe {
                let enum_fn =
                    vtable_fn::<EnumAdapters1Fn>(factory, VTBL_DXGI_FACTORY1_ENUM_ADAPTERS1);
                enum_fn(factory, idx, &raw mut adapter)
            };
            if hr < 0 || adapter.is_null() {
                break;
            }
            let mut desc = DxgiAdapterDesc1::default();
            // SAFETY: 有効な `IDXGIAdapter1` から `DXGI_ADAPTER_DESC1` を取得する。
            let desc_hr = unsafe {
                let get_desc = vtable_fn::<GetDesc1Fn>(adapter, VTBL_DXGI_ADAPTER1_GET_DESC1);
                get_desc(adapter, &raw mut desc)
            };
            if desc_hr >= 0 && desc.adapter_luid.to_u64() == target_luid {
                return Some(adapter);
            }
            // SAFETY: 一致しなかったアダプタ参照を解放する。
            unsafe { release(adapter) };
        }
    }

    if let Some(idx) = hint.index {
        let mut adapter = std::ptr::null_mut();
        // SAFETY: 有効な `IDXGIFactory1` に対して指定インデックスのアダプタを取得する。
        let hr = unsafe {
            let enum_fn = vtable_fn::<EnumAdapters1Fn>(factory, VTBL_DXGI_FACTORY1_ENUM_ADAPTERS1);
            enum_fn(factory, idx, &raw mut adapter)
        };
        if hr >= 0 && !adapter.is_null() {
            return Some(adapter);
        }
    }
    None
}

/// 指定したアダプタおよびドライバ種別で `D3D11CreateDevice` を実行する。
fn invoke_create_device(
    create_device: D3d11CreateDeviceFn,
    adapter: *mut c_void,
    driver_type: i32,
) -> Result<(*mut c_void, *mut c_void), i32> {
    let mut device = std::ptr::null_mut();
    let mut context = std::ptr::null_mut();
    let mut feature_level = 0_u32;
    // SAFETY: 呼び出し元がアダプタとドライバ種別の組み合わせ（非 NULL 時は UNKNOWN）を保証する。
    let hr = unsafe {
        create_device(
            adapter,
            driver_type,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
            0,
            D3D11_SDK_VERSION,
            &raw mut device,
            &raw mut feature_level,
            &raw mut context,
        )
    };
    if hr < 0 || device.is_null() || context.is_null() {
        // SAFETY: 取得できたものだけを解放する。
        unsafe {
            release(context);
            release(device);
        }
        return Err(hr);
    }
    Ok((device, context))
}

/// パネル画像用の単一 Direct3D 11 デバイスとイミディエイトコンテキスト。
///
/// 複数のオーバーレイスロット（[`D3d11TextureSlot`]）から共有して利用する。
/// `!Send + !Sync` を維持し、単一の専用ワーカースレッドからのみ操作する。
pub(super) struct D3d11Device {
    device: *mut c_void,
    context: *mut c_void,
    #[cfg(test)]
    multithread_protected: bool,
    // 重要: COM オブジェクトを解放した後に DLL を解放するため最後に宣言する。
    _lib: Library,
}

impl D3d11Device {
    /// 既定のハードウェアアダプタで D3D11 デバイスを作成する。
    #[cfg(test)]
    pub(super) fn new() -> Result<Self, String> {
        Self::new_with_adapter_hint(AdapterHint::default())
    }

    /// HMD 出力 GPU のアダプタヒントに一致する D3D11 デバイスを作成する。
    ///
    /// 一致アダプタでの生成に失敗した場合や未取得時は、従来の
    /// `D3D_DRIVER_TYPE_HARDWARE`（既定アダプタ）へ安全にフォールバックする。
    pub(super) fn new_with_adapter_hint(hint: AdapterHint) -> Result<Self, String> {
        // SAFETY: System32 の d3d11.dll を安全な検索順序で読み込む。
        let lib = unsafe { load_system_library(Path::new("d3d11.dll")) }
            .map_err(|e| format!("d3d11.dll を読み込めません: {e}"))?;
        // SAFETY: d3d11.dll が公開する `D3D11CreateDevice` を解決する。
        let create_device: D3d11CreateDeviceFn = unsafe {
            *lib.get::<D3d11CreateDeviceFn>(b"D3D11CreateDevice\0")
                .map_err(|e| format!("D3D11CreateDevice を解決できません: {e}"))?
        };

        let created = if let Some(selected) = try_resolve_dxgi_adapter(hint) {
            match invoke_create_device(create_device, selected.adapter, D3D_DRIVER_TYPE_UNKNOWN) {
                Ok(pair) => Ok(pair),
                Err(hr) => {
                    eprintln!(
                        "[toolkit-vr] HMD 一致アダプタでの D3D11 作成に失敗したため既定アダプタへフォールバックします (0x{hr:08x})"
                    );
                    drop(selected);
                    invoke_create_device(
                        create_device,
                        std::ptr::null_mut(),
                        D3D_DRIVER_TYPE_HARDWARE,
                    )
                }
            }
        } else {
            invoke_create_device(
                create_device,
                std::ptr::null_mut(),
                D3D_DRIVER_TYPE_HARDWARE,
            )
        };

        let (device, context) =
            created.map_err(|hr| format!("D3D11CreateDevice が失敗しました (0x{hr:08x})"))?;
        let multithread_protected = enable_multithread_protection(device);
        if !multithread_protected {
            eprintln!(
                "[toolkit-vr] ID3D10Multithread を有効化できませんでしたが単一スレッド運用で継続します"
            );
        }
        Ok(Self {
            device,
            context,
            #[cfg(test)]
            multithread_protected,
            _lib: lib,
        })
    }

    /// `ID3D10Multithread::SetMultithreadProtected(TRUE)` の有効化に成功したかを返す。
    #[cfg(test)]
    pub(super) const fn multithread_protected_enabled(&self) -> bool {
        self.multithread_protected
    }

    /// 実際の `ID3D10Multithread::GetMultithreadProtected` 状態を問い合わせる（テスト用）。
    #[cfg(test)]
    fn query_multithread_protected(&self) -> Option<bool> {
        let mut mt_ptr = std::ptr::null_mut();
        // SAFETY: 有効な D3D11 デバイスに対して `IID_ID3D10_MULTITHREAD` を問い合わせる。
        let hr = unsafe {
            let qi = vtable_fn::<QueryInterfaceFn>(self.device, VTBL_QUERY_INTERFACE);
            qi(self.device, &IID_ID3D10_MULTITHREAD, &raw mut mt_ptr)
        };
        if hr < 0 || mt_ptr.is_null() {
            return None;
        }
        // SAFETY: 取得した `ID3D10Multithread` の状態を取得して直後に解放する。
        let protected = unsafe {
            let get_mt =
                vtable_fn::<GetMultithreadProtectedFn>(mt_ptr, VTBL_MT_GET_MULTITHREAD_PROTECTED);
            let value = get_mt(mt_ptr) != 0;
            release(mt_ptr);
            value
        };
        Some(protected)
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
            create(
                self.device,
                &raw const desc,
                std::ptr::null(),
                &raw mut texture,
            )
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

/// オーバーレイスロット 1 本分のリングバッファ用 D3D11 テクスチャ組（トリプルバッファ）。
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
    /// 寸法変更時は新テクスチャ 3 枚の確保がすべて成功してから旧 3 枚を解放する。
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
        self.next = next_ring_index(self.next);
        Ok(texture)
    }

    /// 確保済みのテクスチャ 3 枚を解放し、未確保状態に戻す。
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
#[path = "d3d11_tests.rs"]
mod tests;
