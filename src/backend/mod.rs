//! VR ランタイムバックエンド抽象およびテスト用 `NullBackend`。

// OpenVR C ABI および Windows D3D11 COM との FFI 境界はこのモジュール配下に限定して許可する。
#![allow(unsafe_code)]

#[cfg(windows)]
mod d3d11;
pub mod openvr;

pub use openvr::{
    VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION, VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS,
    is_steamvr_running,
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
    /// 左手コントローラのトリガー押し込み量 (0.0..=1.0、取得できない場合は 0.0)。
    pub left_trigger: f32,
    /// 右手コントローラのトリガー押し込み量 (0.0..=1.0、取得できない場合は 0.0)。
    pub right_trigger: f32,
    /// 左手コントローラ先端（指す位置）のワールド姿勢。-Z が指す向き。取得できない場合は `None`。
    pub left_pointer_pose: Option<Mat34>,
    /// 右手コントローラ先端（指す位置）のワールド姿勢。-Z が指す向き。取得できない場合は `None`。
    pub right_pointer_pose: Option<Mat34>,
}

/// パネル本体とは別に重ねて表示する補助オーバーレイのスロット。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverlaySlot {
    /// パネル上に重ねる光線カーソル専用オーバーレイ。
    Cursor,
    /// 視界固定時にタイトル・ステータスバッジを表示する情報欄オーバーレイ。
    Info,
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
    /// 自前の光線判定で操作するため、OVR Toolkit / XSOverlay 等のレーザーフォーカスと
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

    /// パネル本体以外の補助オーバーレイを作成する（既に存在する場合は再利用）。
    ///
    /// 対応しないバックエンドは `Ok(false)` を返す。
    /// - [`OverlaySlot::Cursor`][]: カーソルを別オーバーレイへ分け、移動時のパネル画像再転送を避ける。
    ///   非対応時はカーソルをパネル画像へ合成して表示する。
    /// - [`OverlaySlot::Info`][]: 視界固定時の情報欄を表示する。非対応時は情報欄を表示しない。
    fn ensure_slot_overlay(
        &mut self,
        _slot: OverlaySlot,
        _key: &str,
        _name: &str,
    ) -> Result<bool, OverlayError> {
        Ok(false)
    }

    /// 補助オーバーレイの画像（トップダウン RGBA8888）・横幅 [m]・描画優先度を設定する。
    fn set_slot_appearance(
        &mut self,
        _slot: OverlaySlot,
        _width: u32,
        _height: u32,
        _rgba: &[u8],
        _width_m: f32,
        _sort_order: u32,
    ) -> Result<(), OverlayError> {
        Ok(())
    }

    /// 補助オーバーレイを指定デバイスの相対姿勢へ置いて表示する。`None` で非表示にする。
    fn set_slot_pose(
        &mut self,
        _slot: OverlaySlot,
        _device_index: u32,
        _transform: Option<&Mat34>,
    ) -> Result<(), OverlayError> {
        Ok(())
    }

    /// 既知の外部オーバーレイキーを探索し、検出された表示名一覧を返す。
    fn detect_external_overlays(&mut self, extra_keys: &[String]) -> Vec<String>;

    /// ランタイム内部のオーバーレイイベントキューを上限件数付きで排出し、処理件数を返す。
    ///
    /// 自前の光線判定で操作する構成でも、OpenVR 内部のイベントキュー溢れによる
    /// 長時間稼働ハングを防ぐために毎ティック呼び出す。
    fn drain_events(&mut self) -> usize {
        0
    }

    /// 受動接続モードで接続を試行できるほど VR ランタイムが起動中かどうかを返す。
    fn is_runtime_available(&self) -> bool {
        true
    }

    /// 直近の `drain_events` でランタイム終了要求（`VREvent_Quit` 等）を検知したかを取得・リセットする。
    fn take_quit_requested(&mut self) -> bool {
        false
    }
}

