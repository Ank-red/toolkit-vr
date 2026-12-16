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
        if !trimmed.is_ascii() {
            return None;
        }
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

/// 浮動小数点設定値を安全な有限範囲へクランプする（非有限時は既定値へフォールバック）。
pub(crate) fn sanitize_f32(value: f32, default: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default.clamp(min, max)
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

/// パネル上のボタンの配色スタイル。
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

/// パネル上に配置するボタン定義。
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
#[serde(rename_all = "camelCase", default)]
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

impl CustomOffset {
    /// 非有限値および極端なオフセットを安全な有限範囲へクランプしたコピーを返す。
    pub(crate) fn sanitized(&self) -> Self {
        Self {
            x_m: sanitize_f32(self.x_m, 0.0, -2.0, 2.0),
            y_m: sanitize_f32(self.y_m, 0.0, -2.0, 2.0),
            z_m: sanitize_f32(self.z_m, 0.0, -2.0, 2.0),
            pitch_deg: sanitize_f32(self.pitch_deg, 0.0, -360.0, 360.0),
            yaw_deg: sanitize_f32(self.yaw_deg, 0.0, -360.0, 360.0),
            roll_deg: sanitize_f32(self.roll_deg, 0.0, -360.0, 360.0),
        }
    }
}

/// 腕時計チラ見ジェスチャー判定パラメータ。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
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

impl WatchGestureConfig {
    /// ヒステリシス閾値・距離上限の非有限値や逆転を安全な有限範囲へ補正する。
    pub(crate) fn sanitized(&self) -> Self {
        let d = Self::default();
        let show_normal = sanitize_f32(
            self.show_normal_angle_deg,
            d.show_normal_angle_deg,
            1.0,
            180.0,
        );
        let hide_normal = sanitize_f32(
            self.hide_normal_angle_deg,
            d.hide_normal_angle_deg,
            1.0,
            180.0,
        )
        .max(show_normal);
        let show_gaze = sanitize_f32(self.show_gaze_angle_deg, d.show_gaze_angle_deg, 1.0, 180.0);
        let hide_gaze = sanitize_f32(self.hide_gaze_angle_deg, d.hide_gaze_angle_deg, 1.0, 180.0)
            .max(show_gaze);
        let min_dist = sanitize_f32(self.min_distance_m, d.min_distance_m, 0.02, 5.0);
        let max_dist =
            sanitize_f32(self.max_distance_m, d.max_distance_m, 0.05, 10.0).max(min_dist + 0.01);
        Self {
            enabled: self.enabled,
            show_normal_angle_deg: show_normal,
            hide_normal_angle_deg: hide_normal,
            show_gaze_angle_deg: show_gaze,
            hide_gaze_angle_deg: hide_gaze,
            min_distance_m: min_dist,
            max_distance_m: max_dist,
        }
    }
}

fn default_ray_max_distance_m() -> f32 {
    0.60
}

fn default_pointer_offset_m() -> [f32; 3] {
    [0.0, 0.0, -0.055]
}

/// 反対の手のコントローラで手首パネルを指してトリガーで押す操作の判定パラメータ。
///
/// 反対側コントローラ先端から前方（ローカル `-Z`）へ伸ばした光線がパネル面に当たった位置へ
/// カーソルを表示し、トリガーを引いた瞬間にカーソル下のボタンを押下する。
/// パネルへ近づけたり重ねたりしただけでは押下しない。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TouchConfig {
    /// 光線がパネルへ届く最大距離 [m]。これより遠い位置からはカーソルを表示しない。
    #[serde(default = "default_ray_max_distance_m")]
    pub ray_max_distance_m: f32,
    /// 連続押下を防ぐデバウンス時間 [ms]。
    pub debounce_ms: u64,
    /// 押下時のコントローラ振動パルス時間 [us]（0 で無効）。
    pub haptic_pulse_us: u16,
    /// 反対側コントローラ基準の光線始点ローカルオフセット [m] (X, Y, Z)。
    #[serde(default = "default_pointer_offset_m", alias = "fingertipOffsetM")]
    pub pointer_offset_m: [f32; 3],
}

