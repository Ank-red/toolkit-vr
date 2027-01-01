//! オーバーレイ動作設定（ホスト専用パス隔離）および IPC 向け UI 設定型。

use serde::{Deserialize, Serialize};

use super::{
    CoexistenceMode, CustomOffset, HeadLockedConfig, MountPreset, PanelPlacement, TouchConfig,
    WatchGestureConfig, sanitize_f32,
};

fn default_auto_evade_external() -> bool {
    true
}

fn default_evade_sort_order_boost() -> u32 {
    200
}

/// テクスチャ更新頻度の既定上限 [Hz]。
pub const DEFAULT_MAX_UPLOAD_HZ: u32 = 30;
/// テクスチャ更新頻度上限の最小許可値 [Hz]。
const MIN_UPLOAD_HZ: u32 = 1;
/// テクスチャ更新頻度上限の最大許可値 [Hz]。
const MAX_UPLOAD_HZ: u32 = 60;

/// 追加監視用外部オーバーレイキーの最大許容件数。
const MAX_EXTRA_EXTERNAL_KEYS: usize = 32;
/// 追加監視用外部オーバーレイキー 1 件あたりの最大文字数。
const MAX_EXTERNAL_KEY_LEN: usize = 128;

/// WebView IPC 等から安全に受け取れる、ローカルファイルパスを含まない UI 設定。
///
/// `openvr_dll_path`・`font_path`・`peer_dir`・`diagnostics_log_path` を構造上持たないため、
/// 信頼できないフロントエンド入力から任意 DLL ロードや任意パス書き込みを防止する。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OverlayUiConfig {
    /// パネル横幅 [m]（`0.03..=1.0`）。
    pub width_m: f32,
    /// パネル不透明度（`0.1..=1.0`）。
    pub alpha: f32,
    /// OpenVR オーバーレイの描画優先度。
    pub sort_order: u32,
    /// 装着プリセット。
    pub mount_preset: MountPreset,
    /// 複数対応アプリの共存モード。
    pub coexistence_mode: CoexistenceMode,
    /// 装着位置・角度の微調整。
    pub custom_offset: CustomOffset,
    /// 腕時計チラ見ジェスチャー設定。
    pub watch_gesture: WatchGestureConfig,
    /// 指してトリガーで押す操作の判定設定。
    pub touch: TouchConfig,
    /// 追加で干渉検知したい外部 OpenVR オーバーレイキー一覧（最大 32 件）。
    pub extra_external_keys: Vec<String>,
    /// 外部オーバーレイ競合時の自動退避有効フラグ（既定 `true`）。
    #[serde(default = "default_auto_evade_external")]
    pub auto_evade_external: bool,
    /// 外部競合・自動退避時の描画優先度ブースト値（既定 `200`）。
    #[serde(default = "default_evade_sort_order_boost")]
    pub evade_sort_order_boost: u32,
    /// 実機デバッグ診断モードを有効化するかどうか（既定 `false`）。
    #[serde(default)]
    pub diagnostics_enabled: bool,
    /// パネルを置く場所（既定は手首）。
    #[serde(default)]
    pub placement: PanelPlacement,
    /// 視界固定時の置き方と見た目の設定。
    #[serde(default)]
    pub head_locked: HeadLockedConfig,
    /// パネル・情報欄テクスチャ更新頻度の上限 [Hz]（`1..=60`、未指定・0 指定時は既定 30Hz）。
    #[serde(default)]
    pub max_upload_hz: Option<u32>,
}

impl Default for OverlayUiConfig {
    fn default() -> Self {
        let base = OverlayConfig::default();
        base.to_ui_config()
    }
}

impl OverlayUiConfig {
    /// 全数値フィールド・配列長を安全な有限範囲へクランプしたコピーを返す。
    #[must_use]
    pub fn sanitized(&self) -> Self {
        let base = OverlayConfig::default();
        let extra_external_keys = self
            .extra_external_keys
            .iter()
            .map(|k| k.trim())
            .filter(|k| !k.is_empty() && k.len() <= MAX_EXTERNAL_KEY_LEN)
            .take(MAX_EXTRA_EXTERNAL_KEYS)
            .map(ToString::to_string)
            .collect();
        let max_upload_hz = match self.max_upload_hz {
            Some(hz) if hz > 0 => Some(hz.clamp(MIN_UPLOAD_HZ, MAX_UPLOAD_HZ)),
            _ => None,
        };
        Self {
            width_m: sanitize_f32(self.width_m, base.width_m, 0.03, 1.0),
            alpha: sanitize_f32(self.alpha, base.alpha, 0.1, 1.0),
            sort_order: self.sort_order.min(10_000),
            mount_preset: self.mount_preset,
            coexistence_mode: self.coexistence_mode,
            custom_offset: self.custom_offset.sanitized(),
            watch_gesture: self.watch_gesture.sanitized(),
            touch: self.touch.sanitized(),
            extra_external_keys,
            auto_evade_external: self.auto_evade_external,
            evade_sort_order_boost: self.evade_sort_order_boost.min(10_000),
            diagnostics_enabled: self.diagnostics_enabled,
            placement: self.placement,
            head_locked: self.head_locked.sanitized(),
            max_upload_hz,
        }
    }
}

