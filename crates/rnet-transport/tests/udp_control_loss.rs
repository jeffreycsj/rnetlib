use rnet_core::{EventType, Transport};
use rnet_protocol::control::{encode_record, Record, RecordKind};
use rnet_security::Keypair;
use rnet_transport::{
    ClientConfig, ClientSecurity, NetworkRuntime, RuntimeConfig, SecurityMode, ServerConfig,
};
use std::{
    io::ErrorKind,
    net::UdpSocket,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

#[test]
fn lost_udp_security_proposal_survives_business_and_ignored_outer_records() {
    for rekey in [false, true] {
        let key = Keypair::generate().unwrap();
        let mut config = RuntimeConfig::production();
        config.security_policy.allow_plaintext_business_data = true;
        let server = NetworkRuntime::new(config.clone()).unwrap();
        let client = NetworkRuntime::new_with_client_security(
            config,
            Some(ClientSecurity::pinned(
                Keypair::generate().unwrap(),
                key.public.clone(),
            )),
        )
        .unwrap();
        let listener = server
            .listen(ServerConfig {
                transport: Transport::Udp,
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                local_key: key,
                initial_security: SecurityMode::Encrypted,
            })
            .unwrap();
        let address = server.endpoint_local_addr(listener).unwrap();
        let proxy = UdpSocket::bind("127.0.0.1:0").unwrap();
        proxy
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        let armed = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicUsize::new(0));
        let injected = Arc::new(AtomicUsize::new(0));
        thread::scope(|scope| {
            let (armed, stop, dropped, injected) = (&armed, &stop, &dropped, &injected);
            scope.spawn(move || {
                let mut peer = None;
                let mut bytes = [0u8; 65535];
                let fake = encode_record(
                    &Record::new(RecordKind::Handshake, 99, b"unauthenticated stray"),
                    128,
                )
                .unwrap();
                while !stop.load(Ordering::Acquire) {
                    let (length, source) = match proxy.recv_from(&mut bytes) {
                        Ok(packet) => packet,
                        Err(e)
                            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                        {
                            continue
                        }
                        Err(e) => panic!("{e}"),
                    };
                    let target = if source == address {
                        if let Some(peer) = peer {
                            peer
                        } else {
                            continue;
                        }
                    } else {
                        peer = Some(source);
                        address
                    };
                    if source == address
                        && length > 6
                        && bytes[6] == RecordKind::Protected as u8
                        && armed.swap(false, Ordering::AcqRel)
                    {
                        dropped.fetch_add(1, Ordering::Release);
                        continue;
                    }
                    // A structurally valid but irrelevant unauthenticated record must not
                    // acknowledge a security proposal or replace its retry/response cache.
                    if dropped.load(Ordering::Acquire) > 0 && source != address {
                        proxy.send_to(&fake, address).unwrap();
                        injected.fetch_add(1, Ordering::Release);
                    }
                    proxy.send_to(&bytes[..length], target).unwrap();
                }
            });
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                client
                    .connect(ClientConfig {
                        transport: Transport::Udp,
                        bind_addr: None,
                        remote_addr: proxy_addr,
                        join_payload: Vec::new(),
                    })
                    .unwrap();
                let (mut ss, mut cs) = (0, 0);
                let deadline = Instant::now() + Duration::from_secs(3);
                while (ss == 0 || cs == 0) && Instant::now() < deadline {
                    for e in server.poll_events(32, Duration::from_millis(2)) {
                        if e.event_type == EventType::AuthRequest {
                            server.auth_decide(e.session, true).unwrap();
                        }
                        if e.event_type == EventType::SessionOpened {
                            ss = e.session;
                        }
                    }
                    for e in client.poll_events(32, Duration::from_millis(2)) {
                        if e.event_type == EventType::SessionOpened {
                            cs = e.session;
                        }
                    }
                }
                assert_ne!(ss, 0);
                assert_ne!(cs, 0);
                armed.store(true, Ordering::Release);
                if rekey {
                    server.rekey_session(ss).unwrap();
                } else {
                    server
                        .set_security_mode(ss, SecurityMode::Plaintext)
                        .unwrap();
                }
                let deadline = Instant::now() + Duration::from_secs(2);
                while dropped.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(1));
                }
                assert_eq!(dropped.load(Ordering::Acquire), 1);
                let mut changed = [false; 2];
                let mut received = 0;
                while changed != [true; 2] && Instant::now() < deadline {
                    // Continuous traffic arrives while the server awaits its lost proposal.
                    client.send(cs, b"in-flight application traffic").unwrap();
                    for (index, runtime) in [&server, &client].into_iter().enumerate() {
                        for e in runtime.poll_events(32, Duration::from_millis(2)) {
                            match e.event_type {
                                EventType::SecurityChanged => changed[index] = true,
                                EventType::Message => received += 1,
                                EventType::SessionClosed | EventType::JoinFailed => {
                                    panic!("control loss closed session: {e:?}")
                                }
                                _ => {}
                            }
                        }
                    }
                }
                assert_eq!(
                    changed, [true; 2],
                    "business/forged input cancelled security retransmission"
                );
                assert!(injected.load(Ordering::Acquire) > 0);
                assert!(received > 0);
                server.send(ss, b"after barrier").unwrap();
                let mut reply = false;
                while !reply && Instant::now() < deadline {
                    reply = client
                        .poll_events(32, Duration::from_millis(2))
                        .iter()
                        .any(|e| e.event_type == EventType::Message && e.data == b"after barrier");
                }
                assert!(reply);
            }));
            stop.store(true, Ordering::Release);
            if let Err(e) = result {
                std::panic::resume_unwind(e);
            }
        });
    }
}