/// OpenVR の HMD のデバイス番号（視界固定時に相対姿勢の基準として使う）。
pub const HMD_DEVICE_INDEX: u32 = 0;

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
    cursor_overlay_supported: bool,
    cursor_visible: bool,
    cursor_appearance_count: u32,
    info_overlay_supported: bool,
    info_visible: bool,
    info_appearance_count: u32,
    last_transform: Option<(u32, Mat34)>,
    drain_events_calls: u32,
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
            cursor_overlay_supported: false,
            cursor_visible: false,
            cursor_appearance_count: 0,
            info_overlay_supported: false,
            info_visible: false,
            info_appearance_count: 0,
            last_transform: None,
            drain_events_calls: 0,
        }
    }

    /// 情報欄オーバーレイに対応したことにする（テスト検証用）。
    #[must_use]
    pub const fn with_info_overlay(mut self) -> Self {
        self.info_overlay_supported = true;
        self
    }

    /// 情報欄オーバーレイが表示中かどうかを返す（テスト検証用）。
    pub const fn info_visible(&self) -> bool {
        self.info_visible
    }

    /// 情報欄オーバーレイの見た目を設定した回数を返す（テスト検証用）。
    pub const fn info_appearance_count(&self) -> u32 {
        self.info_appearance_count
    }

    /// パネルオーバーレイに最後に設定した `(デバイス番号, 相対姿勢)` を返す（テスト検証用）。
    pub const fn last_transform(&self) -> Option<(u32, Mat34)> {
        self.last_transform
    }

    /// パネルオーバーレイが表示中かどうかを返す（テスト検証用）。
    pub const fn visible(&self) -> bool {
        self.visible
    }

    /// カーソル専用オーバーレイに対応したことにする（テスト検証用）。
    #[must_use]
    pub const fn with_cursor_overlay(mut self) -> Self {
        self.cursor_overlay_supported = true;
        self
    }

    /// カーソル専用オーバーレイが表示中かどうかを返す（テスト検証用）。
    pub const fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    /// カーソル専用オーバーレイの見た目を設定した回数を返す（テスト検証用）。
    pub const fn cursor_appearance_count(&self) -> u32 {
        self.cursor_appearance_count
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

    /// `drain_events` が呼ばれた回数を返す（テスト検証用）。
    pub const fn drain_events_calls(&self) -> u32 {
        self.drain_events_calls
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
        self.cursor_visible = false;
        self.info_visible = false;
    }

    fn ensure_overlay(&mut self, _key: &str, _name: &str) -> Result<(), OverlayError> {
        Ok(())
    }

    fn poll_tracking(&mut self) -> Result<TrackingSnapshot, OverlayError> {
        Ok(self.tracking.clone())
    }

    fn set_overlay_transform_relative(
        &mut self,
        device_index: u32,
        transform: &Mat34,
    ) -> Result<(), OverlayError> {
        self.last_transform = Some((device_index, *transform));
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

    fn ensure_slot_overlay(
        &mut self,
        slot: OverlaySlot,
        _key: &str,
        _name: &str,
    ) -> Result<bool, OverlayError> {
        Ok(match slot {
            OverlaySlot::Cursor => self.cursor_overlay_supported,
            OverlaySlot::Info => self.info_overlay_supported,
        })
    }

    fn set_slot_appearance(
        &mut self,
        slot: OverlaySlot,
        _width: u32,
        _height: u32,
        _rgba: &[u8],
        _width_m: f32,
        _sort_order: u32,
    ) -> Result<(), OverlayError> {
        let count = match slot {
            OverlaySlot::Cursor => &mut self.cursor_appearance_count,
            OverlaySlot::Info => &mut self.info_appearance_count,
        };
        *count = count.saturating_add(1);
        Ok(())
    }

    fn set_slot_pose(
        &mut self,
        slot: OverlaySlot,
        _device_index: u32,
        transform: Option<&Mat34>,
    ) -> Result<(), OverlayError> {
        let visible = match slot {
            OverlaySlot::Cursor => &mut self.cursor_visible,
            OverlaySlot::Info => &mut self.info_visible,
        };
        *visible = transform.is_some();
        Ok(())
    }

    fn detect_external_overlays(&mut self, _extra_keys: &[String]) -> Vec<String> {
        self.external_conflicts.clone()
    }

    fn drain_events(&mut self) -> usize {
        self.drain_events_calls = self.drain_events_calls.saturating_add(1);
        0
    }
}
