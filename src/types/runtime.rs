//! オーバーレイのピア情報・診断スナップショット・ランタイム状態・イベント型定義。

use serde::{Deserialize, Serialize};

use super::{CoexistenceMode, HandSide, MountPreset};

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

impl OverlayRuntimeStatus {
    /// オーバーレイ停止中状態のステータスを生成する。
    pub fn stopped(config: &super::OverlayConfig) -> Self {
        Self {
            running: false,
            steamvr_connected: false,
            backend_name: "OpenVR (停止中)".to_string(),
            visible: false,
            is_active_peer: false,
            active_peer_id: None,
            peers: Vec::new(),
            external_conflicts: Vec::new(),
            hovered_button_id: None,
            mount_preset: config.mount_preset,
            effective_mount_preset: config.mount_preset,
            auto_evaded: false,
            coexistence_mode: config.coexistence_mode,
            last_error: None,
            diagnostics_summary: None,
        }
    }

    /// SteamVR 起動待ち（受動待機）状態のステータスを生成する。
    pub fn waiting(config: &super::OverlayConfig) -> Self {
        Self {
            running: true,
            steamvr_connected: false,
            backend_name: "OpenVR (SteamVR 起動待ち)".to_string(),
            visible: false,
            is_active_peer: false,
            active_peer_id: None,
            peers: Vec::new(),
            external_conflicts: Vec::new(),
            hovered_button_id: None,
            mount_preset: config.mount_preset,
            effective_mount_preset: config.mount_preset,
            auto_evaded: false,
            coexistence_mode: config.coexistence_mode,
            last_error: Some(
                "SteamVR が起動すると自動で接続します（強制起動は行いません）".to_string(),
            ),
            diagnostics_summary: None,
        }
    }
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