impl Default for TouchConfig {
    fn default() -> Self {
        Self {
            ray_max_distance_m: default_ray_max_distance_m(),
            debounce_ms: 350,
            haptic_pulse_us: 1800,
            // コントローラ先端（前方 -Z へ 5.5cm）を光線の始点とする
            pointer_offset_m: default_pointer_offset_m(),
        }
    }
}

impl TouchConfig {
    /// 光線距離・デバウンス・振動時間・光線始点オフセットを安全な有限範囲へ補正する。
    pub(crate) fn sanitized(&self) -> Self {
        let d = Self::default();
        let offset =
            |i: usize| sanitize_f32(self.pointer_offset_m[i], d.pointer_offset_m[i], -0.50, 0.50);
        Self {
            ray_max_distance_m: sanitize_f32(
                self.ray_max_distance_m,
                d.ray_max_distance_m,
                0.05,
                3.0,
            ),
            debounce_ms: self.debounce_ms.min(60_000),
            haptic_pulse_us: self.haptic_pulse_us.min(3_999),
            pointer_offset_m: [offset(0), offset(1), offset(2)],
        }
    }
}

/// パネルを置く場所の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PanelPlacement {
    /// 手首に付ける腕時計型（`mount_preset` に従う）。腕を顔へ向けたときに表示する。
    #[default]
    Wrist,
    /// 視界に固定する（頭の動きに追従し、常に視界の同じ位置へ表示する）。
    /// 置き方は [`HeadLockedConfig`] に従う。
    HeadLocked,
}

impl PanelPlacement {
    /// 日本語の表示ラベル。
    pub const fn label_ja(self) -> &'static str {
        match self {
            Self::Wrist => "手首",
            Self::HeadLocked => "視界に固定",
        }
    }
}

/// 視界固定時にボタン群を置く側。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScreenSide {
    /// 視界の左側。
    Left,
    /// 視界の右側。
    #[default]
    Right,
}

impl ScreenSide {
    /// 反対側を返す。
    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    /// 日本語の表示ラベル。
    pub const fn label_ja(self) -> &'static str {
        match self {
            Self::Left => "左",
            Self::Right => "右",
        }
    }
}

/// 視界固定時に情報欄（タイトル・ステータスバッジ）を置く位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HudInfoPosition {
    /// ボタン群の上。
    #[default]
    Above,
    /// ボタン群の下。
    Below,
    /// ボタン群と反対側の視界の端。
    OppositeSide,
    /// 情報欄を表示しない。
    Hidden,
}

impl HudInfoPosition {
    /// 日本語の表示ラベル。
    pub const fn label_ja(self) -> &'static str {
        match self {
            Self::Above => "ボタンの上",
            Self::Below => "ボタンの下",
            Self::OppositeSide => "反対側",
            Self::Hidden => "表示しない",
        }
    }
}

/// 視界固定時にボタンを指して押す手。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PointerHand {
    /// 左右どちらの手でも押せる（光線がボタン群に当たっている手で押す）。
    #[default]
    Either,
    /// 左手だけで押す。
    Left,
    /// 右手だけで押す。
    Right,
}

impl PointerHand {
    /// 指定した手で押せるかどうかを返す。
    pub const fn allows(self, hand: HandSide) -> bool {
        matches!(
            (self, hand),
            (Self::Either, _) | (Self::Left, HandSide::Left) | (Self::Right, HandSide::Right)
        )
    }
}

/// 視界固定（[`PanelPlacement::HeadLocked`]）時の置き方と見た目の設定。
///
/// 角度は視線の正面を基準とし、ボタン群の中心を置く方向を表す。
/// `horizontal_angle_deg` は正面から `side` 側へ振る角度、`vertical_angle_deg` は上方向を正とする。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HeadLockedConfig {
    /// ボタン群を置く側。
    pub side: ScreenSide,
    /// 情報欄を置く位置。
    pub info_position: HudInfoPosition,
    /// 正面から `side` 側へ振る角度 [deg]（`0..=60`）。
    pub horizontal_angle_deg: f32,
    /// 正面からの上下角度 [deg]（上が正、`-45..=45`）。
    pub vertical_angle_deg: f32,
    /// 目からパネルまでの距離 [m]（`0.3..=3.0`）。
    pub distance_m: f32,
    /// ボタン群の横幅 [m]（高さはアスペクト比 512:640 から自動算出）。
    pub buttons_width_m: f32,
    /// 情報欄の横幅 [m]（高さはアスペクト比から自動算出）。
    pub info_width_m: f32,
    /// カーソルが合っていないボタンの不透明度（`0.1..=1.0`）。
    pub idle_alpha: f32,
    /// 情報欄の不透明度（`0.1..=1.0`）。
    pub info_alpha: f32,
    /// ボタンを押せる手。
    pub pointer_hand: PointerHand,
    /// 光線がボタン群へ届く最大距離 [m]（`0.3..=3.0`）。
    pub ray_max_distance_m: f32,
}

