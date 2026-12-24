//! Tauri / OpenVR 非依存のループバック限定 OSC Leader/Follower 共有リレー (`osc-relay` feature)。

mod protocol;
mod runner;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::UdpSocket;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

pub use protocol::{
    DEFAULT_UI_EMIT_INTERVAL, OSC_ADDR_CAMERA_POSE, OSC_ADDR_USERCAMERA_PREFIX, RELAY_ADDR_ACK,
    RELAY_ADDR_PREFIX, RELAY_ADDR_SUB, RELAY_ADDR_UNSUB, RELAY_ADDR_YIELD, validate_osc_config,
};

use protocol::{disable_udp_connreset, format_socket_addr};
use runner::{ActiveRelay, run_relay_loop, try_subscribe_follower};

/// `OscRelayHandle::stop` が `Yield` / `Unsub` 送出完了を待つ既定タイムアウト。
const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_millis(300);

/// 既定の OSC 受信ホスト（ループバック限定）。
pub const DEFAULT_OSC_HOST: &str = "127.0.0.1";

/// 既定の VRChat OSC 受信ポート。
pub const DEFAULT_OSC_RECV_PORT: u16 = 9001;

/// OSC 受信設定。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OscConfig {
    /// バインド対象ホスト（`127.0.0.1` / `localhost` / `::1` のみ許可）。
    pub host: String,
    /// UDP 受信ポート番号（`1..=65535`、既定 `9001`）。
    pub recv_port: u16,
}

impl Default for OscConfig {
    fn default() -> Self {
        Self {
            host: DEFAULT_OSC_HOST.to_string(),
            recv_port: DEFAULT_OSC_RECV_PORT,
        }
    }
}

/// VRChat `/usercamera/Pose` から抽出された 6DoF 座標・姿勢。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Pose {
    /// ワールド X 座標 [m]。
    pub x: f32,
    /// ワールド Y 座標 [m]。
    pub y: f32,
    /// ワールド Z 座標 [m]。
    pub z: f32,
    /// X 軸回転角 [deg]。
    pub rx: f32,
    /// Y 軸回転角 [deg]。
    pub ry: f32,
    /// Z 軸回転角 [deg]。
    pub rz: f32,
}

/// 単調非減少ミリ秒タイムスタンプ付きの受信ポーズパケット。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OscPosePacket {
    /// 受信した座標・姿勢。
    pub pose: Pose,
    /// 単調非減少の受信 Unix 時刻 [ms]（NTP 微小逆行時の全履歴消去を防止）。
    pub received_at_ms: i64,
}

/// OSC 受信リレーの動作ロール。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OscRelayRole {
    /// 受信停止中。
    #[default]
    Stopped,
    /// ポートを排他保持し他ピアへ中継する親受信ロール。
    Leader,
    /// 親ピアからループバック中継を受ける子受信ロール。
    Follower,
    /// 外部の非対応アプリケーションがポートを占有中。
    Conflict,
}

/// OSC リレーで発生し得る型付きエラー（文言部分一致に依存しない判定を提供）。
#[derive(Debug, Error)]
pub enum OscRelayError {
    /// 設定値（非ループバックホスト・ポート 0 等）が不正。
    #[error("{0}")]
    InvalidConfig(String),
    /// 外部の非対応アプリケーションが指定ポートを占有中。
    #[error("{0}")]
    PortConflict(String),
    /// ソケット確保や符号化等の I/O エラー。
    #[error("{0}")]
    Io(String),
}

impl OscRelayError {
    /// 外部アプリケーションとのポート競合エラーかどうかを返す。
    pub const fn is_port_conflict(&self) -> bool {
        matches!(self, Self::PortConflict(_))
    }
}

/// 稼働中の OSC 受信タスクハンドル。
pub struct OscRelayHandle {
    stop_tx: oneshot::Sender<()>,
    join_handle: JoinHandle<()>,
}

impl OscRelayHandle {
    /// タスクが終了済みかどうかを返す。
    pub fn is_finished(&self) -> bool {
        self.join_handle.is_finished()
    }

