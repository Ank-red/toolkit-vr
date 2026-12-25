//! SteamVR / OpenVR ランタイム探索と安全な動的ライブラリロード検証。

#[cfg(target_os = "windows")]
use std::ffi::c_void;
use std::fs;
use std::path::{Component, Path, PathBuf};

use libloading::Library;
use serde::Deserialize;

use crate::error::OverlayError;

/// 動的ライブラリロード用に検証済みのパス種別。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ValidatedDllPath {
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
pub(super) fn is_unc_or_network_path(raw: &str) -> bool {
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
pub(super) fn validate_dll_path(path: &Path) -> Result<ValidatedDllPath, OverlayError> {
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
pub(super) fn win_load_flags_for(validated: &ValidatedDllPath) -> u32 {
    match validated {
        ValidatedDllPath::BareFileName(_) => WIN_LOAD_FLAGS_BARE_NAME,
        ValidatedDllPath::AbsoluteLocalPath(_) => WIN_LOAD_FLAGS_ABSOLUTE_PATH,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CandidateKind {
    OpenVrApi,
    VrClient,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RuntimeCandidate {
    pub(super) path: PathBuf,
    pub(super) kind: CandidateKind,
    pub(super) require_exists: bool,
}

/// Windows では CWD を検索対象から完全除外した `LoadLibraryExW` フラグのみでロードする。
#[cfg(target_os = "windows")]
pub(super) unsafe fn load_dynamic_library(path: &Path) -> Result<Library, OverlayError> {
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
pub(in crate::backend) unsafe fn load_system_library(path: &Path) -> Result<Library, OverlayError> {
    // SAFETY: 呼び出し元の責務をそのまま引き継ぐ。
    unsafe { load_dynamic_library(path) }
}

/// 非 Windows 環境では検証済みパスに対して動的ライブラリロードを行う。
#[cfg(not(target_os = "windows"))]
pub(super) unsafe fn load_dynamic_library(path: &Path) -> Result<Library, OverlayError> {
    let target = match validate_dll_path(path)? {
        ValidatedDllPath::BareFileName(p) | ValidatedDllPath::AbsoluteLocalPath(p) => p,
    };
    // SAFETY: 検証済みパスに対して動的ライブラリをロードする。
    unsafe { Library::new(&target) }.map_err(|e| OverlayError::RuntimeNotFound(e.to_string()))
}

pub(super) fn build_runtime_candidates(dll_override: Option<&str>) -> Vec<RuntimeCandidate> {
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

pub(super) fn classify_override_candidates(raw: &str) -> Vec<RuntimeCandidate> {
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
pub(super) fn parse_openvr_paths_json(raw: &str) -> Vec<PathBuf> {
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
pub(super) fn parse_steam_library_folders_vdf(raw: &str) -> Vec<PathBuf> {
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
            &raw mut cb_data,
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
            &raw mut byte_len,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }

    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let decoded = String::from_utf16_lossy(&buf[..end]);
    (!decoded.trim().is_empty()).then_some(decoded)
}

pub(super) fn describe_init_error(code: i32) -> String {
    match code {
        108 => "HMD が見つかりません（SteamVR 未接続）".to_string(),
        110 => "SteamVR ランタイムが起動していません".to_string(),
        126 => "SteamVR サーバーへの接続待機中です".to_string(),
        301 => "SteamVR が初期化中です".to_string(),
        _ => format!("OpenVR 初期化エラー ({code})"),
    }
}

/// SteamVR コアプロセス (`vrserver.exe`) の稼働を受動検出する（Windows）。
#[cfg(target_os = "windows")]
pub fn is_steamvr_running() -> bool {
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: *mut core::ffi::c_void = (-1isize) as *mut core::ffi::c_void;
    const MAX_PATH: usize = 260;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; MAX_PATH],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut core::ffi::c_void;
        fn Process32FirstW(h_snapshot: *mut core::ffi::c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: *mut core::ffi::c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(h_object: *mut core::ffi::c_void) -> i32;
    }

    // SAFETY: 正しい構造体サイズを設定したバッファを Toolhelp32 API へ渡し、取得したハンドルを必ず解放する。
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return false;
        }

        let mut entry = ProcessEntry32W {
            dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
            cnt_usage: 0,
            th32_process_id: 0,
            th32_default_heap_id: 0,
            th32_module_id: 0,
            cnt_threads: 0,
            th32_parent_process_id: 0,
            pc_pri_class_base: 0,
            dw_flags: 0,
            sz_exe_file: [0u16; MAX_PATH],
        };

        let mut found = false;
        if Process32FirstW(snapshot, &raw mut entry) != 0 {
            loop {
                let nul_pos = entry
                    .sz_exe_file
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(MAX_PATH);
                let name = String::from_utf16_lossy(&entry.sz_exe_file[..nul_pos]);
                if name.eq_ignore_ascii_case("vrserver.exe") {
                    found = true;
                    break;
                }
                if Process32NextW(snapshot, &raw mut entry) == 0 {
                    break;
                }
            }
        }

        let _ = CloseHandle(snapshot);
        found
    }
}

/// SteamVR コアプロセス (`vrserver`) の稼働を `/proc` から受動検出する（Linux）。
#[cfg(target_os = "linux")]
pub fn is_steamvr_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(pid_str) = file_name.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm"))
            && comm.trim() == "vrserver"
        {
            return true;
        }
    }
    false
}

/// 非対応 OS では常に SteamVR 未起動として扱う。
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn is_steamvr_running() -> bool {
    false
}
