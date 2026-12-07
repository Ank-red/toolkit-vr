//! オーバーレイの公開データ型定義。

use serde::{Deserialize, Serialize};

/// RGBA 8bit カラー。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorRgba {
    /// 赤成分 (0..=255)。
    pub r: u8,
    /// 緑成分 (0..=255)。
    pub g: u8,
    /// 青成分 (0..=255)。
    pub b: u8,
    /// 不透明度 (0..=255)。
    pub a: u8,
}

impl ColorRgba {
    /// 不透明色を生成する。
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// 透明度付き色を生成する。
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// `#RRGGBB` または `#RRGGBBAA` 形式の 16 進文字列をパースする。
    pub fn from_hex(hex: &str) -> Option<Self> {
        let trimmed = hex.trim().trim_start_matches('#');
        if trimmed.len() == 6 {
            let r = u8::from_str_radix(&trimmed[0..2], 16).ok()?;
            let g = u8::from_str_radix(&trimmed[2..4], 16).ok()?;
            let b = u8::from_str_radix(&trimmed[4..6], 16).ok()?;
            return Some(Self::rgb(r, g, b));
        }
        if trimmed.len() == 8 {
            let r = u8::from_str_radix(&trimmed[0..2], 16).ok()?;
            let g = u8::from_str_radix(&trimmed[2..4], 16).ok()?;
            let b = u8::from_str_radix(&trimmed[4..6], 16).ok()?;
            let a = u8::from_str_radix(&trimmed[6..8], 16).ok()?;
            return Some(Self::rgba(r, g, b, a));
        }
        None
    }
}

/// オーバーレイを利用するアプリケーションの識別情報。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppIdentity {
    /// 一意なアプリ ID（例: `"machirun-beluga"`, `"my-vr-tool"`）。
    pub app_id: String,
    /// パネルや通知に表示する正式名称。
    pub display_name: String,
    /// 競合時タブバーに表示する短縮ラベル（最大 10 文字推奨）。
    pub short_label: String,
    /// テーマアクセント色（`#RRGGBB`）。
    pub accent_hex: String,
}

/// ステータスバッジの色調。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BadgeTone {
    /// 中立グレー。
    #[default]
    Neutral,
    /// 情報ブルー。
    Info,
    /// 正常グリーン。
    Success,
    /// 注意アンバー。
    Warning,
    /// 異常レッド。
    Danger,
}

/// パネル上部に並べるステータス表示項目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusBadge {
    /// 項目名（例: `"OSC"`, `"地点"`）。
    pub label: String,
    /// 現在値（例: `"接続中"`, `"12 件"`）。
    pub value: String,
    /// 強調トーン。
    pub tone: BadgeTone,
}

/// 物理タッチボタンの配色スタイル。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ButtonStyle {
    /// アプリ標準アクセント色。
    #[default]
    Primary,
    /// 控えめなダークグレー。
    Secondary,
    /// 開始・記録系のグリーン。
    Success,
    /// 一時停止・注意系のアンバー。
    Warning,
    /// 停止・警告系のレッド。
    Danger,
}

/// パネル上に配置する物理タッチ対応ボタン定義。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayButton {
    /// 押下イベントで返却される一意 ID。
    pub id: String,
    /// メインラベル。
    pub label: String,
    /// 補足サブテキスト。
    pub sub_label: Option<String>,
    /// ボタンスタイル。
    pub style: ButtonStyle,
    /// オン状態（記録中・監視中など）の強調表示。
    pub active: bool,
    /// タッチ操作を受け付けるかどうか。
    pub enabled: bool,
}

/// ホストアプリから渡すパネル描画仕様。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelSpec {
    /// ヘッダータイトル。
    pub title: String,
    /// ヘッダーサブタイトル（セッション ID 等）。
    pub subtitle: String,
    /// アクセント色（`#RRGGBB`）。
    pub accent_hex: String,
    /// ステータスバッジ一覧（最大 4〜6 件推奨）。
    pub badges: Vec<StatusBadge>,
    /// タッチ操作ボタン一覧（最大 4 件推奨）。
    pub buttons: Vec<OverlayButton>,
    /// フッター補足メッセージ。
    pub footer_note: Option<String>,
}

/// 装着対象の手。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HandSide {
    /// 左手コントローラ。
    #[default]
    Left,
    /// 右手コントローラ。
    Right,
}

