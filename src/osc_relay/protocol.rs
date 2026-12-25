//! ループバック限定 OSC 検証・デコード・制御メッセージ符号化・単調時計・Windows UDP 保護。

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rosc::{OscMessage, OscPacket, OscType};
use tokio::net::UdpSocket;

use super::{OscConfig, OscRelayError, Pose};

/// VRChat ユーザーカメラの座標・姿勢エンドポイント。
pub const OSC_ADDR_CAMERA_POSE: &str = "/usercamera/Pose";

/// VRChat ユーザーカメラの共通プレフィックス（中継対象ホワイトリスト）。
pub const OSC_ADDR_USERCAMERA_PREFIX: &str = "/usercamera/";

/// リレー制御メッセージの共通プレフィックス。
pub const RELAY_ADDR_PREFIX: &str = "/machirun/osc/";
/// 購読要求制御アドレス。
pub const RELAY_ADDR_SUB: &str = "/machirun/osc/sub";
/// 購読応答制御アドレス。
pub const RELAY_ADDR_ACK: &str = "/machirun/osc/ack";
/// 購読解除制御アドレス。
pub const RELAY_ADDR_UNSUB: &str = "/machirun/osc/unsub";
/// 親ロール移譲制御アドレス。
pub const RELAY_ADDR_YIELD: &str = "/machirun/osc/yield";

/// 受信座標を上位層へ通知する既定最小間隔（25ms — 30Hz 入力の揺らぎによる 15Hz ビート落ちを防止）。
pub const DEFAULT_UI_EMIT_INTERVAL: Duration = Duration::from_millis(25);

/// パース済みリレー制御メッセージ（`Unsub` / `Yield` も `nonce` 一致検証を必須化）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RelayControl {
    Sub { nonce: i32, app_id: String },
    Ack { nonce: i32, leader_port: u16 },
    Unsub { nonce: i32, app_id: String },
    Yield { leader_port: u16, nonce: i32 },
    Other,
}

/// 単一 `decode_udp` 後の分類結果（`/avatar/parameters/*` 等は即破棄）。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DecodedOscDatagram {
    Control(RelayControl),
    UserCamera {
        latest_pose: Option<Pose>,
        /// 混在 `#bundle` から `/usercamera/*` 要素のみ抽出した再符号化バイト列（純粋時は `None` でゼロコピー中継）。
        sanitized_payload: Option<Vec<u8>>,
    },
}

/// NTP 補正等でシステム時計が逆行しても単調非減少な Unix ミリ秒を返す時計。
#[derive(Debug, Default)]
pub(crate) struct MonotonicWallClock {
    last_ms: i64,
}

impl MonotonicWallClock {
    pub(crate) fn now_ms(&mut self) -> i64 {
        let raw = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .unwrap_or(self.last_ms);
        self.observe_ms(raw)
    }

    pub(crate) fn observe_ms(&mut self, raw_ms: i64) -> i64 {
        if raw_ms >= self.last_ms {
            self.last_ms = raw_ms;
        }
        self.last_ms
    }
}

/// OSC 受信設定を検証・正規化する（ループバック限定・非ループバック／ポート 0 拒否）。
#[allow(clippy::needless_pass_by_value)]
pub fn validate_osc_config(config: OscConfig) -> Result<OscConfig, OscRelayError> {
    let raw = config
        .host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if raw.is_empty() {
        return Err(OscRelayError::InvalidConfig(
            "OSC ホストが空です".to_string(),
        ));
    }
    let normalized = if raw.eq_ignore_ascii_case("localhost") {
        "127.0.0.1".to_string()
    } else {
        let ip = raw.parse::<IpAddr>().map_err(|_| {
            OscRelayError::InvalidConfig(format!(
                "OSC ホストにはループバックアドレス (127.0.0.1 / ::1 / localhost) のみ指定できます: {raw}"
            ))
        })?;
        if !ip.is_loopback() {
            return Err(OscRelayError::InvalidConfig(format!(
                "OSC ホストにはループバックアドレス (127.0.0.1 / ::1) のみ許可されます: {raw}"
            )));
        }
        ip.to_string()
    };
    if config.recv_port == 0 {
        return Err(OscRelayError::InvalidConfig(
            "OSC ポート番号には 1〜65535 を指定してください".to_string(),
        ));
    }
    Ok(OscConfig {
        host: normalized,
        recv_port: config.recv_port,
    })
}

