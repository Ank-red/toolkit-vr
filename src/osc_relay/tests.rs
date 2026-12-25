//! `osc_relay`（検証・CSPRNG nonce・厳格購読制御・実 UDP リレー・競合遷移）の単体テスト。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rosc::{OscBundle, OscMessage, OscPacket, OscTime, OscType};
use tokio::net::UdpSocket;

use super::protocol::{
    MonotonicWallClock, RelayControl, decode_incoming_datagram, encode_osc_message,
    generate_session_nonce,
};
use super::runner::{handle_leader_control, try_subscribe_follower};
use super::{
    OSC_ADDR_CAMERA_POSE, OscConfig, OscRelayRole, SharedPoseState, spawn_osc_listener,
    validate_osc_config,
};

#[test]
fn validate_osc_config_enforces_loopback_and_nonzero_port() {
    let ok = validate_osc_config(OscConfig {
        host: "localhost".to_string(),
        recv_port: 9001,
    })
    .expect("localhost must normalize");
    assert_eq!(ok.host, "127.0.0.1");

    assert!(
        validate_osc_config(OscConfig {
            host: "0.0.0.0".to_string(),
            recv_port: 9001,
        })
        .is_err()
    );
    assert!(
        validate_osc_config(OscConfig {
            host: "127.0.0.1".to_string(),
            recv_port: 0,
        })
        .is_err()
    );
}

#[test]
fn csprng_nonce_is_positive_and_monotonic_clock_clamps_rollback() {
    let n1 = generate_session_nonce().expect("nonce 1");
    let n2 = generate_session_nonce().expect("nonce 2");
    assert!(n1 > 0);
    assert!(n2 > 0);
    assert_ne!(n1, n2);

    let mut clock = MonotonicWallClock::default();
    assert_eq!(clock.observe_ms(1_000), 1_000);
    assert_eq!(clock.observe_ms(950), 1_000);
    assert_eq!(clock.observe_ms(1_020), 1_020);
}

#[test]
fn decode_filters_avatar_parameters_and_sanitizes_mixed_bundles() {
    let avatar_bytes =
        encode_osc_message("/avatar/parameters/VelocityX", vec![OscType::Float(1.0)])
            .expect("encode avatar");
    assert!(decode_incoming_datagram(&avatar_bytes).is_none());

    let mixed = OscPacket::Bundle(OscBundle {
        timetag: OscTime {
            seconds: 0,
            fractional: 1,
        },
        content: vec![
            OscPacket::Message(OscMessage {
                addr: "/avatar/parameters/Secret".to_string(),
                args: vec![OscType::Int(42)],
            }),
            OscPacket::Message(OscMessage {
                addr: OSC_ADDR_CAMERA_POSE.to_string(),
                args: vec![
                    OscType::Float(1.0),
                    OscType::Float(2.0),
                    OscType::Float(3.0),
                ],
            }),
        ],
    });
    let encoded = rosc::encoder::encode(&mixed).expect("encode bundle");
    let decoded = decode_incoming_datagram(&encoded).expect("decode mixed");
    match decoded {
        super::protocol::DecodedOscDatagram::UserCamera {
            latest_pose,
            sanitized_payload,
        } => {
            let p = latest_pose.expect("pose extracted");
            assert_eq!((p.x, p.y, p.z), (1.0, 2.0, 3.0));
            let clean = sanitized_payload.expect("sanitized payload present");
            let (_, pkt) = rosc::decoder::decode_udp(&clean).expect("decode clean");
            if let OscPacket::Bundle(b) = pkt {
                assert_eq!(b.content.len(), 1);
            } else {
                panic!("expected bundle");
            }
        }
        super::protocol::DecodedOscDatagram::Control(_) => panic!("expected UserCamera"),
    }
}

