use super::{DatagramWire, RustKcpEngine, RETRY_INTERVAL};
use crate::kcp::KcpEngine;
use crate::kcp::KcpTelemetryRegistry;
use rnet_core::Transport;
use rnet_protocol::control::{Record, RecordKind};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;

const TEST_MAX_PEERS: usize = 1024;

#[tokio::test]
async fn udp_control_record_retries_as_identical_bytes() {
    let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer = receiver.local_addr().unwrap();
    let mut wire = DatagramWire::new(Transport::Udp, 1200, TEST_MAX_PEERS);
    let record = Record::new(RecordKind::ClientHello, 0, b"cookie");

    wire.send_reliable(&sender, peer, &record, 128)
        .await
        .unwrap();
    let mut first = [0; 256];
    let first_len = receiver.recv(&mut first).await.unwrap();
    tokio::time::sleep(RETRY_INTERVAL + Duration::from_millis(10)).await;
    assert!(wire.retry(&sender).await.is_empty());
    let mut second = [0; 256];
    let second_len = receiver.recv(&mut second).await.unwrap();

    assert_eq!(&first[..first_len], &second[..second_len]);
}

#[tokio::test]
async fn duplicate_control_uses_cached_ciphertext_response() {
    let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer = receiver.local_addr().unwrap();
    let mut wire = DatagramWire::new(Transport::Udp, 1200, TEST_MAX_PEERS);
    assert_eq!(wire.begin_input(peer, b"request"), (false, None));
    let response = Record::new(RecordKind::Handshake, 0, b"response");
    wire.send_response(&sender, peer, &response, 128)
        .await
        .unwrap();
    assert!(wire.pending.is_empty());
    wire.end_input(true);
    let mut bytes = [0; 256];
    let length = receiver.recv(&mut bytes).await.unwrap();

    let (duplicate, cached) = wire.begin_input(peer, b"request");
    assert!(duplicate);
    assert_eq!(cached.as_deref(), Some(&bytes[..length]));
}

#[test]
fn unauthenticated_udp_cache_is_bounded() {
    let mut wire = DatagramWire::new(Transport::Udp, 1200, TEST_MAX_PEERS);
    for port in 1..=u16::try_from(TEST_MAX_PEERS + 1).unwrap() {
        let peer = SocketAddr::from(([127, 0, 0, 1], port));
        let _ = wire.begin_input(peer, &port.to_be_bytes());
        wire.end_input(true);
    }
    assert_eq!(wire.seen.len(), TEST_MAX_PEERS);
}

#[test]
fn invalid_kcp_first_packet_does_not_reserve_an_engine() {
    let mut wire = DatagramWire::new(Transport::Kcp, 1200, TEST_MAX_PEERS);
    let peer = SocketAddr::from(([127, 0, 0, 1], 7000));

    assert!(wire.receive(peer, b"not a KCP packet").is_err());
    assert!(wire.engines.is_empty());
}

#[test]
fn valid_kcp_packet_requires_preflight_authorization() {
    let peer = SocketAddr::from(([127, 0, 0, 1], 7002));
    let conv = 0x1020_3040;
    let mut client = RustKcpEngine::new_with_mtu(conv, 1200).unwrap();
    client.send(b"complete KCP record").unwrap();
    let mut packets = Vec::new();
    client.update(0, &mut |packet| packets.push(packet.to_vec()));
    assert!(!packets.is_empty());
    let mut server = DatagramWire::new(Transport::Kcp, 1200, TEST_MAX_PEERS);

    let error = server
        .receive(peer, &packets[0])
        .expect_err("unknown KCP peers must complete preflight first");

    assert_eq!(error.code(), rnet_core::ErrorCode::AuthRejected);
    assert!(server.engines.is_empty());
}

#[test]
fn authorized_kcp_peer_uses_the_negotiated_conversation() {
    let peer = SocketAddr::from(([127, 0, 0, 1], 7004));
    let conv = 0xa1b2_c3d4;
    let mut client = RustKcpEngine::new_with_mtu(conv, 1200).unwrap();
    client.send(b"isolated conversation").unwrap();
    let mut packets = Vec::new();
    client.update(0, &mut |packet| packets.push(packet.to_vec()));
    let mut server = DatagramWire::new(Transport::Kcp, 1200, TEST_MAX_PEERS);
    server.authorize_peer(peer, conv).unwrap();

    let records = server.receive(peer, &packets[0]).unwrap();

    assert_eq!(records, vec![b"isolated conversation".to_vec()]);
}

#[test]
fn stale_kcp_conversation_cannot_enter_a_new_authorized_peer() {
    let peer = SocketAddr::from(([127, 0, 0, 1], 7005));
    let mut stale = RustKcpEngine::new_with_mtu(11, 1200).unwrap();
    stale.send(b"stale").unwrap();
    let mut packets = Vec::new();
    stale.update(0, &mut |packet| packets.push(packet.to_vec()));
    let mut server = DatagramWire::new(Transport::Kcp, 1200, TEST_MAX_PEERS);
    server.authorize_peer(peer, 12).unwrap();

    assert!(server.receive(peer, &packets[0]).is_err());
    assert!(server.engines.is_empty());
}