/// ホスト名とポートをソケットアドレス文字列へ整形する（IPv6 角括弧対応）。
pub(crate) fn format_socket_addr(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// OS CSPRNG (`getrandom`) から非予測の正の 31-bit セッション `nonce` を生成する。
pub(crate) fn generate_session_nonce() -> Result<i32, OscRelayError> {
    let mut buf = [0u8; 4];
    getrandom::getrandom(&mut buf)
        .map_err(|e| OscRelayError::Io(format!("セッション識別子の生成に失敗しました: {e}")))?;
    let masked = u32::from_le_bytes(buf) & 0x7FFF_FFFF;
    Ok(if masked == 0 { 1 } else { masked as i32 })
}

/// 同一アドレス族のエフェメラルループバックアドレスを返す。
pub(crate) fn ephemeral_loopback_addr(ip: IpAddr) -> SocketAddr {
    match ip {
        IpAddr::V4(_) => SocketAddr::from(([127, 0, 0, 1], 0)),
        IpAddr::V6(_) => SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], 0)),
    }
}

/// Windows で UDP 送信先停止による ICMP Port Unreachable (`WSAECONNRESET`) で受信ループが阻害されないよう無効化する。
#[cfg(windows)]
// Winsock `WSAIoctl` (`SIO_UDP_CONNRESET`) 呼び出しのみに限定して unsafe を許可する。
#[allow(unsafe_code)]
pub(crate) fn disable_udp_connreset(socket: &UdpSocket) {
    use std::os::windows::io::AsRawSocket;

    const SIO_UDP_CONNRESET: u32 = 0x9800_000C;

    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSAIoctl(
            s: usize,
            dw_io_control_code: u32,
            lpv_in_buffer: *const u32,
            cb_in_buffer: u32,
            lpv_out_buffer: *mut std::ffi::c_void,
            cb_out_buffer: u32,
            lpcb_bytes_returned: *mut u32,
            lp_overlapped: *mut std::ffi::c_void,
            lp_completion_routine: *mut std::ffi::c_void,
        ) -> i32;
    }

    let raw = socket.as_raw_socket() as usize;
    let flag: u32 = 0;
    let mut returned: u32 = 0;
    // SAFETY: 作成したばかりの有効な UDP ソケットハンドルへ `SIO_UDP_CONNRESET = 0` を設定する。
    unsafe {
        let _ = WSAIoctl(
            raw,
            SIO_UDP_CONNRESET,
            &raw const flag,
            std::mem::size_of::<u32>() as u32,
            std::ptr::null_mut(),
            0,
            &raw mut returned,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
    }
}

#[cfg(not(windows))]
pub(crate) fn disable_udp_connreset(_socket: &UdpSocket) {}

/// 受信 UDP データグラムを 1 回だけデコードし、制御メッセージまたは `/usercamera/*` のみに分類する。
pub(crate) fn decode_incoming_datagram(payload: &[u8]) -> Option<DecodedOscDatagram> {
    let (_, packet) = rosc::decoder::decode_udp(payload).ok()?;
    if let Some(ctrl) = parse_relay_control_packet(&packet) {
        return Some(DecodedOscDatagram::Control(ctrl));
    }
    if packet_has_relay_prefix(&packet) {
        return Some(DecodedOscDatagram::Control(RelayControl::Other));
    }
    if !packet_has_usercamera_addr(&packet) {
        return None;
    }
    let sanitized_payload = if packet_is_pure_usercamera(&packet) {
        None
    } else {
        let filtered = filter_usercamera_packet(&packet)?;
        rosc::encoder::encode(&filtered).ok()
    };
    Some(DecodedOscDatagram::UserCamera {
        latest_pose: extract_pose_from_packet(&packet),
        sanitized_payload,
    })
}

fn packet_is_pure_usercamera(packet: &OscPacket) -> bool {
    match packet {
        OscPacket::Message(msg) => msg.addr.starts_with(OSC_ADDR_USERCAMERA_PREFIX),
        OscPacket::Bundle(bundle) => {
            !bundle.content.is_empty() && bundle.content.iter().all(packet_is_pure_usercamera)
        }
    }
}

fn filter_usercamera_packet(packet: &OscPacket) -> Option<OscPacket> {
    match packet {
        OscPacket::Message(msg) if msg.addr.starts_with(OSC_ADDR_USERCAMERA_PREFIX) => {
            Some(OscPacket::Message(msg.clone()))
        }
        OscPacket::Message(_) => None,
        OscPacket::Bundle(bundle) => {
            let content: Vec<OscPacket> = bundle
                .content
                .iter()
                .filter_map(filter_usercamera_packet)
                .collect();
            if content.is_empty() {
                None
            } else {
                Some(OscPacket::Bundle(rosc::OscBundle {
                    timetag: bundle.timetag,
                    content,
                }))
            }
        }
    }
}

fn packet_has_relay_prefix(packet: &OscPacket) -> bool {
    match packet {
        OscPacket::Message(msg) => msg.addr.starts_with(RELAY_ADDR_PREFIX),
        OscPacket::Bundle(bundle) => bundle.content.iter().any(packet_has_relay_prefix),
    }
}

fn packet_has_usercamera_addr(packet: &OscPacket) -> bool {
    match packet {
        OscPacket::Message(msg) => msg.addr.starts_with(OSC_ADDR_USERCAMERA_PREFIX),
        OscPacket::Bundle(bundle) => bundle.content.iter().any(packet_has_usercamera_addr),
    }
}

