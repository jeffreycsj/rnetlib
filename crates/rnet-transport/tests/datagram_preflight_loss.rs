//! Real UDP relay faults exercise KCP preflight before Noise authentication.
use rnet_core::{EventType, Transport};
use rnet_security::Keypair;
use rnet_transport::{
    ClientConfig, ClientSecurity, NetworkRuntime, RuntimeConfig, SecurityMode, ServerConfig,
};
use std::net::{SocketAddr, UdpSocket};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
enum Fault {
    Hello,
    Challenge,
    CookieHello,
    ForgedConversation,
}
struct Proxy {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Proxy {
    fn start(server: SocketAddr, fault: Fault) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(10)))
            .unwrap();
        let address = socket.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut client = None;
            let mut injected = false;
            let mut buffer = [0u8; 65536];
            while !shutdown.load(Ordering::Relaxed) {
                let (n, from) = match socket.recv_from(&mut buffer) {
                    Ok(value) => value,
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        continue
                    }
                    Err(e) => panic!("relay receive: {e}"),
                };
                let target = if from == server {
                    match client {
                        Some(c) => c,
                        None => continue,
                    }
                } else {
                    client = Some(from);
                    server
                };
                let preflight = n >= 9 && &buffer[..4] == b"RNK2";
                if !injected && preflight {
                    let discard = match fault {
                        Fault::Hello => from != server && n == 9 && buffer[4] == 1,
                        Fault::Challenge => from == server && buffer[4] == 2,
                        Fault::CookieHello => from != server && n > 9 && buffer[4] == 1,
                        Fault::ForgedConversation => false,
                    };
                    if discard {
                        injected = true;
                        continue;
                    }
                    if matches!(fault, Fault::ForgedConversation)
                        && from != server
                        && buffer[4] == 1
                    {
                        let mut fake = vec![0u8; 49];
                        fake[..9].copy_from_slice(&buffer[..9]);
                        fake[4] = 2;
                        let conv = u32::from_be_bytes(fake[5..9].try_into().unwrap());
                        fake[5..9].copy_from_slice(&conv.wrapping_add(1).max(1).to_be_bytes());
                        socket.send_to(&fake, from).unwrap();
                        injected = true;
                    }
                }
                socket.send_to(&buffer[..n], target).unwrap();
            }
            assert!(injected, "fault was not exercised");
        });
        Self {
            address,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}
fn exercise(fault: Fault) {
    let key = Keypair::generate().unwrap();
    let config = RuntimeConfig {
        handshake_timeout: Duration::from_secs(2),
        ..RuntimeConfig::production()
    };
    let runtime = NetworkRuntime::new_with_client_security(
        config,
        Some(ClientSecurity::pinned(
            Keypair::generate().unwrap(),
            key.public.clone(),
        )),
    )
    .unwrap();
    let listener = runtime
        .listen(ServerConfig {
            transport: Transport::Kcp,
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            local_key: key,
            initial_security: SecurityMode::Encrypted,
        })
        .unwrap();
    let proxy = Proxy::start(runtime.endpoint_local_addr(listener).unwrap(), fault);
    let endpoint = runtime
        .connect(ClientConfig {
            transport: Transport::Kcp,
            bind_addr: None,
            remote_addr: proxy.address,
            join_payload: Vec::new(),
        })
        .unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    let mut ready = false;
    while Instant::now() < until && !ready {
        for e in runtime.poll_events(32, Duration::from_millis(10)) {
            if e.event_type == EventType::AuthRequest {
                runtime.auth_decide(e.session, true).unwrap();
            }
            if e.event_type == EventType::SessionOpened && e.endpoint == endpoint {
                ready = true;
            }
            assert!(
                !matches!(
                    e.event_type,
                    EventType::JoinFailed | EventType::EndpointError
                ),
                "{fault:?}: {e:?}"
            );
        }
    }
    assert!(ready, "{fault:?}: preflight never recovered");
    runtime.stop(Duration::ZERO).unwrap();
}
#[test]
fn lost_initial_kcp_hello_is_retried() {
    exercise(Fault::Hello)
}
#[test]
fn lost_kcp_challenge_is_recovered() {
    exercise(Fault::Challenge)
}
#[test]
fn lost_cookie_bearing_hello_is_retried_until_server_kcp_response() {
    exercise(Fault::CookieHello)
}
#[test]
fn forged_conversation_cannot_replace_client_preflight_challenge() {
    exercise(Fault::ForgedConversation)
}