/// オーバーレイ動作設定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OverlayConfig {
    /// パネル横幅 [m]（高さはアスペクト比 512:640 から自動算出）。
    pub width_m: f32,
    /// パネル不透明度 (0.1..=1.0)。
    pub alpha: f32,
    /// OpenVR オーバーレイの描画優先度。
    pub sort_order: u32,
    /// 装着プリセット。
    pub mount_preset: MountPreset,
    /// 複数対応アプリの共存モード。
    pub coexistence_mode: CoexistenceMode,
    /// 装着位置・角度の微調整。
    pub custom_offset: CustomOffset,
    /// 腕時計チラ見ジェスチャー設定。
    pub watch_gesture: WatchGestureConfig,
    /// 指してトリガーで押す操作の判定設定。
    pub touch: TouchConfig,
    /// 任意のフォントファイルパス（`.woff2` / `.woff` / `.ttf` / `.otf` / `.ttc`）。
    /// 未指定時は同梱 Noto Sans JP WOFF2 または OS フォントを使用する。
    #[serde(default)]
    pub font_path: Option<String>,
    /// 任意の `openvr_api.dll` 明示パス（未指定時は自動検出）。
    pub openvr_dll_path: Option<String>,
    /// ピア調停ファイルの保存先オーバーライド（テスト・特殊環境用）。
    pub peer_dir: Option<String>,
    /// 追加で干渉検知したい外部 OpenVR オーバーレイキー一覧。
    pub extra_external_keys: Vec<String>,
    /// 外部オーバーレイ（OVR Toolkit / XSOverlay 等）との手首競合検知時に
    /// `LeftInnerWrist` から `LeftForearm` へ自動退避するかどうか（既定 `true`）。
    #[serde(default = "default_auto_evade_external")]
    pub auto_evade_external: bool,
    /// 外部競合・自動退避時に `sort_order` へ加算する描画優先度ブースト値（既定 `200`）。
    #[serde(default = "default_evade_sort_order_boost")]
    pub evade_sort_order_boost: u32,
    /// 実機デバッグ診断モードを有効化するかどうか（既定 `false`）。
    #[serde(default)]
    pub diagnostics_enabled: bool,
    /// 実機デバッグ診断ログの出力先ファイルパス（任意。`.jsonl` 末尾で JSON Lines 出力）。
    #[serde(default)]
    pub diagnostics_log_path: Option<String>,
    /// パネルを置く場所（既定は手首）。
    #[serde(default)]
    pub placement: PanelPlacement,
    /// 視界固定時の置き方と見た目の設定（`placement` が `HeadLocked` のときだけ使う）。
    #[serde(default)]
    pub head_locked: HeadLockedConfig,
    /// パネル・情報欄テクスチャ更新頻度の上限 [Hz]（`1..=60`、未指定・0 指定時は既定 30Hz）。
    ///
    /// 高頻度な更新要求が届いても最小更新間隔未満は最新フレームのみ合流して転送する。
    #[serde(default)]
    pub max_upload_hz: Option<u32>,
    /// SteamVR プロセス稼働中のみ受動接続するか（既定 `false`、`start_passive` 時は自動で `true`）。
    #[serde(default)]
    pub passive_connect: bool,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            width_m: 0.145,
            alpha: 0.94,
            sort_order: 50,
            mount_preset: MountPreset::LeftInnerWrist,
            coexistence_mode: CoexistenceMode::ExclusiveTab,
            custom_offset: CustomOffset::default(),
            watch_gesture: WatchGestureConfig::default(),
            touch: TouchConfig::default(),
            font_path: None,
            openvr_dll_path: None,
            peer_dir: None,
            extra_external_keys: Vec::new(),
            auto_evade_external: default_auto_evade_external(),
            evade_sort_order_boost: default_evade_sort_order_boost(),
            diagnostics_enabled: false,
            diagnostics_log_path: None,
            placement: PanelPlacement::Wrist,
            head_locked: HeadLockedConfig::default(),
            max_upload_hz: None,
            passive_connect: false,
        }
    }
}