impl HandSide {
    /// 反対側の手を返す。
    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    /// 永続化ファイル名向けの小文字スラッグ。
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// 外部オーバーレイ（VRCX-0 等）との干渉回避用マウントプリセット。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MountPreset {
    /// 左手首の内側（標準の腕時計スタイル）。
    #[default]
    LeftInnerWrist,
    /// 左前腕の肘側（左手首の VRCX-0 等を避ける +13cm 退避）。
    LeftForearm,
    /// 左手の甲側。
    LeftBackHand,
    /// 右手首の内側（タッチ判定を自動的に左手側へ反転）。
    RightInnerWrist,
}

impl MountPreset {
    /// このプリセットが装着される手を返す。
    pub const fn hand_side(self) -> HandSide {
        match self {
            Self::LeftInnerWrist | Self::LeftForearm | Self::LeftBackHand => HandSide::Left,
            Self::RightInnerWrist => HandSide::Right,
        }
    }

    /// ワンタッチ切替時の次のプリセットを返す。
    pub const fn next(self) -> Self {
        match self {
            Self::LeftInnerWrist => Self::LeftForearm,
            Self::LeftForearm => Self::LeftBackHand,
            Self::LeftBackHand => Self::RightInnerWrist,
            Self::RightInnerWrist => Self::LeftInnerWrist,
        }
    }

    /// 日本語の表示ラベル。
    pub const fn label_ja(self) -> &'static str {
        match self {
            Self::LeftInnerWrist => "左手首・内側",
            Self::LeftForearm => "左前腕・肘寄り",
            Self::LeftBackHand => "左手・甲側",
            Self::RightInnerWrist => "右手首・内側",
        }
    }
}

/// 同一の手に複数の対応アプリが起動した際の競合調停モード。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CoexistenceMode {
    /// 1 つだけを表示し、上部タブバーからタッチで瞬時に切り替える。
    #[default]
    ExclusiveTab,
    /// 前腕（肘）方向へ自動でずらして複数パネルを同時並列表示する。
    StackedOffset,
}

impl CoexistenceMode {
    /// モードをトグルする。
    pub const fn toggled(self) -> Self {
        match self {
            Self::ExclusiveTab => Self::StackedOffset,
            Self::StackedOffset => Self::ExclusiveTab,
        }
    }

    /// 短縮日本語ラベル。
    pub const fn short_label_ja(self) -> &'static str {
        match self {
            Self::ExclusiveTab => "タブ切替",
            Self::StackedOffset => "並列表示",
        }
    }
}

/// マウント位置・角度のユーザー微調整オフセット（パネルローカル基準）。
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomOffset {
    /// パネルローカル X オフセット [m]（右方向、右手装着時は左右ミラー反転）。
    pub x_m: f32,
    /// パネルローカル Y オフセット [m]（上方向）。
    pub y_m: f32,
    /// パネルローカル Z オフセット [m]（パネル前面法線方向）。
    pub z_m: f32,
    /// パネルローカル X 軸回転オフセット [deg]（上下チルト）。
    pub pitch_deg: f32,
    /// パネルローカル Y 軸回転オフセット [deg]（左右振り、右手装着時は符号反転）。
    pub yaw_deg: f32,
    /// パネルローカル Z 軸回転オフセット [deg]（ロール傾き、右手装着時は符号反転）。
    pub roll_deg: f32,
}

/// 腕時計チラ見ジェスチャー判定パラメータ。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchGestureConfig {
    /// ジェスチャー連動表示を有効にする（false の場合は常時表示）。
    pub enabled: bool,
    /// 表示を開始するパネル法線〜HMD 間角度の上限 [deg]。
    pub show_normal_angle_deg: f32,
    /// 非表示に戻すパネル法線〜HMD 間角度のしきい値 [deg]。
    pub hide_normal_angle_deg: f32,
    /// 表示を開始する HMD 視線〜パネル間角度の上限 [deg]。
    pub show_gaze_angle_deg: f32,
    /// 非表示に戻す HMD 視線〜パネル間角度のしきい値 [deg]。
    pub hide_gaze_angle_deg: f32,
    /// 有効な最小距離 [m]。
    pub min_distance_m: f32,
    /// 有効な最大距離 [m]。
    pub max_distance_m: f32,
}

impl Default for WatchGestureConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_normal_angle_deg: 55.0,
            hide_normal_angle_deg: 65.0,
            show_gaze_angle_deg: 45.0,
            hide_gaze_angle_deg: 55.0,
            min_distance_m: 0.15,
            max_distance_m: 0.85,
        }
    }
}

