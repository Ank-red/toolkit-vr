//! ループバック OSC Leader/Follower 実行ループおよび競合時バックオフ昇格制御。

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::oneshot;

use super::protocol::{
    DecodedOscDatagram, MonotonicWallClock, RelayControl, decode_incoming_datagram,
    disable_udp_connreset, encode_ack, encode_sub, encode_unsub, encode_yield,
    ephemeral_loopback_addr, generate_session_nonce,
};
use super::{OscPosePacket, OscRelayError, OscRelayRole, Pose, SharedPoseState};

const MAX_SUBSCRIBERS: usize = 16;
const SUBSCRIBER_TTL: Duration = Duration::from_secs(6);
const SUBSCRIBER_SWEEP_INTERVAL: Duration = Duration::from_secs(2);
const SUB_RETRY_DELAY: Duration = Duration::from_millis(100);
const SUB_TOTAL_TIMEOUT: Duration = Duration::from_millis(250);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
const LEADER_TIMEOUT: Duration = Duration::from_secs(5);
const RECV_BUFFER_SIZE: usize = 65_536;
const MAX_PROMOTE_RETRIES: u32 = 6;
const INITIAL_PROMOTE_BACKOFF: Duration = Duration::from_millis(100);
const MAX_PROMOTE_BACKOFF: Duration = Duration::from_millis(1_000);
const MAX_CONSECUTIVE_RECV_ERRORS: u32 = 32;

#[derive(Debug, Clone)]
pub(crate) struct SubscriberEntry {
    app_id: String,
    nonce: i32,
    last_seen: Instant,
}

pub(crate) enum ActiveRelay {
    Leader {
        socket: UdpSocket,
        subscribers: HashMap<SocketAddr, SubscriberEntry>,
    },
    Follower {
        socket: UdpSocket,
        leader_addr: SocketAddr,
        session_nonce: i32,
        last_leader_seen: Instant,
    },
}

/// 既存 Leader へ購読要求を送り、`Ack`（`src == leader_addr` かつ `nonce`・ポート一致）を待機する。
pub(crate) async fn try_subscribe_follower(
    ip: IpAddr,
    leader_addr: SocketAddr,
    app_id: &str,
    stop_rx: &mut oneshot::Receiver<()>,
) -> Result<(UdpSocket, i32), OscRelayError> {
    if !leader_addr.ip().is_loopback() {
        return Err(OscRelayError::InvalidConfig(format!(
            "非ループバックアドレス {leader_addr} への購読は禁止されています"
        )));
    }
    let socket = UdpSocket::bind(ephemeral_loopback_addr(ip))
        .await
        .map_err(|err| OscRelayError::Io(format!("共有受信用ソケット確保失敗: {err}")))?;
    disable_udp_connreset(&socket);

    let session_nonce = generate_session_nonce()?;
    let sub_bytes = encode_sub(session_nonce, app_id)
        .map_err(|err| OscRelayError::Io(format!("購読要求の符号化に失敗しました: {err}")))?;
    let _ = socket.send_to(&sub_bytes, leader_addr).await;

    let started = Instant::now();
    let mut resent = false;
    let mut buf = [0u8; 2048];
    let expected_port = leader_addr.port();

    loop {
        let elapsed = started.elapsed();
        if elapsed >= SUB_TOTAL_TIMEOUT {
            return Err(OscRelayError::PortConflict(format!(
                "ポート {leader_addr} は他のアプリケーションに使用されています（応答なし）"
            )));
        }
        let wait = if !resent && elapsed < SUB_RETRY_DELAY {
            SUB_RETRY_DELAY.saturating_sub(elapsed)
        } else {
            SUB_TOTAL_TIMEOUT.saturating_sub(elapsed)
        };

        tokio::select! {
            _ = &mut *stop_rx => {
                return Err(OscRelayError::Io("停止要求により購読待機を中断しました".to_string()));
            }
            recv = tokio::time::timeout(wait, socket.recv_from(&mut buf)) => {
                match recv {
                    Ok(Ok((len, src))) if src == leader_addr => {
                        if let Some(DecodedOscDatagram::Control(RelayControl::Ack {
                            nonce,
                            leader_port,
                        })) = decode_incoming_datagram(&buf[..len])
                            && nonce == session_nonce
                            && leader_port == expected_port
                        {
                            return Ok((socket, session_nonce));
                        }
                    }
                    Ok(Ok(_) | Err(_)) => {}
                    Err(_) => {
                        if !resent {
                            resent = true;
                            let _ = socket.send_to(&sub_bytes, leader_addr).await;
                        }
                    }
                }
            }
        }
    }
}