#[tokio::test]
async fn leader_rejects_nonce_mismatch_overwrite_and_unsub() {
    let sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
    let port = sock.local_addr().expect("addr").port();
    let src: SocketAddr = "127.0.0.1:45000".parse().expect("src");
    let mut subs = HashMap::new();

    handle_leader_control(
        &sock,
        port,
        src,
        RelayControl::Sub {
            nonce: 111,
            app_id: "machirun-navigator".to_string(),
        },
        &mut subs,
    );
    assert_eq!(subs.len(), 1);

    // 同一 app_id でも別 nonce による上書き・解除は拒否する
    handle_leader_control(
        &sock,
        port,
        src,
        RelayControl::Sub {
            nonce: 999,
            app_id: "machirun-navigator".to_string(),
        },
        &mut subs,
    );
    handle_leader_control(
        &sock,
        port,
        src,
        RelayControl::Unsub {
            nonce: 999,
            app_id: "machirun-navigator".to_string(),
        },
        &mut subs,
    );
    assert_eq!(subs.len(), 1);

    // 正しい nonce の Unsub では確実に削除する
    handle_leader_control(
        &sock,
        port,
        src,
        RelayControl::Unsub {
            nonce: 111,
            app_id: "machirun-navigator".to_string(),
        },
        &mut subs,
    );
    assert!(subs.is_empty());
}

#[tokio::test]
async fn leader_follower_relays_pose_and_reports_conflict_when_port_hijacked() {
    // 空きポートを予約取得してすぐ解放
    let probe = UdpSocket::bind("127.0.0.1:0").await.expect("probe bind");
    let port = probe.local_addr().expect("probe addr").port();
    drop(probe);

    let cfg = OscConfig {
        host: "127.0.0.1".to_string(),
        recv_port: port,
    };

    let leader_poses = Arc::new(Mutex::new(Vec::new()));
    let lp_clone = Arc::clone(&leader_poses);
    let leader = spawn_osc_listener(
        &cfg,
        "app-leader",
        SharedPoseState::default(),
        move |pkt| {
            lp_clone.lock().expect("lock").push(pkt);
        },
        |_| {},
    )
    .await
    .expect("spawn leader");
    assert_eq!(leader.initial_role, OscRelayRole::Leader);

    let follower_poses = Arc::new(Mutex::new(Vec::new()));
    let fp_clone = Arc::clone(&follower_poses);
    let (role_tx, mut role_rx) = tokio::sync::mpsc::unbounded_channel();
    let follower = spawn_osc_listener(
        &cfg,
        "app-follower",
        SharedPoseState::default(),
        move |pkt| {
            fp_clone.lock().expect("lock").push(pkt);
        },
        move |role| {
            let _ = role_tx.send(role);
        },
    )
    .await
    .expect("spawn follower");
    assert_eq!(follower.initial_role, OscRelayRole::Follower);

    // VRChat 送信元を模擬して /usercamera/Pose を送信
    let sender = UdpSocket::bind("127.0.0.1:0").await.expect("sender");
    let pose_bytes = encode_osc_message(
        OSC_ADDR_CAMERA_POSE,
        vec![
            OscType::Float(10.0),
            OscType::Float(2.0),
            OscType::Float(-5.0),
        ],
    )
    .expect("encode pose");
    sender
        .send_to(&pose_bytes, format!("127.0.0.1:{port}"))
        .await
        .expect("send pose");

    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(leader_poses.lock().expect("lock").len(), 1);
    assert_eq!(follower_poses.lock().expect("lock").len(), 1);

    // Leader 停止直後に非対応アプリとしてポートを占有すると、Follower は Conflict へ遷移して終了する
    leader.handle.stop().await;
    let mut non_relay_holder = UdpSocket::bind(format!("127.0.0.1:{port}")).await.ok();
    if non_relay_holder.is_none() {
        // Yield 受信後の OS ソケット解放タイミングを少し待つ
        tokio::time::sleep(Duration::from_millis(50)).await;
        non_relay_holder = UdpSocket::bind(format!("127.0.0.1:{port}")).await.ok();
    }
    if non_relay_holder.is_some() {
        let mut saw_conflict = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(role)) =
                tokio::time::timeout(Duration::from_millis(200), role_rx.recv()).await
                && role == OscRelayRole::Conflict
            {
                saw_conflict = true;
                break;
            }
        }
        assert!(saw_conflict, "expected Follower to transition to Conflict");
    } else {
        follower.handle.stop().await;
    }

    // 非ループバック拒否の直接確認
    let (_stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let err = try_subscribe_follower(
        "127.0.0.1".parse().expect("ip"),
        "8.8.8.8:9001".parse().expect("addr"),
        "app",
        &mut stop_rx,
    )
    .await
    .expect_err("non-loopback must fail");
    assert!(!err.is_port_conflict());
}