    /// 停止信号を送り、`Yield` / `Unsub` 送出完了をタイムアウト付きで待機する。
    pub async fn stop(self) {
        let _ = self.stop_tx.send(());
        let _ = tokio::time::timeout(DEFAULT_STOP_TIMEOUT, self.join_handle).await;
    }

    /// 同期コンテキストから停止信号のみを送る（`abort()` せずタスク自身に `Yield`/`Unsub` を送出させて終了させる）。
    pub fn signal_stop(self) {
        let _ = self.stop_tx.send(());
    }
}

/// 起動直後の受信タスクハンドルと初期ロール。
pub struct SpawnedOscRelay {
    /// 実行中タスクハンドル。
    pub handle: OscRelayHandle,
    /// 起動直後のリレーロール（`Leader` / `Follower`）。
    pub initial_role: OscRelayRole,
}

/// 共有受信状態（最新ポーズ・最終受信時刻）。
#[derive(Debug, Clone, Default)]
pub struct SharedPoseState {
    /// 最新受信ポーズ。
    pub latest_pose: Arc<Mutex<Option<Pose>>>,
    /// 単調非減少の最終受信 Unix 時刻 [ms]。
    pub last_received_at_ms: Arc<Mutex<Option<i64>>>,
}

/// Leader / Follower 共存リレー付き OSC 受信タスクを起動する。
pub async fn spawn_osc_listener<F, R>(
    config: &OscConfig,
    app_id: &str,
    shared: SharedPoseState,
    on_pose: F,
    on_role: R,
) -> Result<SpawnedOscRelay, OscRelayError>
where
    F: Fn(OscPosePacket) + Send + 'static,
    R: Fn(OscRelayRole) + Send + 'static,
{
    spawn_osc_listener_with_interval(
        config,
        app_id,
        shared,
        DEFAULT_UI_EMIT_INTERVAL,
        on_pose,
        on_role,
    )
    .await
}

/// 通知最小間隔を明示指定して Leader / Follower 共存リレーを起動する。
pub async fn spawn_osc_listener_with_interval<F, R>(
    config: &OscConfig,
    app_id: &str,
    shared: SharedPoseState,
    emit_interval: Duration,
    on_pose: F,
    on_role: R,
) -> Result<SpawnedOscRelay, OscRelayError>
where
    F: Fn(OscPosePacket) + Send + 'static,
    R: Fn(OscRelayRole) + Send + 'static,
{
    let validated = validate_osc_config(config.clone())?;
    let bind_str = format_socket_addr(&validated.host, validated.recv_port);
    let bind_addr: SocketAddr = bind_str.parse().map_err(|_| {
        OscRelayError::InvalidConfig(format!("無効な OSC アドレスです: {bind_str}"))
    })?;

    let (active, initial_role) = match UdpSocket::bind(bind_addr).await {
        Ok(socket) => {
            disable_udp_connreset(&socket);
            (
                ActiveRelay::Leader {
                    socket,
                    subscribers: HashMap::new(),
                },
                OscRelayRole::Leader,
            )
        }
        Err(err) if err.kind() == ErrorKind::AddrInUse => {
            let (_dummy_stop_tx, mut dummy_stop_rx) = oneshot::channel::<()>();
            let (socket, session_nonce) =
                try_subscribe_follower(bind_addr.ip(), bind_addr, app_id, &mut dummy_stop_rx)
                    .await?;
            (
                ActiveRelay::Follower {
                    socket,
                    leader_addr: bind_addr,
                    session_nonce,
                    last_leader_seen: Instant::now(),
                },
                OscRelayRole::Follower,
            )
        }
        Err(err) => {
            return Err(OscRelayError::Io(format!(
                "UDP ポート {bind_addr} のバインドに失敗しました: {err}"
            )));
        }
    };

    let (stop_tx, stop_rx) = oneshot::channel();
    let app_id_owned = app_id.to_string();
    let join_handle = tokio::spawn(run_relay_loop(
        active,
        bind_addr,
        app_id_owned,
        stop_rx,
        shared,
        emit_interval,
        on_pose,
        on_role,
    ));

    Ok(SpawnedOscRelay {
        handle: OscRelayHandle {
            stop_tx,
            join_handle,
        },
        initial_role,
    })
}