enum RecvCheck {
    Packet(usize, SocketAddr),
    Ignore,
    FatalStop,
}

fn classify_recv_outcome(
    recv: std::io::Result<(usize, SocketAddr)>,
    consecutive_recv_errors: &mut u32,
) -> RecvCheck {
    match recv {
        Ok((len, src)) => {
            *consecutive_recv_errors = 0;
            RecvCheck::Packet(len, src)
        }
        Err(err) if err.kind() == ErrorKind::ConnectionReset => RecvCheck::Ignore,
        Err(_) => {
            *consecutive_recv_errors += 1;
            if *consecutive_recv_errors >= MAX_CONSECUTIVE_RECV_ERRORS {
                RecvCheck::FatalStop
            } else {
                RecvCheck::Ignore
            }
        }
    }
}

async fn notify_yield_to_subscribers(
    socket: &UdpSocket,
    leader_port: u16,
    subscribers: &mut HashMap<SocketAddr, SubscriberEntry>,
) {
    let now = Instant::now();
    subscribers.retain(|_, sub| now.duration_since(sub.last_seen) <= SUBSCRIBER_TTL);
    for (&sub_addr, sub) in subscribers.iter() {
        if let Ok(bytes) = encode_yield(leader_port, sub.nonce) {
            let _ = socket.send_to(&bytes, sub_addr).await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_leader_datagram<F>(
    socket: &UdpSocket,
    leader_port: u16,
    src: SocketAddr,
    payload: &[u8],
    subscribers: &mut HashMap<SocketAddr, SubscriberEntry>,
    shared: &SharedPoseState,
    last_emitted: &mut Option<Instant>,
    pending_trailing_pose: &mut Option<Pose>,
    clock: &mut MonotonicWallClock,
    emit_interval: Duration,
    on_pose: &F,
) where
    F: Fn(OscPosePacket),
{
    let Some(decoded) = decode_incoming_datagram(payload) else {
        return;
    };
    match decoded {
        DecodedOscDatagram::Control(ctrl) => {
            if src.ip().is_loopback() {
                handle_leader_control(socket, leader_port, src, ctrl, subscribers);
            }
        }
        DecodedOscDatagram::UserCamera {
            latest_pose: pose,
            sanitized_payload,
        } => {
            if let Some(p) = pose {
                record_and_emit_pose(
                    p,
                    shared,
                    last_emitted,
                    pending_trailing_pose,
                    clock,
                    emit_interval,
                    on_pose,
                );
            }
            let forward = sanitized_payload.as_deref().unwrap_or(payload);
            for &sub_addr in subscribers.keys() {
                let _ = socket.try_send_to(forward, sub_addr);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_follower_datagram<F>(
    src: SocketAddr,
    target_leader: SocketAddr,
    current_nonce: i32,
    payload: &[u8],
    last_leader_seen: &mut Instant,
    shared: &SharedPoseState,
    last_emitted: &mut Option<Instant>,
    pending_trailing_pose: &mut Option<Pose>,
    clock: &mut MonotonicWallClock,
    emit_interval: Duration,
    on_pose: &F,
) -> bool
where
    F: Fn(OscPosePacket),
{
    if src != target_leader {
        return false;
    }
    let Some(decoded) = decode_incoming_datagram(payload) else {
        return false;
    };
    let expected_port = target_leader.port();
    match decoded {
        DecodedOscDatagram::Control(RelayControl::Ack {
            nonce,
            leader_port: ack_port,
        }) if nonce == current_nonce && ack_port == expected_port => {
            *last_leader_seen = Instant::now();
            false
        }
        DecodedOscDatagram::Control(RelayControl::Yield {
            leader_port: yield_port,
            nonce,
        }) if yield_port == expected_port && nonce == current_nonce => true,
        DecodedOscDatagram::Control(_) => false,
        DecodedOscDatagram::UserCamera {
            latest_pose: pose, ..
        } => {
            *last_leader_seen = Instant::now();
            if let Some(p) = pose {
                record_and_emit_pose(
                    p,
                    shared,
                    last_emitted,
                    pending_trailing_pose,
                    clock,
                    emit_interval,
                    on_pose,
                );
            }
            false
        }
    }
}

struct RelayLoopCtx<F> {
    buf: Vec<u8>,
    last_emitted: Option<Instant>,
    pending_trailing_pose: Option<Pose>,
    clock: MonotonicWallClock,
    consecutive_recv_errors: u32,
    shared: SharedPoseState,
    emit_interval: Duration,
    on_pose: F,
}

enum LeaderTick {
    Continue,
    StopGraceful,
    StopFatal,
}

enum FollowerTick {
    Continue,
    Promote,
    StopGraceful,
    StopFatal,
}

async fn step_leader_select<F>(
    socket: &UdpSocket,
    leader_port: u16,
    subscribers: &mut HashMap<SocketAddr, SubscriberEntry>,
    stop_rx: &mut oneshot::Receiver<()>,
    sweep: &mut tokio::time::Interval,
    flush_timer: &mut tokio::time::Interval,
    ctx: &mut RelayLoopCtx<F>,
) -> LeaderTick
where
    F: Fn(OscPosePacket),
{
    tokio::select! {
        _ = stop_rx => {
            notify_yield_to_subscribers(socket, leader_port, subscribers).await;
            LeaderTick::StopGraceful
        }
        _ = sweep.tick() => {
            let now = Instant::now();
            subscribers.retain(|_, sub| now.duration_since(sub.last_seen) <= SUBSCRIBER_TTL);
            LeaderTick::Continue
        }
        _ = flush_timer.tick() => {
            flush_pending_pose(
                &mut ctx.pending_trailing_pose,
                &mut ctx.last_emitted,
                &mut ctx.clock,
                ctx.emit_interval,
                &ctx.on_pose,
            );
            LeaderTick::Continue
        }
        recv = socket.recv_from(&mut ctx.buf) => {
            match classify_recv_outcome(recv, &mut ctx.consecutive_recv_errors) {
                RecvCheck::Packet(len, src) => {
                    dispatch_leader_datagram(
                        socket,
                        leader_port,
                        src,
                        &ctx.buf[..len],
                        subscribers,
                        &ctx.shared,
                        &mut ctx.last_emitted,
                        &mut ctx.pending_trailing_pose,
                        &mut ctx.clock,
                        ctx.emit_interval,
                        &ctx.on_pose,
                    );
                    LeaderTick::Continue
                }
                RecvCheck::Ignore => LeaderTick::Continue,
                RecvCheck::FatalStop => LeaderTick::StopFatal,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn step_follower_select<F>(
    socket: &UdpSocket,
    target_leader: SocketAddr,
    current_nonce: i32,
    app_id: &str,
    last_leader_seen: &mut Instant,
    stop_rx: &mut oneshot::Receiver<()>,
    heartbeat: &mut tokio::time::Interval,
    flush_timer: &mut tokio::time::Interval,
    watchdog: &mut tokio::time::Interval,
    ctx: &mut RelayLoopCtx<F>,
) -> FollowerTick
where
    F: Fn(OscPosePacket),
{
    tokio::select! {
        _ = stop_rx => {
            if let Ok(unsub) = encode_unsub(current_nonce, app_id) {
                let _ = socket.send_to(&unsub, target_leader).await;
            }
            FollowerTick::StopGraceful
        }
        _ = heartbeat.tick() => {
            if let Ok(sub) = encode_sub(current_nonce, app_id) {
                let _ = socket.send_to(&sub, target_leader).await;
            }
            FollowerTick::Continue
        }
        _ = flush_timer.tick() => {
            flush_pending_pose(
                &mut ctx.pending_trailing_pose,
                &mut ctx.last_emitted,
                &mut ctx.clock,
                ctx.emit_interval,
                &ctx.on_pose,
            );
            FollowerTick::Continue
        }
        _ = watchdog.tick() => {
            if last_leader_seen.elapsed() >= LEADER_TIMEOUT {
                FollowerTick::Promote
            } else {
                FollowerTick::Continue
            }
        }
        recv = socket.recv_from(&mut ctx.buf) => {
            match classify_recv_outcome(recv, &mut ctx.consecutive_recv_errors) {
                RecvCheck::Packet(len, src) => {
                    let need_promote = dispatch_follower_datagram(
                        src,
                        target_leader,
                        current_nonce,
                        &ctx.buf[..len],
                        last_leader_seen,
                        &ctx.shared,
                        &mut ctx.last_emitted,
                        &mut ctx.pending_trailing_pose,
                        &mut ctx.clock,
                        ctx.emit_interval,
                        &ctx.on_pose,
                    );
                    if need_promote {
                        FollowerTick::Promote
                    } else {
                        FollowerTick::Continue
                    }
                }
                RecvCheck::Ignore => FollowerTick::Continue,
                RecvCheck::FatalStop => FollowerTick::StopFatal,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_relay_loop<F, R>(
    mut active: ActiveRelay,
    bind_addr: SocketAddr,
    app_id: String,
    mut stop_rx: oneshot::Receiver<()>,
    shared: SharedPoseState,
    emit_interval: Duration,
    on_pose: F,
    on_role: R,
) where
    F: Fn(OscPosePacket),
    R: Fn(OscRelayRole),
{
    let mut ctx = RelayLoopCtx {
        buf: vec![0u8; RECV_BUFFER_SIZE],
        last_emitted: None,
        pending_trailing_pose: None,
        clock: MonotonicWallClock::default(),
        consecutive_recv_errors: 0,
        shared,
        emit_interval,
        on_pose,
    };
    let mut sweep = tokio::time::interval(SUBSCRIBER_SWEEP_INTERVAL);
    sweep.tick().await;
    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat.tick().await;
    let mut watchdog = tokio::time::interval(Duration::from_millis(500));
    watchdog.tick().await;
    let mut flush_timer = tokio::time::interval(emit_interval.max(Duration::from_millis(10)));
    flush_timer.tick().await;

    let ip = bind_addr.ip();
    let leader_port = bind_addr.port();

    loop {
        match &mut active {
            ActiveRelay::Leader {
                socket,
                subscribers,
            } => {
                match step_leader_select(
                    socket,
                    leader_port,
                    subscribers,
                    &mut stop_rx,
                    &mut sweep,
                    &mut flush_timer,
                    &mut ctx,
                )
                .await
                {
                    LeaderTick::Continue => {}
                    LeaderTick::StopGraceful => break,
                    LeaderTick::StopFatal => {
                        on_role(OscRelayRole::Stopped);
                        break;
                    }
                }
            }
            ActiveRelay::Follower {
                socket,
                leader_addr,
                session_nonce,
                last_leader_seen,
            } => {
                let tick = step_follower_select(
                    socket,
                    *leader_addr,
                    *session_nonce,
                    &app_id,
                    last_leader_seen,
                    &mut stop_rx,
                    &mut heartbeat,
                    &mut flush_timer,
                    &mut watchdog,
                    &mut ctx,
                )
                .await;
                match tick {
                    FollowerTick::Continue => {}
                    FollowerTick::StopGraceful => break,
                    FollowerTick::StopFatal => {
                        on_role(OscRelayRole::Stopped);
                        break;
                    }
                    FollowerTick::Promote => {
                        match promote_or_resubscribe(ip, bind_addr, &app_id, &mut stop_rx).await {
                            PromoteOutcome::Ready(new_active, role) => {
                                active = new_active;
                                ctx.consecutive_recv_errors = 0;
                                on_role(role);
                            }
                            PromoteOutcome::Conflict => {
                                on_role(OscRelayRole::Conflict);
                                break;
                            }
                            PromoteOutcome::Stopped => break,
                        }
                    }
                }
            }
        }
    }
}

enum PromoteOutcome {
    Ready(ActiveRelay, OscRelayRole),
    Conflict,
    Stopped,
}

async fn promote_or_resubscribe(
    ip: IpAddr,
    bind_addr: SocketAddr,
    app_id: &str,
    stop_rx: &mut oneshot::Receiver<()>,
) -> PromoteOutcome {
    let mut backoff = INITIAL_PROMOTE_BACKOFF;
    for attempt in 0..MAX_PROMOTE_RETRIES {
        if stop_rx.try_recv().is_ok() {
            return PromoteOutcome::Stopped;
        }
        match UdpSocket::bind(bind_addr).await {
            Ok(sock) => {
                disable_udp_connreset(&sock);
                return PromoteOutcome::Ready(
                    ActiveRelay::Leader {
                        socket: sock,
                        subscribers: HashMap::new(),
                    },
                    OscRelayRole::Leader,
                );
            }
            Err(err) if err.kind() == ErrorKind::AddrInUse => {
                match try_subscribe_follower(ip, bind_addr, app_id, stop_rx).await {
                    Ok((sub_sock, session_nonce)) => {
                        return PromoteOutcome::Ready(
                            ActiveRelay::Follower {
                                socket: sub_sock,
                                leader_addr: bind_addr,
                                session_nonce,
                                last_leader_seen: Instant::now(),
                            },
                            OscRelayRole::Follower,
                        );
                    }
                    Err(OscRelayError::Io(_)) if stop_rx.try_recv().is_ok() => {
                        return PromoteOutcome::Stopped;
                    }
                    Err(_) => {}
                }
            }
            Err(_) => {}
        }
        if attempt + 1 >= MAX_PROMOTE_RETRIES {
            return PromoteOutcome::Conflict;
        }
        tokio::select! {
            _ = &mut *stop_rx => return PromoteOutcome::Stopped,
            () = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(MAX_PROMOTE_BACKOFF);
    }
    PromoteOutcome::Conflict
}

pub(crate) fn handle_leader_control(
    leader_sock: &UdpSocket,
    leader_port: u16,
    src: SocketAddr,
    ctrl: RelayControl,
    subscribers: &mut HashMap<SocketAddr, SubscriberEntry>,
) {
    let now = Instant::now();
    subscribers.retain(|_, sub| now.duration_since(sub.last_seen) <= SUBSCRIBER_TTL);

    match ctrl {
        RelayControl::Sub { nonce, app_id } => {
            let can_update = subscribers
                .get(&src)
                .is_some_and(|existing| existing.nonce == nonce);
            if can_update
                || (subscribers.len() < MAX_SUBSCRIBERS && !subscribers.contains_key(&src))
            {
                subscribers.insert(
                    src,
                    SubscriberEntry {
                        app_id,
                        nonce,
                        last_seen: now,
                    },
                );
                if let Ok(ack) = encode_ack(nonce, leader_port) {
                    let _ = leader_sock.try_send_to(&ack, src);
                }
            }
        }
        RelayControl::Unsub { nonce, app_id } => {
            subscribers
                .retain(|addr, sub| !(*addr == src && sub.nonce == nonce && sub.app_id == app_id));
        }
        RelayControl::Ack { .. } | RelayControl::Yield { .. } | RelayControl::Other => {}
    }
}

fn record_and_emit_pose<F>(
    pose: Pose,
    shared: &SharedPoseState,
    last_emitted: &mut Option<Instant>,
    pending_trailing_pose: &mut Option<Pose>,
    clock: &mut MonotonicWallClock,
    emit_interval: Duration,
    on_pose: &F,
) where
    F: Fn(OscPosePacket),
{
    let received_at_ms = clock.now_ms();
    if let Ok(mut guard) = shared.latest_pose.lock() {
        *guard = Some(pose);
    }
    if let Ok(mut guard) = shared.last_received_at_ms.lock() {
        *guard = Some(received_at_ms);
    }
    if last_emitted.is_none_or(|prev| prev.elapsed() >= emit_interval) {
        *last_emitted = Some(Instant::now());
        *pending_trailing_pose = None;
        on_pose(OscPosePacket {
            pose,
            received_at_ms,
        });
    } else {
        *pending_trailing_pose = Some(pose);
    }
}

fn flush_pending_pose<F>(
    pending_trailing_pose: &mut Option<Pose>,
    last_emitted: &mut Option<Instant>,
    clock: &mut MonotonicWallClock,
    emit_interval: Duration,
    on_pose: &F,
) where
    F: Fn(OscPosePacket),
{
    if let Some(pose) = pending_trailing_pose.take()
        && last_emitted.is_none_or(|prev| prev.elapsed() >= emit_interval)
    {
        *last_emitted = Some(Instant::now());
        let received_at_ms = clock.now_ms();
        on_pose(OscPosePacket {
            pose,
            received_at_ms,
        });
    }
}