impl OverlayConfig {
    /// ホスト専用項目を保持したまま、全 UI 設定フィールドを安全範囲へクランプしたコピーを返す。
    #[must_use]
    pub fn sanitized(&self) -> Self {
        self.clone().into_sanitized()
    }

    /// 所有権を受け取り、ホスト専用項目を保持したまま全 UI 設定フィールドを安全範囲へクランプして返す。
    #[must_use]
    pub fn into_sanitized(mut self) -> Self {
        let ui = self.to_ui_config();
        self.apply_ui_config(ui);
        self
    }

    /// IPC 境界の [`OverlayUiConfig`] をサニタイズし、既定のホスト専用設定と合成して生成する。
    pub fn from_ui_config(ui: OverlayUiConfig) -> Self {
        let mut config = Self::default();
        config.apply_ui_config(ui);
        config
    }

    /// ホスト専用のパス項目・接続方針を保持したまま UI 設定のみをサニタイズ適用する。
    #[allow(clippy::needless_pass_by_value)]
    pub fn apply_ui_config(&mut self, ui: OverlayUiConfig) {
        let safe = ui.sanitized();
        self.width_m = safe.width_m;
        self.alpha = safe.alpha;
        self.sort_order = safe.sort_order;
        self.mount_preset = safe.mount_preset;
        self.coexistence_mode = safe.coexistence_mode;
        self.custom_offset = safe.custom_offset;
        self.watch_gesture = safe.watch_gesture;
        self.touch = safe.touch;
        self.extra_external_keys = safe.extra_external_keys;
        self.auto_evade_external = safe.auto_evade_external;
        self.evade_sort_order_boost = safe.evade_sort_order_boost;
        self.diagnostics_enabled = safe.diagnostics_enabled;
        self.placement = safe.placement;
        self.head_locked = safe.head_locked;
        self.max_upload_hz = safe.max_upload_hz;
    }

    /// ホスト専用パス項目を除いた [`OverlayUiConfig`] スナップショットを返す。
    pub fn to_ui_config(&self) -> OverlayUiConfig {
        OverlayUiConfig {
            width_m: self.width_m,
            alpha: self.alpha,
            sort_order: self.sort_order,
            mount_preset: self.mount_preset,
            coexistence_mode: self.coexistence_mode,
            custom_offset: self.custom_offset,
            watch_gesture: self.watch_gesture,
            touch: self.touch,
            extra_external_keys: self.extra_external_keys.clone(),
            auto_evade_external: self.auto_evade_external,
            evade_sort_order_boost: self.evade_sort_order_boost,
            diagnostics_enabled: self.diagnostics_enabled,
            placement: self.placement,
            head_locked: self.head_locked,
            max_upload_hz: self.max_upload_hz,
        }
    }

    /// パネル横幅 [m] を安全な有限範囲（`0.03..=1.0`）へ補正して返す。
    pub(crate) fn sanitized_width_m(&self) -> f32 {
        sanitize_f32(self.width_m, Self::default().width_m, 0.03, 1.0)
    }

    /// パネル不透明度を安全な有限範囲（`0.1..=1.0`）へ補正して返す。
    pub(crate) fn sanitized_alpha(&self) -> f32 {
        sanitize_f32(self.alpha, Self::default().alpha, 0.1, 1.0)
    }

    /// テクスチャ更新頻度の上限 [Hz] を安全な範囲（`1..=60`、既定 30Hz）へ補正して返す。
    pub(crate) fn sanitized_max_upload_hz(&self) -> u32 {
        match self.max_upload_hz {
            Some(hz) if hz > 0 => hz.clamp(MIN_UPLOAD_HZ, MAX_UPLOAD_HZ),
            _ => DEFAULT_MAX_UPLOAD_HZ,
        }
    }

    /// テクスチャ更新頻度上限に対応する最小更新間隔を返す。
    pub(crate) fn min_upload_interval(&self) -> std::time::Duration {
        let hz = self.sanitized_max_upload_hz();
        let ms = (1000_u64).div_ceil(u64::from(hz));
        std::time::Duration::from_millis(ms)
    }
}
