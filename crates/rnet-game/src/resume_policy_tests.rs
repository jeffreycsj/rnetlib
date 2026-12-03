//! Real transports: ticket issued before a later mode change, then resume after
//! disconnect. The inherited policy must be committed before either ready mapping.
use crate::{
    GameClientConfig, GameEvent, GameProtocol, GameRuntime, GameRuntimeConfig, GameServerConfig,
};
use rnet_core::{ErrorCode, Transport};
use rnet_security::Keypair;
use rnet_transport::{ClientSecurity, SecurityMode};
use std::time::{Duration, Instant};

#[test]
fn resume_retains_last_effective_mode_even_after_disconnect() {
    for transport in [Transport::Tcp, Transport::Udp, Transport::Kcp] {
        for initial in [false, true] {
            let key = Keypair::generate().unwrap();
            let mut config = GameRuntimeConfig::production();
            config.network.worker_threads = 1;
            config.network.security_policy.allow_plaintext_business_data = true;
            let runtime = GameRuntime::new_with_client_security(
                config,
                ClientSecurity::pinned(Keypair::generate().unwrap(), key.public.clone()),
            )
            .unwrap();
            let listener = runtime
                .listen(GameServerConfig {
                    transport,
                    bind_addr: "127.0.0.1:0".parse().unwrap(),
                    local_key: key,
                    initial_encryption: initial,
                    protocol: GameProtocol::new(71, 1, 1),
                })
                .unwrap();
            let config = || GameClientConfig {
                transport,
                bind_addr: None,
                remote_addr: runtime.endpoint_local_addr(listener).unwrap(),
                join_ticket: vec![],
                protocol: GameProtocol::new(71, 1, 1),
            };
            let endpoint = runtime.connect(config()).unwrap();
            let (mut server, mut client) = (0, 0);
            let limit = Instant::now() + Duration::from_secs(5);
            while (server == 0 || client == 0) && Instant::now() < limit {
                for event in runtime.poll(32, Duration::from_millis(5)) {
                    match event {
                        GameEvent::AuthRequest { session, .. } => {
                            runtime.auth_decide(session, true).unwrap()
                        }
                        GameEvent::SessionReady {
                            session,
                            endpoint: e,
                        } if e == listener => server = session,
                        GameEvent::SessionReady {
                            session,
                            endpoint: e,
                        } if e == endpoint => client = session,
                        _ => {}
                    }
                }
            }
            assert!(server != 0 && client != 0);
            runtime.issue_resume_ticket(server, b"player").unwrap();
            let mut ticket = None;
            while ticket.is_none() && Instant::now() < limit {
                for event in runtime.poll(32, Duration::from_millis(5)) {
                    if let GameEvent::ResumeTicket { ticket: t, .. } = event {
                        ticket = Some(t);
                    }
                }
            }
            let ticket = ticket.expect("ticket");
            runtime.set_encryption(server, !initial).unwrap();
            let mut switches = 0;
            while switches < 2 && Instant::now() < limit {
                for event in runtime.poll(32, Duration::from_millis(5)) {
                    if let GameEvent::SecurityChanged { encrypted, .. } = event {
                        assert_eq!(encrypted, !initial);
                        switches += 1;
                    }
                }
            }
            assert_eq!(switches, 2);
            // Transport failure (not application kick/revocation) preserves the ticket.
            runtime
                .network
                .close_session(server, ErrorCode::IoError)
                .unwrap();
            runtime
                .network
                .close_session(client, ErrorCode::IoError)
                .unwrap();
            runtime.poll(32, Duration::ZERO);
            runtime.connect_resume(config(), client, &ticket).unwrap();
            let mut resumed = 0;
            let limit = Instant::now() + Duration::from_secs(5);
            while resumed < 2 && Instant::now() < limit {
                for event in runtime.poll(32, Duration::from_millis(5)) {
                    match event {
                        GameEvent::ResumeRequest { session, .. } => {
                            runtime.auth_decide(session, true).unwrap()
                        }
                        GameEvent::SessionResumed { new_session, .. } => {
                            let expected = if initial {
                                SecurityMode::Plaintext
                            } else {
                                SecurityMode::Encrypted
                            };
                            assert_eq!(runtime.network.session_security_state(new_session).unwrap().settled_mode(), Some(expected), "{transport:?}: ready inherited listener default instead of last effective mode");
                            resumed += 1;
                        }
                        GameEvent::ProtocolViolation { .. } => panic!("resume protocol failure"),
                        _ => {}
                    }
                }
            }
            assert_eq!(resumed, 2, "{transport:?}: resume did not become ready");
            runtime.stop(Duration::ZERO).unwrap();
        }
    }
}

