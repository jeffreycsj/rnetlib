#![cfg(target_os = "linux")]
use rnet_core::{ErrorCode, EventType, Transport};
use rnet_security::Keypair;
use rnet_transport::{
    ClientConfig, ClientSecurity, NetworkRuntime, RuntimeConfig, SecurityMode, ServerConfig,
};
use std::{
    thread,
    time::{Duration, Instant},
};

fn fds() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}

#[test]
fn repeated_datagram_client_close_reclaims_endpoint_budget_and_socket_fds() {
    for transport in [Transport::Udp, Transport::Kcp] {
        timeout_cleanup(transport);
        let key = Keypair::generate().unwrap();
        let server = NetworkRuntime::new(RuntimeConfig::production()).unwrap();
        let client = NetworkRuntime::new_with_client_security(
            RuntimeConfig {
                max_endpoints: 1,
                ..RuntimeConfig::production()
            },
            Some(ClientSecurity::pinned(
                Keypair::generate().unwrap(),
                key.public.clone(),
            )),
        )
        .unwrap();
        let listener = server
            .listen(ServerConfig {
                transport,
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                local_key: key,
                initial_security: SecurityMode::Encrypted,
            })
            .unwrap();
        let remote = server.endpoint_local_addr(listener).unwrap();
        // This test is the only test in its integration-test process. Count after
        // runtime reactors/listener exist, so only per-connection FD growth remains.
        let baseline = fds();
        for cycle in 0..16 {
            let endpoint = client
                .connect(ClientConfig {
                    transport,
                    bind_addr: None,
                    remote_addr: remote,
                    join_payload: Vec::new(),
                })
                .unwrap();
            let (mut ss, mut cs) = (0, 0);
            let deadline = Instant::now() + Duration::from_secs(3);
            while (ss == 0 || cs == 0) && Instant::now() < deadline {
                for e in server.poll_events(32, Duration::from_millis(1)) {
                    if e.event_type == EventType::AuthRequest {
                        server.auth_decide(e.session, true).unwrap();
                    }
                    if e.event_type == EventType::SessionOpened {
                        ss = e.session;
                    }
                }
                for e in client.poll_events(32, Duration::from_millis(1)) {
                    if e.event_type == EventType::SessionOpened {
                        cs = e.session;
                    }
                }
            }
            assert_ne!(ss, 0);
            assert_ne!(cs, 0);
            client.send(cs, b"last payload before cleanup").unwrap();
            client.close_session(cs, ErrorCode::Cancelled).unwrap();
            server.close_session(ss, ErrorCode::Cancelled).unwrap();
            while Instant::now() < deadline
                && (client.metrics_snapshot().current_endpoints != 0
                    || fds() > baseline
                    || client.metrics_snapshot().queued_send_bytes != 0)
            {
                client.poll_events(32, Duration::ZERO);
                server.poll_events(32, Duration::ZERO);
                thread::sleep(Duration::from_millis(1));
            }
            let m = client.metrics_snapshot();
            assert_eq!(m.current_endpoints, 0, "{transport:?} cycle {cycle}");
            assert_eq!(m.current_sessions, 0);
            assert_eq!(m.pending_handshakes, 0);
            assert_eq!(m.queued_send_bytes, 0);
            assert!(client.endpoint_local_addr(endpoint).is_err());
            assert!(
                fds() <= baseline,
                "{transport:?} cycle {cycle}: leaked socket FD"
            );
        }
    }
}

fn timeout_cleanup(transport: Transport) {
    let key = Keypair::generate().unwrap();
    let client = NetworkRuntime::new_with_client_security(
        RuntimeConfig {
            max_endpoints: 1,
            handshake_timeout: Duration::from_millis(120),
            ..RuntimeConfig::production()
        },
        Some(ClientSecurity::pinned(
            Keypair::generate().unwrap(),
            key.public.clone(),
        )),
    )
    .unwrap();
    // Keep the remote UDP port bound but silent: exercise the actual timer path,
    // not ICMP refusal or an explicit application close.
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let baseline = fds();
    for cycle in 0..8 {
        let endpoint = client
            .connect(ClientConfig {
                transport,
                bind_addr: None,
                remote_addr: silent.local_addr().unwrap(),
                join_payload: vec![],
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut failed = false;
        while Instant::now() < deadline {
            for event in client.poll_events(32, Duration::from_millis(5)) {
                if event.event_type == EventType::JoinFailed && event.endpoint == endpoint {
                    assert_eq!(event.status, ErrorCode::Timeout);
                    failed = true;
                }
            }
            let m = client.metrics_snapshot();
            if failed && m.current_endpoints == 0 && fds() <= baseline {
                break;
            }
        }
        let m = client.metrics_snapshot();
        assert!(
            failed,
            "{transport:?} timeout cycle {cycle} did not notify failure"
        );
        assert_eq!(m.current_endpoints, 0);
        assert_eq!(m.pending_handshakes, 0);
        assert_eq!(m.current_sessions, 0);
        assert_eq!(m.queued_send_bytes, 0);
        assert!(fds() <= baseline, "timeout leaked socket FD");
    }
}
