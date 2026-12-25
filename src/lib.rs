//! SteamVR / OpenVR 向け腕時計型オーバーレイクレート（`toolkit-vr`）。
//!
//! - 腕時計チラ見ジェスチャー連動表示（ヒステリシス付き）
//! - 反対側コントローラで指してトリガーで押す操作の判定・触覚ハプティクス
//! - 視界固定表示（ボタン群・情報欄を視界の端へ置き、左右どちらの手でも指して押す）
//! - 本クレート採用アプリ間の自動ピア検知とタブ切替 / 肘側スタック並列表示
//! - 外部オーバーレイ（VRCX-0 等）干渉検知および装着プリセット切替
//! - `libloading` によるゼロ CMake / 動的 OpenVR ロード

pub mod backend;
pub mod coordinator;
pub mod error;
pub mod gesture;
pub mod manager;
pub mod math;
#[cfg(feature = "osc-relay")]
pub mod osc_relay;
pub mod renderer;
pub mod types;
pub mod updater;

pub use backend::{
    NullBackend, OverlayBackend, OverlaySlot, TrackingSnapshot,
    VR_OVERLAY_FLAG_HIDE_LASER_INTERSECTION, VR_OVERLAY_FLAG_SORT_WITH_NON_SCENE_OVERLAYS,
    is_steamvr_running,
};
pub use error::OverlayError;
pub use manager::{VrOverlayHandle, VrOverlayManager};
pub use renderer::{PANEL_HEIGHT, PANEL_WIDTH, has_bundled_font, recommended_minimap_size};
pub use types::{
    AppIdentity, BadgeTone, ButtonStyle, CoexistenceMode, ColorRgba, CustomOffset, HandSide,
    HeadLockedConfig, HudInfoPosition, MINIMAP_RAW_HEADER_BYTES, MountPreset, OverlayButton,
    OverlayConfig, OverlayDiagnostics, OverlayEvent, OverlayRuntimeStatus, OverlayUiConfig,
    PanelImage, PanelPlacement, PanelSpec, PeerInfo, PointerHand, PoseDiagnostics, ScreenSide,
    StatusBadge, TouchConfig, WatchGestureConfig,
};

#[cfg(test)]
mod op25_tests;