#[test]
fn queued_game_messages_keep_protection_across_server_downgrade() {
    for transport in [Transport::Tcp, Transport::Udp, Transport::Kcp] {
        let key = Keypair::generate().unwrap();
        let mut options = GameRuntimeConfig::production();
        options.network.worker_threads = 1;
        options
            .network
            .security_policy
            .allow_plaintext_business_data = true;
        let runtime = GameRuntime::new_with_client_security(
            options,
            ClientSecurity::pinned(Keypair::generate().unwrap(), key.public.clone()),
        )
        .unwrap();
        let listener = runtime
            .listen(GameServerConfig {
                transport,
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                local_key: key,
                initial_encryption: true,
                protocol: GameProtocol::new(72, 1, 1),
            })
            .unwrap();
        let endpoint = runtime
            .connect(GameClientConfig {
                transport,
                bind_addr: None,
                remote_addr: runtime.endpoint_local_addr(listener).unwrap(),
                join_ticket: vec![],
                protocol: GameProtocol::new(72, 1, 1),
            })
            .unwrap();
        let (mut server, mut client) = (0, 0);
        let limit = Instant::now() + Duration::from_secs(5);
        while (server == 0 || client == 0) && Instant::now() < limit {
            for event in runtime.poll(32, Duration::from_millis(5)) {
                match event {
                    GameEvent::AuthRequest { session, .. } => {
                        runtime.auth_decide(session, true).unwrap()
                    }
                    GameEvent::SessionReady {
                        session,
                        endpoint: e,
                    } if e == listener => server = session,
                    GameEvent::SessionReady {
                        session,
                        endpoint: e,
                    } if e == endpoint => client = session,
                    _ => {}
                }
            }
        }
        assert!(server != 0 && client != 0);
        runtime.send(server, b"queued-secret").unwrap();
        runtime.send_latest(server, 1, b"snapshot-secret").unwrap();
        runtime.set_encryption(server, false).unwrap();
        // Service only transport notifications while game queues remain pending.
        let mut switches = 0;
        while switches < 2 && Instant::now() < limit {
            for event in runtime.network.poll_events(32, Duration::from_millis(5)) {
                if event.event_type == rnet_core::EventType::SecurityChanged {
                    switches += 1;
                }
            }
        }
        assert_eq!(switches, 2);
        assert_eq!(runtime.flush_scheduled(32), 1);
        assert_eq!(runtime.flush_realtime(32), 1);
        let mut messages = 0;
        while messages < 2 && Instant::now() < limit {
            for event in runtime.network.poll_events(32, Duration::from_millis(5)) {
                if event.event_type == rnet_core::EventType::Message {
                    assert_eq!(event.session, client);
                    assert!(
                        event.integrity_verified,
                        "{transport:?}: previously encrypted admission leaked plaintext"
                    );
                    messages += 1;
                }
            }
        }
        assert_eq!(messages, 2);
        runtime.send(server, b"new-plaintext").unwrap();
        runtime.flush_scheduled(32);
        let mut received_plain = false;
        while !received_plain && Instant::now() < limit {
            for event in runtime.network.poll_events(32, Duration::from_millis(5)) {
                if event.event_type == rnet_core::EventType::Message {
                    assert!(
                        !event.integrity_verified,
                        "post-barrier sends must follow plaintext policy"
                    );
                    received_plain = true;
                }
            }
        }
        assert!(received_plain);
        runtime.stop(Duration::ZERO).unwrap();
    }
}