#[tokio::test]
async fn kcp_wire_enforces_the_runtime_unacknowledged_byte_budget() {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer = SocketAddr::from(([127, 0, 0, 1], 7003));
    let mut wire = DatagramWire::new_with_limits(Transport::Kcp, 576, TEST_MAX_PEERS, 4096, 1000);
    wire.authorize_peer(peer, 7).unwrap();
    let record = Record::new(RecordKind::Handshake, 0, &vec![3_u8; 400]);

    wire.send(&socket, peer, &record, 1024, false)
        .await
        .unwrap();
    let error = wire
        .send(&socket, peer, &record, 1024, false)
        .await
        .expect_err("runtime KCP budget must apply across queued records");

    assert_eq!(error.code(), rnet_core::ErrorCode::WouldBlock);
    assert!(wire.kcp_queued_bytes <= wire.max_runtime_queued_bytes);
}

#[tokio::test]
async fn kcp_telemetry_is_removed_with_peer_and_endpoint() {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let first = SocketAddr::from(([127, 0, 0, 1], 7010));
    let second = SocketAddr::from(([127, 0, 0, 1], 7011));
    let telemetry = Arc::new(KcpTelemetryRegistry::default());
    let mut wire = DatagramWire::new(Transport::Kcp, 1200, TEST_MAX_PEERS)
        .with_telemetry(42, Arc::clone(&telemetry));
    for peer in [first, second] {
        wire.authorize_peer(peer, 7).unwrap();
        wire.send(
            &socket,
            peer,
            &Record::new(RecordKind::Handshake, 0, b"data"),
            1200,
            false,
        )
        .await
        .unwrap();
        assert!(telemetry.snapshot(42, peer).is_some());
    }
    wire.remove_peer(first);
    assert!(telemetry.snapshot(42, first).is_none());
    drop(wire);
    assert!(telemetry.snapshot(42, second).is_none());
}

#[test]
fn removing_a_peer_releases_every_wire_allocation() {
    let peer = SocketAddr::from(([127, 0, 0, 1], 7001));
    let mut wire = DatagramWire::new(Transport::Kcp, 1200, TEST_MAX_PEERS);
    wire.engines
        .insert(peer, super::RustKcpEngine::new(7).unwrap());
    wire.pending.insert(
        peer,
        super::PendingRecord {
            bytes: vec![1],
            last_sent: std::time::Instant::now(),
            attempts: 1,
        },
    );
    wire.seen.insert(
        peer,
        super::SeenRecord {
            request: vec![2],
            response: Some(vec![3]),
        },
    );

    wire.remove_peer(peer);

    assert!(!wire.engines.contains_key(&peer));
    assert!(!wire.pending.contains_key(&peer));
    assert!(!wire.seen.contains_key(&peer));
}

#[tokio::test]
async fn invalid_input_does_not_poison_the_last_control_response_cache() {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer = receiver.local_addr().unwrap();
    let mut wire = DatagramWire::new(Transport::Udp, 1200, 8);
    wire.begin_input(peer, b"authenticated request");
    wire.send_response(
        &socket,
        peer,
        &Record::new(RecordKind::Protected, 1, b"cached ciphertext"),
        128,
    )
    .await
    .unwrap();
    wire.end_input(true);
    wire.send_reliable(
        &socket,
        peer,
        &Record::new(RecordKind::Protected, 1, b"pending transition"),
        128,
    )
    .await
    .unwrap();
    wire.begin_input(peer, b"invalid or unrelated traffic");
    wire.end_input(false);
    assert_eq!(wire.pending.len(), 1);
    let (duplicate, response) = wire.begin_input(peer, b"authenticated request");
    assert!(
        duplicate,
        "invalid input evicted authenticated duplicate cache"
    );
    assert!(response.is_some());
}

#[test]
fn partially_invalid_kcp_packet_cannot_leak_runtime_byte_reservations() {
    let peer = SocketAddr::from(([127, 0, 0, 1], 7111));
    let mut wire = DatagramWire::new(Transport::Kcp, 1200, 8);
    wire.authorize_peer(peer, 37).unwrap();
    wire.queue_kcp(peer, b"data", false).unwrap();
    wire.engines.get_mut(&peer).unwrap().update(0, &mut |_| {});
    assert!(wire.kcp_queued_bytes > 0);
    let mut ack = vec![0u8; 24];
    ack[..4].copy_from_slice(&37u32.to_le_bytes());
    ack[4] = 82;
    ack[6..8].copy_from_slice(&128u16.to_le_bytes());
    ack[16..20].copy_from_slice(&1u32.to_le_bytes());
    let mut bad = ack.clone();
    bad[..4].copy_from_slice(&38u32.to_le_bytes());
    ack.extend(bad);
    assert!(wire.receive(peer, &ack).is_err());
    assert_eq!(
        wire.kcp_queued_bytes,
        wire.engines.get(&peer).unwrap().queued_bytes()
    );
    wire.remove_peer(peer);
    assert_eq!(wire.kcp_queued_bytes, 0);
}

