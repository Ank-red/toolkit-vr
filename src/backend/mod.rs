//! VR ランタイムバックエンド抽象およびテスト用 `NullBackend`。

pub mod openvr;

pub use openvr::{
    VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION, VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS,
};

use crate::error::OverlayError;
use crate::math::Mat34;

/// 1 フレーム分の HMD・左右コントローラトラッキングスナップショット。
#[derive(Debug, Clone, Default)]
pub struct TrackingSnapshot {
    /// HMD のワールド変換行列。
    pub hmd: Option<Mat34>,
    /// 左手コントローラの OpenVR デバイスインデックス。
    pub left_controller_index: Option<u32>,
    /// 右手コントローラの OpenVR デバイスインデックス。
    pub right_controller_index: Option<u32>,
    /// 左手コントローラのワールド変換行列。
    pub left_pose: Option<Mat34>,
    /// 右手コントローラのワールド変換行列。
    pub right_pose: Option<Mat34>,
}

/// オーバーレイランタイム（SteamVR / テストモック）の共通バックエンドトレイト。
pub trait OverlayBackend: Send {
    /// バックエンドの識別名を返す。
    fn backend_name(&self) -> String;

    /// 現在ランタイムへ接続済みかどうかを返す。
    fn is_connected(&self) -> bool;

    /// ランタイムへの接続を試行する。
    fn try_connect(&mut self, dll_override: Option<&str>) -> Result<(), OverlayError>;

    /// オーバーレイを破棄してランタイムから切断する。
    fn disconnect(&mut self);

    /// オーバーレイハンドルを作成する（既に存在する場合は再利用）。
    fn ensure_overlay(&mut self, key: &str, name: &str) -> Result<(), OverlayError>;

    /// 現在のトラッキング姿勢を取得する。
    fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError>;

    /// オーバーレイを指定デバイスの相対姿勢に設定する。
    fn set_overlay_transform_relative(
        &mut self,
        device_index: u32,
        transform: &Mat34,
    ) -> Result<(), OverlayError>;

    /// オーバーレイの横幅 [m] を設定する。
    fn set_overlay_width_meters(&mut self, width_m: f32) -> Result<(), OverlayError>;

    /// オーバーレイの不透明度 (0.0..=1.0) を設定する。
    fn set_overlay_alpha(&mut self, alpha: f32) -> Result<(), OverlayError>;

    /// オーバーレイの描画優先度を設定する。
    fn set_overlay_sort_order(&mut self, sort_order: u32) -> Result<(), OverlayError>;

    /// オーバーレイの入力方式を無効化（`VROverlayInputMethod_None`）する。
    ///
    /// 物理タッチ専用時に OVR Toolkit / XSOverlay 等のレーザーフォーカスと
    /// 衝突しないよう明示設定するために使用する。
    fn set_overlay_input_method_none(&mut self) -> Result<(), OverlayError> {
        Ok(())
    }

    /// オーバーレイのテクスチャ UV 範囲を明示設定する。
    fn set_overlay_texture_bounds(
        &mut self,
        _u_min: f32,
        _v_min: f32,
        _u_max: f32,
        _v_max: f32,
    ) -> Result<(), OverlayError> {
        Ok(())
    }

    /// オーバーレイのフラグ（OpenVR `VROverlayFlags`）を設定する。
    fn set_overlay_flag(&mut self, _flag: i32, _enabled: bool) -> Result<(), OverlayError> {
        Ok(())
    }

    /// オーバーレイの表示／非表示を切り替える。
    fn set_overlay_visible(&mut self, visible: bool) -> Result<(), OverlayError>;

    /// トップダウン RGBA8888 テクスチャをアップロードする。
    fn upload_rgba_texture(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), OverlayError>;

    /// コントローラへ短い触覚ハプティクスパルスを送る。
    fn trigger_haptic_pulse(&mut self, device_index: u32, duration_us: u16);

    /// 既知の外部オーバーレイキーを探索し、検出された表示名一覧を返す。
    fn detect_external_overlays(&mut self, extra_keys: &[String]) -> Vec<String>;
}

