use rnet_core::{ErrorCode, Transport};
use rnet_game::{
    GameClientConfig, GameEvent, GameProtocol, GameRuntime, GameRuntimeConfig, GameServerConfig,
};
use rnet_security::Keypair;
use rnet_transport::ClientSecurity;
use std::time::{Duration, Instant};

fn connected(transport: Transport) -> (GameRuntime, u64) {
    let server = Keypair::generate().unwrap();
    let security = ClientSecurity::pinned(Keypair::generate().unwrap(), server.public.clone());
    let mut config = GameRuntimeConfig::production();
    config.network.worker_threads = 1;
    config.scheduled_queue.max_queued_messages = 1;
    config.realtime_queue.max_keys_per_session = 1;
    let runtime = GameRuntime::new_with_client_security(config, security).unwrap();
    let listener = runtime
        .listen(GameServerConfig {
            transport,
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            local_key: server,
            initial_encryption: true,
            protocol: GameProtocol::new(9, 1, 1),
        })
        .unwrap();
    runtime
        .connect(GameClientConfig {
            transport,
            bind_addr: None,
            remote_addr: runtime.endpoint_local_addr(listener).unwrap(),
            join_ticket: b"test".to_vec(),
            protocol: GameProtocol::new(9, 1, 1),
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut ready = Vec::new();
    while ready.len() < 2 {
        assert!(Instant::now() < deadline, "game readiness timeout");
        for event in runtime.poll(32, Duration::from_millis(5)) {
            match event {
                GameEvent::AuthRequest { session, .. } => {
                    runtime.auth_decide(session, true).unwrap()
                }
                GameEvent::SessionReady { session, .. } => ready.push(session),
                GameEvent::Writable { .. } => panic!("unsolicited Writable before any send"),
                _ => {}
            }
        }
    }
    (runtime, ready[0])
}

#[test]
fn staging_backpressure_recovers_without_losing_zero_capacity_notifications() {
    for transport in [Transport::Tcp, Transport::Udp, Transport::Kcp] {
        for latest in [false, true] {
            let (runtime, session) = connected(transport);
            if latest {
                runtime.send_latest(session, 1, b"first").unwrap();
            } else {
                runtime.send(session, b"first").unwrap();
            }
            for _ in 0..4 {
                let result = if latest {
                    runtime.send_latest(session, 2, b"retry")
                } else {
                    runtime.send(session, b"retry")
                };
                assert_eq!(result.unwrap_err().code(), ErrorCode::WouldBlock);
            }
            // Zero capacity drives forwarding but must retain the recovery notification.
            for _ in 0..3 {
                assert!(runtime.poll(0, Duration::ZERO).is_empty());
            }
            let deadline = Instant::now() + Duration::from_secs(1);
            let mut writable = 0;
            while Instant::now() < deadline {
                for event in runtime.poll(1, Duration::from_millis(5)) {
                    if let GameEvent::Writable { session: owner, .. } = event {
                        assert_eq!(owner, session);
                        writable += 1;
                    }
                }
                if writable > 0 {
                    break;
                }
            }
            assert_eq!(
                writable, 1,
                "no staging recovery hint: {transport:?}, latest={latest}"
            );
            assert!(!runtime
                .poll(64, Duration::ZERO)
                .iter()
                .any(|e| matches!(e, GameEvent::Writable { .. })));
            if latest {
                runtime.send_latest(session, 2, b"retry").unwrap();
            } else {
                runtime.send(session, b"retry").unwrap();
            }
            // A second blocked attempt must not resurrect a closed handle.
            let blocked = if latest {
                runtime.send_latest(session, 3, b"closed")
            } else {
                runtime.send(session, b"closed")
            };
            assert_eq!(blocked.unwrap_err().code(), ErrorCode::WouldBlock);
            runtime.close_session(session).unwrap();
            assert!(!runtime.poll(64, Duration::ZERO).iter().any(
                |e| matches!(e, GameEvent::Writable { session: owner, .. } if *owner == session)
            ));
            runtime.stop(Duration::ZERO).unwrap();
        }
    }
}