impl Default for HeadLockedConfig {
    fn default() -> Self {
        Self {
            side: ScreenSide::Right,
            info_position: HudInfoPosition::Above,
            horizontal_angle_deg: 24.0,
            vertical_angle_deg: -10.0,
            distance_m: 0.9,
            buttons_width_m: 0.20,
            info_width_m: 0.20,
            idle_alpha: 0.45,
            info_alpha: 0.85,
            pointer_hand: PointerHand::Either,
            ray_max_distance_m: 2.5,
        }
    }
}

impl HeadLockedConfig {
    /// 非有限値や極端な値を安全な有限範囲へ補正したコピーを返す。
    pub(crate) fn sanitized(&self) -> Self {
        let d = Self::default();
        Self {
            side: self.side,
            info_position: self.info_position,
            horizontal_angle_deg: sanitize_f32(
                self.horizontal_angle_deg,
                d.horizontal_angle_deg,
                0.0,
                60.0,
            ),
            vertical_angle_deg: sanitize_f32(
                self.vertical_angle_deg,
                d.vertical_angle_deg,
                -45.0,
                45.0,
            ),
            distance_m: sanitize_f32(self.distance_m, d.distance_m, 0.3, 3.0),
            buttons_width_m: sanitize_f32(self.buttons_width_m, d.buttons_width_m, 0.05, 1.0),
            info_width_m: sanitize_f32(self.info_width_m, d.info_width_m, 0.05, 1.0),
            idle_alpha: sanitize_f32(self.idle_alpha, d.idle_alpha, 0.1, 1.0),
            info_alpha: sanitize_f32(self.info_alpha, d.info_alpha, 0.1, 1.0),
            pointer_hand: self.pointer_hand,
            ray_max_distance_m: sanitize_f32(
                self.ray_max_distance_m,
                d.ray_max_distance_m,
                0.3,
                3.0,
            ),
        }
    }
}

fn default_auto_evade_external() -> bool {
    true
}

fn default_evade_sort_order_boost() -> u32 {
    200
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
        }
    }
}

impl OverlayConfig {
    /// パネル横幅 [m] を安全な有限範囲（`0.03..=1.0`）へ補正して返す。
    pub(crate) fn sanitized_width_m(&self) -> f32 {
        sanitize_f32(self.width_m, Self::default().width_m, 0.03, 1.0)
    }

