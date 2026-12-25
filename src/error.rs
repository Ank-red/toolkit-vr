//! クレート共通エラー型。

use thiserror::Error;

/// VR オーバーレイ処理で発生し得るエラー。
#[derive(Debug, Error)]
pub enum OverlayError {
    /// OpenVR ランタイム DLL が見つからない、または読み込めない。
    #[error("OpenVR ランタイムを読み込めませんでした: {0}")]
    RuntimeNotFound(String),

    /// OpenVR 初期化・インタフェース取得に失敗した。
    #[error("OpenVR 初期化に失敗しました (code={code}): {message}")]
    OpenVrInit {
        /// OpenVR の `EVRInitError` コード。
        code: i32,
        /// エラー詳細メッセージ。
        message: String,
    },

    /// OpenVR オーバーレイ API がエラーコードを返した。
    #[error("OpenVR オーバーレイ操作に失敗しました ({op}, code={code})")]
    OpenVrOverlay {
        /// 失敗した操作名。
        op: &'static str,
        /// OpenVR の `EVROverlayError` コード。
        code: i32,
    },

    /// パネル描画または PNG エンコードに失敗した。
    #[error("パネル描画に失敗しました: {0}")]
    Render(String),

    /// ピア調停ファイルの I/O に失敗した。
    #[error("ピア調停 I/O エラー: {0}")]
    Io(#[from] std::io::Error),

    /// JSON シリアライズ・デシリアライズに失敗した。
    #[error("JSON 変換エラー: {0}")]
    Json(#[from] serde_json::Error),

    /// バックグラウンドスレッドが終了済み、または起動に失敗した。
    #[error("オーバーレイマネージャエラー: {0}")]
    Manager(String),
}