/// 非 VR 環境や単体テスト向けのノーオペレーションバックエンド。
#[derive(Debug, Default)]
pub struct NullBackend {
    connected: bool,
    visible: bool,
    tracking: TrackingSnapshot,
    external_conflicts: Vec<String>,
    last_sort_order: Option<u32>,
    applied_flags: Vec<(i32, bool)>,
    last_haptic_count: u32,
    upload_count: u32,
}

impl NullBackend {
    /// テスト用スナップショットを事前設定した `NullBackend` を作成する。
    pub fn with_tracking(tracking: TrackingSnapshot) -> Self {
        Self {
            connected: false,
            visible: false,
            tracking,
            external_conflicts: Vec::new(),
            last_sort_order: None,
            applied_flags: Vec::new(),
            last_haptic_count: 0,
            upload_count: 0,
        }
    }

    /// 検出されたことにする外部オーバーレイ名を設定する。
    pub fn set_external_conflicts(&mut self, conflicts: Vec<String>) {
        self.external_conflicts = conflicts;
    }

    /// 最後に適用された `sort_order` を返す（テスト検証用）。
    pub const fn last_sort_order(&self) -> Option<u32> {
        self.last_sort_order
    }

    /// 適用されたオーバーレイフラグ履歴 `(flag, enabled)` を返す（テスト検証用）。
    pub fn applied_flags(&self) -> &[(i32, bool)] {
        &self.applied_flags
    }

    /// テクスチャアップロード回数を返す（テスト検証用）。
    pub const fn upload_count(&self) -> u32 {
        self.upload_count
    }

    /// ハプティクス発火回数を返す（テスト検証用）。
    pub const fn haptic_count(&self) -> u32 {
        self.last_haptic_count
    }
}

impl OverlayBackend for NullBackend {
    fn backend_name(&self) -> String {
        "NullBackend".to_string()
    }

    fn is_connected(&self) -> bool {
        self.connected
    }

    fn try_connect(&mut self, _dll_override: Option<&str>) -> Result<(), OverlayError> {
        self.connected = true;
        Ok(())
    }

    fn disconnect(&mut self) {
        self.connected = false;
        self.visible = false;
    }

    fn ensure_overlay(&mut self, _key: &str, _name: &str) -> Result<(), OverlayError> {
        Ok(())
    }

    fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError> {
        Ok(self.tracking.clone())
    }

    fn set_overlay_transform_relative(
        &mut self,
        _device_index: u32,
        _transform: &Mat34,
    ) -> Result<(), OverlayError> {
        Ok(())
    }

    fn set_overlay_width_meters(&mut self, _width_m: f32) -> Result<(), OverlayError> {
        Ok(())
    }

    fn set_overlay_alpha(&mut self, _alpha: f32) -> Result<(), OverlayError> {
        Ok(())
    }

    fn set_overlay_sort_order(&mut self, sort_order: u32) -> Result<(), OverlayError> {
        self.last_sort_order = Some(sort_order);
        Ok(())
    }

    fn set_overlay_flag(&mut self, flag: i32, enabled: bool) -> Result<(), OverlayError> {
        self.applied_flags.push((flag, enabled));
        Ok(())
    }

    fn set_overlay_visible(&mut self, visible: bool) -> Result<(), OverlayError> {
        self.visible = visible;
        Ok(())
    }

    fn upload_rgba_texture(
        &mut self,
        _width: u32,
        _height: u32,
        _rgba: &[u8],
    ) -> Result<(), OverlayError> {
        self.upload_count = self.upload_count.saturating_add(1);
        Ok(())
    }

    fn trigger_haptic_pulse(&mut self, _device_index: u32, _duration_us: u16) {
        self.last_haptic_count = self.last_haptic_count.saturating_add(1);
    }

    fn detect_external_overlays(&mut self, _extra_keys: &[String]) -> Vec<String> {
        self.external_conflicts.clone()
    }
}