    /// パネル不透明度を安全な有限範囲（`0.1..=1.0`）へ補正して返す。
    pub(crate) fn sanitized_alpha(&self) -> f32 {
        sanitize_f32(self.alpha, Self::default().alpha, 0.1, 1.0)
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

/// デバイスまたはパネルの 3D ワールド姿勢診断情報。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoseDiagnostics {
    /// ワールド座標位置 `[x, y, z]` [m]。
    pub position_m: [f32; 3],
    /// ローカル前方ベクトル（`-Z`、HMD 視線またはコントローラ前方）。
    pub forward: [f32; 3],
    /// ローカル前面法線ベクトル（`+Z`、パネル正面方向）。
    pub normal: [f32; 3],
    /// ローカル上方向ベクトル（`+Y`）。
    pub up: [f32; 3],
    /// 生の OpenVR 3x4 行優先変換行列。
    pub matrix: [[f32; 4]; 3],
}

impl PoseDiagnostics {
    /// OpenVR 互換 3x4 行優先変換行列から姿勢診断情報を構築する。
    pub const fn from_matrix(m: [[f32; 4]; 3]) -> Self {
        Self {
            position_m: [m[0][3], m[1][3], m[2][3]],
            forward: [-m[0][2], -m[1][2], -m[2][2]],
            normal: [m[0][2], m[1][2], m[2][2]],
            up: [m[0][1], m[1][1], m[2][1]],
            matrix: m,
        }
    }
}

/// 実機デバッグ診断モード向けのフレーム詳細スナップショット（`f32` 値を直接保持）。
///
/// [`OverlayRuntimeStatus`] の `Eq` derive を維持するため、浮動小数点の生計測値はこちらへ分離する。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayDiagnostics {
    /// スナップショット取得 UNIX 時刻 [ms]。
    pub timestamp_unix_ms: u64,
    /// SteamVR / OpenVR に接続中かどうか。
    pub steamvr_connected: bool,
    /// 使用中バックエンド名。
    pub backend_name: String,
    /// 現在 VR 空間上で可視状態かどうか。
    pub visible: bool,
    /// 設定上の装着プリセット。
    pub configured_mount_preset: MountPreset,
    /// 自動退避適用後の実効装着プリセット。
    pub effective_mount_preset: MountPreset,
    /// 外部オーバーレイ競合により現在自動退避中かどうか。
    pub auto_evaded: bool,
    /// 競合ブースト適用後の実効 `sort_order`。
    pub effective_sort_order: u32,
    /// HMD ワールド姿勢。
    pub hmd_pose: Option<PoseDiagnostics>,
    /// 左手コントローラの OpenVR デバイスインデックス。
    pub left_controller_index: Option<u32>,
    /// 右手コントローラの OpenVR デバイスインデックス。
    pub right_controller_index: Option<u32>,
    /// 左手コントローラワールド姿勢。
    pub left_controller_pose: Option<PoseDiagnostics>,
    /// 右手コントローラワールド姿勢。
    pub right_controller_pose: Option<PoseDiagnostics>,
    /// オーバーレイパネルのワールド姿勢。
    pub panel_world_pose: Option<PoseDiagnostics>,
    /// 反対手コントローラの光線が当たったパネルローカル U 座標（左端 `0.0` .. 右端 `1.0`）。
    pub touch_local_u: Option<f32>,
    /// 反対手コントローラの光線が当たったパネルローカル V 座標（上端 `0.0` .. 下端 `1.0`）。
    pub touch_local_v: Option<f32>,
    /// 反対手コントローラの光線始点からパネル面までの距離 [m]。
    pub pointer_distance_m: Option<f32>,
    /// 反対手コントローラのトリガーを引いているかどうか。
    #[serde(default)]
    pub trigger_pressed: bool,
    /// ホバー圏内または押下中によるチラ見ロック状態かどうか。
    pub interaction_locked: bool,
    /// カーソルがパネル上にある状態でトリガーを引いているかどうか。
    pub cursor_pressing: bool,
    /// 現在ホバー中のターゲット ID。
    pub hovered_button_id: Option<String>,
    /// HMD とパネル中心の距離 [m]。
    pub watch_distance_m: Option<f32>,
    /// パネル前面法線と HMD 方向ベクトル間の角度 [deg]。
    pub watch_normal_angle_deg: Option<f32>,
    /// HMD 視線ベクトルとパネル方向ベクトル間の角度 [deg]。
    pub watch_gaze_angle_deg: Option<f32>,
    /// 検出されている外部オーバーレイ表示名一覧。
    pub external_conflicts: Vec<String>,
    /// 同一手上で検出されている対応ピア一覧。
    pub peers: Vec<PeerInfo>,
    /// 自アプリがアクティブピアかどうか。
    pub is_active_peer: bool,
    /// 現在のアクティブピア ID。
    pub active_peer_id: Option<String>,
    /// `StackedOffset` モード時の並び順インデックス。
    pub stack_index: usize,
    /// 1 行のフォーマット済み診断要約。
    pub summary: String,
}