fn default_press_min_depth_m() -> f32 {
    -0.045
}

/// 反対側コントローラ先端による物理タッチ判定パラメータ。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchConfig {
    /// ホバー状態に入るパネル前面距離 [m]。
    pub hover_depth_m: f32,
    /// 押下イベントを発火するパネル前面距離 [m]。
    pub press_depth_m: f32,
    /// 押下判定を許容するパネル裏抜け下限距離 [m]（負値、既定 `-0.045`）。
    #[serde(default = "default_press_min_depth_m")]
    pub press_min_depth_m: f32,
    /// 押下ラッチを解除して再押下可能にする離脱距離 [m]。
    pub release_depth_m: f32,
    /// 連続押下を防ぐデバウンス時間 [ms]。
    pub debounce_ms: u64,
    /// 押下時のコントローラ振動パルス時間 [us]（0 で無効）。
    pub haptic_pulse_us: u16,
    /// 反対側コントローラ基準の指先ローカルオフセット [m] (X, Y, Z)。
    pub fingertip_offset_m: [f32; 3],
}

impl Default for TouchConfig {
    fn default() -> Self {
        Self {
            hover_depth_m: 0.045,
            press_depth_m: 0.012,
            press_min_depth_m: default_press_min_depth_m(),
            release_depth_m: 0.025,
            debounce_ms: 350,
            haptic_pulse_us: 1800,
            // コントローラ先端（前方 -Z へ 5.5cm）を仮想指先とする
            fingertip_offset_m: [0.0, 0.0, -0.055],
        }
    }
}

/// オーバーレイ動作設定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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
    /// 物理タッチ判定設定。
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
        }
    }
}

/// 共有レジストリ上で検出された対応アプリのピア情報。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerInfo {
    /// アプリ ID。
    pub app_id: String,
    /// 表示名。
    pub display_name: String,
    /// タブ用短縮ラベル。
    pub short_label: String,
    /// アクセント色（`#RRGGBB`）。
    pub accent_hex: String,
    /// 装着中の手。
    pub hand: HandSide,
    /// 現在のマウントプリセット。
    pub mount_preset: MountPreset,
    /// プロセス ID。
    pub pid: u32,
    /// 最終ハートビート UNIX 時刻 [ms]。
    pub updated_at_ms: u64,
}

/// オーバーレイの現在ランタイム状態スナップショット。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayRuntimeStatus {
    /// マネージャ稼働中かどうか。
    pub running: bool,
    /// SteamVR / OpenVR に接続中かどうか。
    pub steamvr_connected: bool,
    /// 使用中バックエンド名（例: `"OpenVR (vrclient_x64)"`）。
    pub backend_name: String,
    /// 現在 VR 空間上で可視状態かどうか。
    pub visible: bool,
    /// 同一手ピア群の中でアクティブかどうか。
    pub is_active_peer: bool,
    /// 現在のアクティブピア ID。
    pub active_peer_id: Option<String>,
    /// 同一手上で検出されている対応ピア一覧。
    pub peers: Vec<PeerInfo>,
    /// `FindOverlay` で検出された外部オーバーレイ名一覧。
    pub external_conflicts: Vec<String>,
    /// 現在ホバー中のボタン ID。
    pub hovered_button_id: Option<String>,
    /// 現在の装着プリセット。
    pub mount_preset: MountPreset,
    /// 現在の共存モード。
    pub coexistence_mode: CoexistenceMode,
    /// 直近のエラー・接続待ち理由。
    pub last_error: Option<String>,
}

/// ホストアプリへ通知されるオーバーレイイベント。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum OverlayEvent {
    /// ホスト定義のボタンが物理タッチされた。
    ButtonPressed {
        /// 押下されたボタン ID。
        button_id: String,
    },
    /// 上部タブからアクティブなアプリが切り替えられた。
    ActivePeerChanged {
        /// 新しいアクティブアプリ ID。
        active_app_id: String,
    },
    /// 下部システムバーから装着プリセットが変更された。
    MountPresetChanged {
        /// 新しいマウントプリセット。
        preset: MountPreset,
    },
    /// 上部バーから共存モード（タブ / 並列）が変更された。
    CoexistenceModeChanged {
        /// 新しい共存モード。
        mode: CoexistenceMode,
    },
    /// ランタイム状態が変化した。
    StatusChanged(OverlayRuntimeStatus),
}
