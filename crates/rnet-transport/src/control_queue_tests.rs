use crate::outbound_queue as mpsc;
use crate::state::{OutboundKind, SessionTarget};
use crate::{NetworkRuntime, RuntimeConfig};
use rnet_core::ErrorCode;
use std::time::Duration;

#[test]
fn control_admission_survives_full_application_channel_and_byte_budget() {
    let runtime = NetworkRuntime::new(RuntimeConfig {
        worker_threads: 1,
        max_runtime_queued_bytes: 25,
        max_session_queued_bytes: 25,
        ..RuntimeConfig::production()
    })
    .unwrap();
    let (sender, mut receiver) = mpsc::channel(1);
    let session = runtime.insert_session(77, SessionTarget::Tcp(sender));
    runtime
        .shared
        .sessions
        .lock()
        .unwrap()
        .get_mut(session)
        .unwrap()
        .allows_game_controls = true;
    runtime.send(session, b"first").unwrap();
    assert_eq!(
        runtime.send(session, b"other").unwrap_err().code(),
        ErrorCode::WouldBlock
    );
    runtime
        .send_game_control(session, b"ack")
        .expect("business saturation must leave control capacity");
    assert_eq!(receiver.try_recv().unwrap().kind, OutboundKind::GameControl);
    assert_eq!(receiver.try_recv().unwrap().kind, OutboundKind::Data);
    runtime.stop(Duration::ZERO).unwrap();
}

#[test]
fn reserved_control_lane_is_bounded_and_data_has_a_service_share() {
    let runtime = NetworkRuntime::new(RuntimeConfig {
        worker_threads: 1,
        ..RuntimeConfig::production()
    })
    .unwrap();
    let (sender, mut receiver) = mpsc::channel(1);
    let session = runtime.insert_session(77, SessionTarget::Tcp(sender));
    runtime
        .shared
        .sessions
        .lock()
        .unwrap()
        .get_mut(session)
        .unwrap()
        .allows_game_controls = true;
    runtime.send(session, b"ordinary").unwrap();
    for index in 0..crate::outbound_queue::CONTROL_SLOTS {
        runtime.send_game_control(session, &[index as u8]).unwrap();
    }
    assert_eq!(
        runtime
            .send_game_control(session, b"overflow")
            .unwrap_err()
            .code(),
        ErrorCode::WouldBlock
    );
    for index in 0..crate::outbound_queue::CONTROL_BURST {
        let outbound = receiver.try_recv().unwrap();
        assert_eq!(outbound.kind, OutboundKind::GameControl);
        assert_eq!(outbound.bytes.as_ref(), &[index]);
    }
    assert_eq!(
        receiver.try_recv().unwrap().kind,
        OutboundKind::Data,
        "controls starved business data"
    );
    while receiver.try_recv().is_ok() {}
    assert_eq!(runtime.metrics_snapshot().queued_send_bytes, 0);
    runtime.stop(Duration::ZERO).unwrap();
}

#[test]
fn datagram_control_pickup_continues_when_business_deferred_storage_is_full() {
    let runtime = NetworkRuntime::new(RuntimeConfig {
        worker_threads: 1,
        ..RuntimeConfig::production()
    })
    .unwrap();
    runtime.runtime.block_on(async {
        for kcp in [false, true] {
            let (sender, mut receiver) = mpsc::channel(1);
            let peer = "127.0.0.1:9000".parse().unwrap();
            let target = if kcp {
                SessionTarget::Kcp {
                    sender,
                    peer,
                    cleanup: None,
                }
            } else {
                SessionTarget::Udp {
                    sender,
                    peer,
                    cleanup: None,
                    max_frame_len: 1200,
                }
            };
            let session = runtime.insert_session(77, target);
            runtime
                .shared
                .sessions
                .lock()
                .unwrap()
                .get_mut(session)
                .unwrap()
                .allows_game_controls = true;
            runtime.send(session, b"ordinary").unwrap();
            runtime.send_game_control(session, b"heartbeat").unwrap();
            let (_, control) = tokio::time::timeout(
                Duration::from_millis(100),
                receiver.recv_with_limits(false, true),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(control.kind, OutboundKind::GameControl);
            drop(control);
            assert_eq!(receiver.try_recv().unwrap().1.kind, OutboundKind::Data);
            runtime
                .close_session(session, ErrorCode::Cancelled)
                .unwrap();
        }
    });
    runtime.stop(Duration::ZERO).unwrap();
}