impl OverlayDiagnostics {
    /// 現在の診断フィールドから人間可読な 1 行要約を生成する。
    pub fn format_summary(&self) -> String {
        let fmt_pose = |name: &str, pose: Option<PoseDiagnostics>| -> String {
            match pose {
                Some(p) => format!(
                    "{name}=[{:.3},{:.3},{:.3}]",
                    p.position_m[0], p.position_m[1], p.position_m[2]
                ),
                None => format!("{name}=none"),
            }
        };

        let watch = match (
            self.watch_distance_m,
            self.watch_normal_angle_deg,
            self.watch_gaze_angle_deg,
        ) {
            (Some(dist), Some(norm), Some(gaze)) => format!(
                "watch=(dist={dist:.3}m,norm={norm:.1}deg,gaze={gaze:.1}deg,lock={})",
                self.interaction_locked
            ),
            _ => format!("watch=none(lock={})", self.interaction_locked),
        };

        let touch = match (
            self.touch_local_u,
            self.touch_local_v,
            self.pointer_distance_m,
        ) {
            (Some(u), Some(v), Some(dist)) => format!(
                "touch=(u={u:.3},v={v:.3},dist={dist:.3}m,trigger={},press={},hover={})",
                self.trigger_pressed,
                self.cursor_pressing,
                self.hovered_button_id.as_deref().unwrap_or("-")
            ),
            _ => "touch=none".to_string(),
        };

        let conflicts = if self.external_conflicts.is_empty() {
            "[]".to_string()
        } else {
            format!("[{}]", self.external_conflicts.join(","))
        };

        format!(
            "conn={} vis={} mount={:?}(cfg={:?},evaded={},sort={}) {} {} {} {} {} conflicts={conflicts}",
            self.steamvr_connected,
            self.visible,
            self.effective_mount_preset,
            self.configured_mount_preset,
            self.auto_evaded,
            self.effective_sort_order,
            fmt_pose("hmd", self.hmd_pose),
            fmt_pose("ctrlL", self.left_controller_pose),
            fmt_pose("ctrlR", self.right_controller_pose),
            watch,
            touch,
        )
    }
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
    /// 設定上の装着プリセット。
    pub mount_preset: MountPreset,
    /// 外部競合時の自動退避を反映した実効装着プリセット。
    #[serde(default)]
    pub effective_mount_preset: MountPreset,
    /// 外部オーバーレイ競合により現在自動退避中かどうか。
    #[serde(default)]
    pub auto_evaded: bool,
    /// 現在の共存モード。
    pub coexistence_mode: CoexistenceMode,
    /// 直近のエラー・接続待ち理由。
    pub last_error: Option<String>,
    /// 実機デバッグ診断モード有効時のフォーマット済み要約（`Eq` 維持のため文字列化）。
    #[serde(default)]
    pub diagnostics_summary: Option<String>,
}