#[test]
fn kcp_repeated_wakeups_keep_one_deadline_and_cannot_postpone_due_work() {
    let mut wire = DatagramWire::new(Transport::Kcp, 1200, 8);
    let peer = SocketAddr::from(([127, 0, 0, 1], 7112));
    wire.schedule_update(peer, 10);
    for deadline in 11..10_000 {
        wire.schedule_update(peer, deadline);
    }
    assert_eq!(
        wire.scheduled_updates[&peer], 10,
        "input cannot postpone an earlier scheduled flush"
    );
    assert_eq!(
        wire.update_deadlines.len(),
        1,
        "one peer grew the timer heap"
    );
    wire.schedule_update(peer, 2);
    assert_eq!(wire.scheduled_updates[&peer], 2);
    assert_eq!(wire.update_deadlines.len(), 1);
    wire.remove_peer(peer);
    assert!(
        wire.update_deadlines.is_empty(),
        "retired peers leave no stale deadlines"
    );
}

#[test]
fn kcp_idle_engines_leave_update_schedule() {
    let runtime = crate::NetworkRuntime::new(crate::RuntimeConfig {
        worker_threads: 1,
        ..crate::RuntimeConfig::production()
    })
    .unwrap();
    runtime.runtime.block_on(async {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut wire = DatagramWire::new(Transport::Kcp, 1200, 1024);
        for port in 10000..11024 {
            let peer = SocketAddr::from(([127, 0, 0, 1], port));
            wire.authorize_peer(peer, u32::from(port)).unwrap();
            wire.engine(peer).unwrap();
            wire.schedule_update(peer, 0);
        }
        for _ in 0..4 {
            assert!(wire.flush(&socket, &runtime.shared).await.is_empty());
        }
        assert!(
            wire.scheduled_updates.is_empty(),
            "1024 idle engines still wake every 10ms"
        );
        assert!(wire.update_deadlines.is_empty());
    });
    runtime.stop(Duration::ZERO).unwrap();
}

#[test]
fn kcp_bounded_batches_catch_up_2048_active_peers() {
    let runtime = crate::NetworkRuntime::new(crate::RuntimeConfig {
        worker_threads: 1,
        ..crate::RuntimeConfig::production()
    })
    .unwrap();
    runtime.runtime.block_on(async {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        for count in [128, 512, 1024, 2048] {
            let mut wire = DatagramWire::new(Transport::Kcp, 1200, count);
            for port in 12000..12000 + count as u16 {
                let peer = SocketAddr::from(([127, 0, 0, 1], port));
                wire.authorize_peer(peer, u32::from(port)).unwrap();
                wire.queue_kcp(peer, b"one scheduled frame", false).unwrap();
                wire.schedule_update(peer, 0);
            }
            let started = std::time::Instant::now();
            for batch in 0..count.div_ceil(super::MAX_KCP_UPDATES_PER_FLUSH) {
                assert!(wire.next_kcp_deadline().unwrap() <= tokio::time::Instant::now());
                assert!(wire.flush(&socket, &runtime.shared).await.is_empty());
                let emitted = wire
                    .engines
                    .values()
                    .filter(|engine| engine.retransmission_snapshot().segments_sent != 0)
                    .count();
                assert_eq!(
                    emitted,
                    ((batch + 1) * super::MAX_KCP_UPDATES_PER_FLUSH).min(count)
                );
                tokio::task::yield_now().await;
            }
            eprintln!(
                "KCP short scheduling probe: peers={count} first-send-us={} retained-deadlines={}",
                started.elapsed().as_micros(),
                wire.update_deadlines.len()
            );
            assert_eq!(wire.update_deadlines.len(), count);
        }
    });
    runtime.stop(Duration::ZERO).unwrap();
}

#[test]
fn deferred_controls_bypass_blocked_data_with_a_bounded_service_share() {
    use crate::state::{ByteBudget, Outbound, OutboundKind};
    use bytes::Bytes;
    use std::collections::VecDeque;
    let mut wire = DatagramWire::new(Transport::Kcp, 1200, 8);
    let peer = "127.0.0.1:9876".parse().unwrap();
    let budget = ByteBudget::new(4096);
    let mut queue = VecDeque::from([
        Outbound::new(Bytes::from_static(b"data-first")),
        Outbound::new(Bytes::from_static(b"data-second")),
    ]);
    for id in 0..16 {
        queue.push_back(
            Outbound::with_game_control(Bytes::from(vec![id]), &budget, &budget).unwrap(),
        );
    }
    for id in 0..8 {
        let control = wire.pop_deferred(peer, &mut queue).unwrap();
        assert_eq!(control.kind, OutboundKind::GameControl);
        assert_eq!(control.bytes.as_ref(), &[id]);
    }
    let data = wire.pop_deferred(peer, &mut queue).unwrap();
    assert_eq!(data.bytes.as_ref(), b"data-first");
    // A failed data send keeps its own FIFO head, while the next control still progresses.
    queue.push_front(data);
    assert_eq!(
        wire.pop_deferred(peer, &mut queue).unwrap().bytes.as_ref(),
        &[8]
    );
    wire.remove_peer(peer);
    assert!(wire.deferred_control_burst.is_empty());
}
