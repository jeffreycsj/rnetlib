use rnet_core::Transport;
use rnet_game::{
    GameClientConfig, GameEvent, GameProtocol, GameRuntime, GameRuntimeConfig, GameServerConfig,
};
use rnet_security::Keypair;
use rnet_transport::ClientSecurity;
use std::{
    io::ErrorKind,
    net::UdpSocket,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

#[test]
fn udp_retries_single_probe_and_ack_loss_but_continuous_business_cannot_hide_lost_control() {
    for (drop_reply, permanent) in [(false, false), (true, false), (true, true)] {
        let key = Keypair::generate().unwrap();
        let server = GameRuntime::new(
            GameRuntimeConfig::production()
                .allow_plaintext_business_data(true)
                .with_heartbeat(Duration::from_millis(100), Duration::from_secs(3)),
        )
        .unwrap();
        let client = GameRuntime::new_with_client_security(
            GameRuntimeConfig::production()
                .with_heartbeat(Duration::from_millis(20), Duration::from_millis(250)),
            ClientSecurity::pinned(Keypair::generate().unwrap(), key.public.clone()),
        )
        .unwrap();
        let protocol = GameProtocol::new(73, 1, 1);
        let listener = server
            .listen(GameServerConfig {
                transport: Transport::Udp,
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                local_key: key,
                initial_encryption: false,
                protocol,
            })
            .unwrap();
        let address = server.endpoint_local_addr(listener).unwrap();
        let proxy = UdpSocket::bind("127.0.0.1:0").unwrap();
        proxy
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let remote = proxy.local_addr().unwrap();
        let armed = AtomicBool::new(false);
        let stop = AtomicBool::new(false);
        let dropped = AtomicUsize::new(0);
        thread::scope(|scope| {
            let (armed, stop, dropped) = (&armed, &stop, &dropped);
            scope.spawn(move || {
                let mut peer = None;
                let mut bytes = [0u8; 65535];
                while !stop.load(Ordering::Acquire) {
                    let (len, source) = match proxy.recv_from(&mut bytes) {
                        Ok(p) => p,
                        Err(e)
                            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                        {
                            continue
                        }
                        Err(e) => panic!("{e}"),
                    };
                    let from_server = source == address;
                    let target = if from_server {
                        if let Some(peer) = peer {
                            peer
                        } else {
                            continue;
                        }
                    } else {
                        peer = Some(source);
                        address
                    };
                    // Business is PlainData, while clock/heartbeat controls remain Protected.
                    if from_server == drop_reply
                        && len > 6
                        && bytes[6] == 4
                        && armed.load(Ordering::Acquire)
                    {
                        dropped.fetch_add(1, Ordering::Release);
                        if !permanent {
                            armed.store(false, Ordering::Release);
                        }
                        continue;
                    }
                    proxy.send_to(&bytes[..len], target).unwrap();
                }
            });
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                client
                    .connect(GameClientConfig {
                        transport: Transport::Udp,
                        bind_addr: None,
                        remote_addr: remote,
                        join_ticket: Vec::new(),
                        protocol,
                    })
                    .unwrap();
                let (mut ss, mut cs) = (0, 0);
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline {
                    for e in server.poll(32, Duration::from_millis(1)) {
                        match e {
                            GameEvent::AuthRequest { session, .. } => {
                                server.auth_decide(session, true).unwrap()
                            }
                            GameEvent::SessionReady { session, .. } => ss = session,
                            _ => {}
                        }
                    }
                    for e in client.poll(32, Duration::from_millis(1)) {
                        if let GameEvent::SessionReady { session, .. } = e {
                            cs = session;
                        }
                    }
                    if ss != 0
                        && cs != 0
                        && client
                            .clock_sync_snapshot(cs)
                            .unwrap()
                            .is_some_and(|s| s.samples > 0)
                    {
                        break;
                    }
                }
                assert_ne!(ss, 0);
                assert_ne!(cs, 0);
                assert!(
                    client
                        .clock_sync_snapshot(cs)
                        .unwrap()
                        .is_some_and(|s| s.samples > 0),
                    "clock probe not settled before heartbeat fault"
                );
                armed.store(true, Ordering::Release);
                let start = Instant::now();
                let mut closed = false;
                let mut messages = 0;
                while start.elapsed() < Duration::from_millis(800) && !closed {
                    let _ = server.send(ss, b"business continues");
                    for e in server.poll(32, Duration::from_millis(1)) {
                        if let GameEvent::SessionClosed { .. } = e {
                            panic!("healthy server closed");
                        }
                    }
                    for e in client.poll(32, Duration::from_millis(1)) {
                        match e {
                            GameEvent::SessionClosed { .. } => closed = true,
                            GameEvent::Message { .. } => messages += 1,
                            _ => {}
                        }
                    }
                }
                assert!(dropped.load(Ordering::Acquire) > 0);
                assert!(messages > 0);
                assert_eq!(closed,permanent,"single loss must recover, persistent missed ACKs must expire despite business traffic");
                if !permanent {
                    assert!(client.network_quality(cs).unwrap().unwrap().samples > 3);
                }
            }));
            stop.store(true, Ordering::Release);
            if let Err(e) = result {
                std::panic::resume_unwind(e);
            }
        });
    }
}
