#![cfg(target_os = "linux")]
use rnet_core::Transport;
use rnet_game::{
    GameClientConfig, GameEvent, GameProtocol, GameRuntime, GameRuntimeConfig, GameServerConfig,
};
use rnet_security::Keypair;
use rnet_transport::ClientSecurity;
use std::time::{Duration, Instant};

fn fds() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}
fn until(runtime: &GameRuntime, mut handle: impl FnMut(GameEvent), done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !done() && Instant::now() < deadline {
        for event in runtime.poll(32, Duration::from_millis(2)) {
            handle(event);
        }
    }
    assert!(
        done(),
        "resume lifecycle did not reach its expected boundary"
    );
}

#[test]
fn repeated_udp_kcp_takeovers_reclaim_old_endpoint_fds_and_budgets() {
    use std::cell::{Cell, RefCell};
    for transport in [Transport::Udp, Transport::Kcp] {
        let key = Keypair::generate().unwrap();
        let mut config = GameRuntimeConfig::production();
        // Listener + current connector + one candidate; any leaked connector
        // prevents the next takeover, independent of how many cycles are run.
        config.network.max_endpoints = 3;
        let runtime = GameRuntime::new_with_client_security(
            config,
            ClientSecurity::pinned(Keypair::generate().unwrap(), key.public.clone()),
        )
        .unwrap();
        let protocol = GameProtocol::new(76, 1, 1);
        let listener = runtime
            .listen(GameServerConfig {
                transport,
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                local_key: key,
                initial_encryption: true,
                protocol,
            })
            .unwrap();
        let connect = || GameClientConfig {
            transport,
            bind_addr: None,
            remote_addr: runtime.endpoint_local_addr(listener).unwrap(),
            join_ticket: vec![],
            protocol,
        };
        let mut endpoint = runtime.connect(connect()).unwrap();
        let ss = Cell::new(0);
        let cs = Cell::new(0);
        until(
            &runtime,
            |event| match event {
                GameEvent::AuthRequest { session, .. } => {
                    runtime.auth_decide(session, true).unwrap()
                }
                GameEvent::SessionReady {
                    endpoint: e,
                    session,
                } if e == listener => ss.set(session),
                GameEvent::SessionReady {
                    endpoint: e,
                    session,
                } if e == endpoint => cs.set(session),
                _ => {}
            },
            || ss.get() != 0 && cs.get() != 0,
        );
        let baseline = fds();
        for cycle in 0..12 {
            runtime
                .issue_resume_ticket(ss.get(), b"same identity")
                .unwrap();
            let ticket = RefCell::new(None);
            until(
                &runtime,
                |event| {
                    if let GameEvent::ResumeTicket { ticket: value, .. } = event {
                        *ticket.borrow_mut() = Some(value);
                    }
                },
                || ticket.borrow().is_some(),
            );
            let old_endpoint = endpoint;
            let old_server = ss.get();
            let old_client = cs.get();
            endpoint = runtime
                .connect_resume(connect(), old_client, &ticket.borrow_mut().take().unwrap())
                .unwrap();
            let mapped = Cell::new(0);
            until(
                &runtime,
                |event| match event {
                    GameEvent::ResumeRequest { session, .. } => {
                        runtime.auth_decide(session, true).unwrap()
                    }
                    GameEvent::SessionResumed {
                        endpoint: e,
                        old_session,
                        new_session,
                    } => {
                        if e == listener {
                            assert_eq!(old_session, old_server);
                            ss.set(new_session);
                        } else {
                            assert_eq!(e, endpoint);
                            assert_eq!(old_session, old_client);
                            cs.set(new_session);
                        }
                        mapped.set(mapped.get() + 1);
                    }
                    _ => {}
                },
                || mapped.get() == 2,
            );
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline
                && (runtime.metrics_snapshot().current_endpoints != 2
                    || fds() > baseline
                    || runtime.metrics_snapshot().queued_send_bytes != 0)
            {
                runtime.poll(32, Duration::from_millis(2));
            }
            let metrics = runtime.metrics_snapshot();
            assert_eq!(metrics.current_endpoints, 2, "{transport:?} cycle {cycle}");
            assert_eq!(metrics.current_sessions, 2);
            assert_eq!(metrics.pending_handshakes, 0);
            assert_eq!(metrics.queued_send_bytes, 0);
            assert!(runtime.endpoint_local_addr(old_endpoint).is_err());
            assert!(
                fds() <= baseline,
                "{transport:?} cycle {cycle}: old client socket retained"
            );
            runtime.send(cs.get(), b"after takeover").unwrap();
            let delivered = Cell::new(false);
            until(
                &runtime,
                |event| {
                    if let GameEvent::Message(message) = event {
                        if message.session == ss.get()
                            && message.payload.as_ref() == b"after takeover"
                        {
                            delivered.set(true);
                        }
                    }
                },
                || delivered.get(),
            );
        }
        runtime.stop(Duration::ZERO).unwrap();
    }
}