fn parse_relay_control_packet(packet: &OscPacket) -> Option<RelayControl> {
    let OscPacket::Message(msg) = packet else {
        return None;
    };
    if !msg.addr.starts_with(RELAY_ADDR_PREFIX) {
        return None;
    }
    let parsed = match msg.addr.as_str() {
        RELAY_ADDR_SUB => match msg.args.as_slice() {
            [OscType::Int(nonce), OscType::String(app_id)] => RelayControl::Sub {
                nonce: *nonce,
                app_id: app_id.clone(),
            },
            _ => RelayControl::Other,
        },
        RELAY_ADDR_ACK => match msg.args.as_slice() {
            [OscType::Int(nonce), OscType::Int(port)] => match u16::try_from(*port) {
                Ok(leader_port) => RelayControl::Ack {
                    nonce: *nonce,
                    leader_port,
                },
                Err(_) => RelayControl::Other,
            },
            _ => RelayControl::Other,
        },
        RELAY_ADDR_UNSUB => match msg.args.as_slice() {
            [OscType::Int(nonce), OscType::String(app_id)] => RelayControl::Unsub {
                nonce: *nonce,
                app_id: app_id.clone(),
            },
            _ => RelayControl::Other,
        },
        RELAY_ADDR_YIELD => match msg.args.as_slice() {
            [OscType::Int(port), OscType::Int(nonce)] => match u16::try_from(*port) {
                Ok(leader_port) => RelayControl::Yield {
                    leader_port,
                    nonce: *nonce,
                },
                Err(_) => RelayControl::Other,
            },
            _ => RelayControl::Other,
        },
        _ => RelayControl::Other,
    };
    Some(parsed)
}

pub(crate) fn encode_osc_message(
    addr: &str,
    args: Vec<OscType>,
) -> Result<Vec<u8>, rosc::OscError> {
    rosc::encoder::encode(&OscPacket::Message(OscMessage {
        addr: addr.to_string(),
        args,
    }))
}

pub(crate) fn encode_sub(nonce: i32, app_id: &str) -> Result<Vec<u8>, rosc::OscError> {
    encode_osc_message(
        RELAY_ADDR_SUB,
        vec![OscType::Int(nonce), OscType::String(app_id.to_string())],
    )
}

pub(crate) fn encode_ack(nonce: i32, leader_port: u16) -> Result<Vec<u8>, rosc::OscError> {
    encode_osc_message(
        RELAY_ADDR_ACK,
        vec![OscType::Int(nonce), OscType::Int(i32::from(leader_port))],
    )
}

pub(crate) fn encode_unsub(nonce: i32, app_id: &str) -> Result<Vec<u8>, rosc::OscError> {
    encode_osc_message(
        RELAY_ADDR_UNSUB,
        vec![OscType::Int(nonce), OscType::String(app_id.to_string())],
    )
}

pub(crate) fn encode_yield(leader_port: u16, nonce: i32) -> Result<Vec<u8>, rosc::OscError> {
    encode_osc_message(
        RELAY_ADDR_YIELD,
        vec![OscType::Int(i32::from(leader_port)), OscType::Int(nonce)],
    )
}

/// OSC パケット（単一メッセージまたはバンドル）から `/usercamera/Pose` を抽出する。
pub(crate) fn extract_pose_from_packet(packet: &OscPacket) -> Option<Pose> {
    match packet {
        OscPacket::Message(msg) if msg.addr == OSC_ADDR_CAMERA_POSE => parse_pose_args(&msg.args),
        OscPacket::Message(_) => None,
        OscPacket::Bundle(bundle) => bundle
            .content
            .iter()
            .rev()
            .find_map(extract_pose_from_packet),
    }
}

fn parse_pose_args(args: &[OscType]) -> Option<Pose> {
    if args.len() < 3 {
        return None;
    }
    let x = osc_arg_as_f32(&args[0])?;
    let y = osc_arg_as_f32(&args[1])?;
    let z = osc_arg_as_f32(&args[2])?;
    let rx = args.get(3).and_then(osc_arg_as_f32).unwrap_or(0.0);
    let ry = args.get(4).and_then(osc_arg_as_f32).unwrap_or(0.0);
    let rz = args.get(5).and_then(osc_arg_as_f32).unwrap_or(0.0);

    if ![x, y, z, rx, ry, rz].into_iter().all(f32::is_finite) {
        return None;
    }
    Some(Pose {
        x,
        y,
        z,
        rx,
        ry,
        rz,
    })
}

fn osc_arg_as_f32(arg: &OscType) -> Option<f32> {
    match arg {
        OscType::Float(v) => Some(*v),
        OscType::Double(v) => Some(*v as f32),
        _ => None,
    }
}
