//! A pending old-route switch must settle before a resume inherits its policy.
use crate::{
    GameClientConfig, GameEvent, GameProtocol, GameRuntime, GameRuntimeConfig, GameServerConfig,
};
use rnet_core::{ErrorCode, Transport};
use rnet_security::Keypair;
use rnet_transport::{ClientSecurity, SecurityMode};
use std::{
    io::ErrorKind,
    net::UdpSocket,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

#[test]
fn resume_waits_for_old_switch_ack_and_rejects_new_old_route_commands() {
    let key = Keypair::generate().unwrap();
    let runtime = GameRuntime::new_with_client_security(
        GameRuntimeConfig::production().allow_plaintext_business_data(true),
        ClientSecurity::pinned(Keypair::generate().unwrap(), key.public.clone()),
    )
    .unwrap();
    let protocol = GameProtocol::new(74, 1, 1);
    let listener = runtime
        .listen(GameServerConfig {
            transport: Transport::Udp,
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            local_key: key,
            initial_encryption: false,
            protocol,
        })
        .unwrap();
    let server = runtime.endpoint_local_addr(listener).unwrap();
    let proxy = UdpSocket::bind("127.0.0.1:0").unwrap();
    proxy
        .set_read_timeout(Some(Duration::from_millis(5)))
        .unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let blocked = AtomicBool::new(false);
    let dropped = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let (blocked, dropped, stop) = (&blocked, &dropped, &stop);
        scope.spawn(move || {
            let mut peer = None;
            let mut bytes = [0u8; 65535];
            while !stop.load(Ordering::Acquire) {
                let (len, source) = match proxy.recv_from(&mut bytes) {
                    Ok(p) => p,
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                        continue
                    }
                    Err(e) => panic!("proxy: {e}"),
                };
                let target = if source == server {
                    if let Some(peer) = peer {
                        peer
                    } else {
                        continue;
                    }
                } else {
                    peer = Some(source);
                    server
                };
                if source != server && len > 6 && bytes[6] == 4 && blocked.load(Ordering::Acquire) {
                    dropped.fetch_add(1, Ordering::Release);
                    continue;
                }
                proxy.send_to(&bytes[..len], target).unwrap();
            }
        });
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let config = |remote_addr| GameClientConfig {
                transport: Transport::Udp,
                bind_addr: None,
                remote_addr,
                join_ticket: vec![],
                protocol,
            };
            let endpoint = runtime.connect(config(proxy_addr)).unwrap();
            let (mut ss, mut cs) = (0, 0);
            let deadline = Instant::now() + Duration::from_secs(5);
            while (ss == 0 || cs == 0) && Instant::now() < deadline {
                for e in runtime.poll(32, Duration::from_millis(2)) {
                    match e {
                        GameEvent::AuthRequest { session, .. } => {
                            runtime.auth_decide(session, true).unwrap()
                        }
                        GameEvent::SessionReady {
                            endpoint: e,
                            session,
                        } if e == listener => ss = session,
                        GameEvent::SessionReady {
                            endpoint: e,
                            session,
                        } if e == endpoint => cs = session,
                        _ => {}
                    }
                }
            }
            assert!(ss != 0 && cs != 0);
            runtime.issue_resume_ticket(ss, b"identity").unwrap();
            let mut ticket = None;
            while ticket.is_none() && Instant::now() < deadline {
                for e in runtime.poll(32, Duration::from_millis(2)) {
                    if let GameEvent::ResumeTicket { ticket: t, .. } = e {
                        ticket = Some(t);
                    }
                }
            }
            let ticket = ticket.expect("resume ticket");
            blocked.store(true, Ordering::Release);
            runtime.set_encryption(ss, true).unwrap();
            let old = runtime.network.session_security_state(ss).unwrap();
            runtime.connect_resume(config(server), cs, &ticket).unwrap();
            let mut candidate = 0;
            while (candidate == 0 || dropped.load(Ordering::Acquire) == 0)
                && Instant::now() < deadline
            {
                for e in runtime.poll(32, Duration::from_millis(2)) {
                    match e {
                        GameEvent::ResumeRequest { session, .. } => {
                            candidate = session;
                            runtime.auth_decide(session, true).unwrap();
                        }
                        GameEvent::SessionResumed { .. } => {
                            panic!("ready before inherited mode settled")
                        }
                        _ => {}
                    }
                }
            }
            assert_ne!(candidate, 0);
            assert!(dropped.load(Ordering::Acquire) > 0);
            assert_eq!(old.settled_mode(), None);
            assert_eq!(
                runtime.set_encryption(ss, false).unwrap_err().code(),
                ErrorCode::WouldBlock
            );
            // Leave the ACK path closed long enough to exercise candidate maintenance.
            let hold = Instant::now() + Duration::from_millis(120);
            while Instant::now() < hold {
                for e in runtime.poll(32, Duration::from_millis(2)) {
                    assert!(
                        !matches!(e, GameEvent::SessionResumed { .. }),
                        "premature takeover"
                    );
                }
            }
            assert_eq!(old.settled_mode(), None);
            blocked.store(false, Ordering::Release);
            let mut resumed = 0;
            let deadline = Instant::now() + Duration::from_secs(3);
            while resumed < 2 && Instant::now() < deadline {
                for e in runtime.poll(32, Duration::from_millis(2)) {
                    if let GameEvent::SessionResumed { new_session, .. } = e {
                        assert_eq!(old.settled_mode(), Some(SecurityMode::Encrypted));
                        assert_eq!(
                            runtime
                                .network
                                .session_security_state(new_session)
                                .unwrap()
                                .settled_mode(),
                            Some(SecurityMode::Encrypted)
                        );
                        resumed += 1;
                    }
                }
            }
            assert_eq!(resumed, 2, "lost old ACK prevented safe resume");
        }));
        stop.store(true, Ordering::Release);
        if let Err(error) = result {
            std::panic::resume_unwind(error);
        }
    });
}