/// ホストアプリへ通知されるオーバーレイイベント。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum OverlayEvent {
    /// ホスト定義のボタンが押された。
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

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_eq_trait<T: Eq>(_value: &T) {}

    #[test]
    fn overlay_config_deserializes_legacy_json_with_defaults() {
        let legacy_json = r#"{
            "widthM": 0.16,
            "alpha": 0.9,
            "sortOrder": 80,
            "mountPreset": "leftInnerWrist",
            "coexistenceMode": "exclusiveTab",
            "customOffset": {
                "xM": 0.0,
                "yM": 0.0,
                "zM": 0.0,
                "pitchDeg": 0.0,
                "yawDeg": 0.0,
                "rollDeg": 0.0
            },
            "watchGesture": {
                "enabled": true,
                "showNormalAngleDeg": 55.0,
                "hideNormalAngleDeg": 65.0,
                "showGazeAngleDeg": 45.0,
                "hideGazeAngleDeg": 55.0,
                "minDistanceM": 0.15,
                "maxDistanceM": 0.85
            },
            "touch": {
                "hoverDepthM": 0.045,
                "pressDepthM": 0.012,
                "releaseDepthM": 0.025,
                "debounceMs": 350,
                "hapticPulseUs": 1800,
                "fingertipOffsetM": [0.0, 0.0, -0.055]
            },
            "openvrDllPath": null,
            "peerDir": null,
            "extraExternalKeys": []
        }"#;

        let parsed: OverlayConfig = serde_json::from_str(legacy_json).expect("legacy json parse");
        assert!((parsed.width_m - 0.16).abs() < 1e-6);
        assert_eq!(parsed.sort_order, 80);
        assert!(parsed.auto_evade_external);
        assert_eq!(parsed.evade_sort_order_boost, 200);
        assert!(!parsed.diagnostics_enabled);
        assert!(parsed.diagnostics_log_path.is_none());
        assert!(parsed.font_path.is_none());
        // 旧形式の押し込み判定項目は無視し、指先オフセットは光線始点として引き継ぐ
        assert!((parsed.touch.ray_max_distance_m - 0.60).abs() < 1e-6);
        assert!((parsed.touch.pointer_offset_m[2] - (-0.055)).abs() < 1e-6);
    }

    #[test]
    fn overlay_runtime_status_maintains_eq_and_legacy_json_compat() {
        let legacy_status_json = r#"{
            "running": true,
            "steamvrConnected": true,
            "backendName": "NullBackend",
            "visible": false,
            "isActivePeer": true,
            "activePeerId": "app-a",
            "peers": [],
            "externalConflicts": ["OVR Toolkit"],
            "hoveredButtonId": null,
            "mountPreset": "leftInnerWrist",
            "coexistenceMode": "exclusiveTab",
            "lastError": null
        }"#;

        let status: OverlayRuntimeStatus =
            serde_json::from_str(legacy_status_json).expect("legacy status parse");
        assert_eq_trait(&status);
        assert_eq!(status.effective_mount_preset, MountPreset::LeftInnerWrist);
        assert!(!status.auto_evaded);
        assert!(status.diagnostics_summary.is_none());

        let mut other = status.clone();
        other.diagnostics_summary = Some("vis=true mount=LeftForearm".to_string());
        assert_ne!(status, other);
    }

    #[test]
    fn overlay_diagnostics_format_summary_and_serde_roundtrip() {
        let mut diag = OverlayDiagnostics {
            timestamp_unix_ms: 1_733_560_000_123,
            steamvr_connected: true,
            backend_name: "MockBackend".to_string(),
            visible: true,
            configured_mount_preset: MountPreset::LeftInnerWrist,
            effective_mount_preset: MountPreset::LeftForearm,
            auto_evaded: true,
            effective_sort_order: 250,
            hmd_pose: Some(PoseDiagnostics::from_matrix([
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 1.6],
                [0.0, 0.0, 1.0, 0.0],
            ])),
            left_controller_index: Some(1),
            right_controller_index: Some(2),
            left_controller_pose: Some(PoseDiagnostics::from_matrix([
                [1.0, 0.0, 0.0, -0.1],
                [0.0, 1.0, 0.0, 1.35],
                [0.0, 0.0, 1.0, -0.35],
            ])),
            right_controller_pose: None,
            panel_world_pose: None,
            touch_local_u: Some(0.5),
            touch_local_v: Some(0.35),
            pointer_distance_m: Some(0.12),
            trigger_pressed: true,
            interaction_locked: true,
            cursor_pressing: true,
            hovered_button_id: Some("record".to_string()),
            watch_distance_m: Some(0.412),
            watch_normal_angle_deg: Some(14.5),
            watch_gaze_angle_deg: Some(9.2),
            external_conflicts: vec!["OVR Toolkit".to_string()],
            peers: Vec::new(),
            is_active_peer: true,
            active_peer_id: Some("test-app".to_string()),
            stack_index: 0,
            summary: String::new(),
        };
        diag.summary = diag.format_summary();

        assert!(diag.summary.contains("mount=LeftForearm"));
        assert!(diag.summary.contains("evaded=true"));
        assert!(diag.summary.contains("sort=250"));
        assert!(
            diag.summary
                .contains("u=0.500,v=0.350,dist=0.120m,trigger=true")
        );
        assert!(
            diag.summary
                .contains("dist=0.412m,norm=14.5deg,gaze=9.2deg")
        );
        assert!(diag.summary.contains("conflicts=[OVR Toolkit]"));

        let json = serde_json::to_string(&diag).expect("serialize diagnostics");
        let restored: OverlayDiagnostics =
            serde_json::from_str(&json).expect("deserialize diagnostics");
        assert_eq!(restored, diag);
    }

    #[test]
    fn color_from_hex_parses_valid_and_rejects_non_ascii_without_panic() {
        assert_eq!(
            ColorRgba::from_hex("#006494"),
            Some(ColorRgba::rgb(0x00, 0x64, 0x94))
        );
        assert_eq!(
            ColorRgba::from_hex("  #11223344  "),
            Some(ColorRgba::rgba(0x11, 0x22, 0x33, 0x44))
        );
        // 6 バイト・8 バイトの非 ASCII 文字列でもマルチバイトスライスパニックしないこと
        assert_eq!(ColorRgba::from_hex("#赤色"), None);
        assert_eq!(ColorRgba::from_hex("赤色"), None);
        assert_eq!(ColorRgba::from_hex("#赤色ff"), None);
        assert_eq!(ColorRgba::from_hex("#😀😀"), None);
        assert_eq!(ColorRgba::from_hex("#日本語"), None);
        assert_eq!(ColorRgba::from_hex("#zzzzzz"), None);
        assert_eq!(ColorRgba::from_hex(""), None);
    }

    #[test]
    fn config_sanitization_clamps_non_finite_and_out_of_range_values() {
        let cfg = OverlayConfig {
            width_m: f32::NAN,
            alpha: f32::INFINITY,
            custom_offset: CustomOffset {
                x_m: f32::NAN,
                y_m: 99.0,
                z_m: f32::NEG_INFINITY,
                pitch_deg: 1000.0,
                yaw_deg: f32::NAN,
                roll_deg: -900.0,
            },
            watch_gesture: WatchGestureConfig {
                enabled: true,
                show_normal_angle_deg: f32::NAN,
                hide_normal_angle_deg: 10.0,
                show_gaze_angle_deg: -5.0,
                hide_gaze_angle_deg: f32::INFINITY,
                min_distance_m: 2.0,
                max_distance_m: 0.5,
            },
            touch: TouchConfig {
                ray_max_distance_m: f32::NAN,
                debounce_ms: u64::MAX,
                haptic_pulse_us: u16::MAX,
                pointer_offset_m: [f32::NAN, 10.0, f32::NEG_INFINITY],
            },
            ..OverlayConfig::default()
        };

        assert!((cfg.sanitized_width_m() - 0.145).abs() < 1e-6);
        assert!((cfg.sanitized_alpha() - 0.94).abs() < 1e-6);

        let off = cfg.custom_offset.sanitized();
        assert_eq!(off.x_m, 0.0);
        assert_eq!(off.y_m, 2.0);
        assert_eq!(off.z_m, 0.0);
        assert_eq!(off.pitch_deg, 360.0);
        assert_eq!(off.yaw_deg, 0.0);
        assert_eq!(off.roll_deg, -360.0);

        let wg = cfg.watch_gesture.sanitized();
        assert!(wg.hide_normal_angle_deg >= wg.show_normal_angle_deg);
        assert!(wg.hide_gaze_angle_deg >= wg.show_gaze_angle_deg);
        assert!(wg.max_distance_m > wg.min_distance_m);

        let tc = cfg.touch.sanitized();
        assert!((tc.ray_max_distance_m - 0.60).abs() < 1e-6);
        assert!(tc.debounce_ms <= 60_000);
        assert!(tc.haptic_pulse_us <= 3_999);
        assert!(tc.pointer_offset_m.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn partial_json_deserializes_with_defaults_for_config_structs() {
        let empty_cfg: OverlayConfig = serde_json::from_str("{}").expect("empty OverlayConfig");
        assert_eq!(empty_cfg, OverlayConfig::default());

        let partial_json = r#"{
            "widthM": 0.2,
            "customOffset": { "xM": 0.05 },
            "watchGesture": { "enabled": false },
            "touch": { "debounceMs": 500 }
        }"#;
        let partial: OverlayConfig = serde_json::from_str(partial_json).expect("partial config");
        let defaults = OverlayConfig::default();
        assert!((partial.width_m - 0.2).abs() < 1e-6);
        assert!((partial.alpha - defaults.alpha).abs() < 1e-6);
        assert!((partial.custom_offset.x_m - 0.05).abs() < 1e-6);
        assert_eq!(partial.custom_offset.y_m, 0.0);
        assert!(!partial.watch_gesture.enabled);
        assert_eq!(
            partial.watch_gesture.show_normal_angle_deg,
            defaults.watch_gesture.show_normal_angle_deg
        );
        assert_eq!(partial.touch.debounce_ms, 500);
        assert_eq!(
            partial.touch.haptic_pulse_us,
            defaults.touch.haptic_pulse_us
        );
    }
}
