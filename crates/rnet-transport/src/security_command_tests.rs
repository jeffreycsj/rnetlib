//! Driver regressions: hold a real security barrier open while another command is admitted.

use crate::adaptive_tcp::{decrypt_protected, read_wire, write_protected};
use crate::state::{SecurityCommand, SessionTarget};
use crate::tcp_io::TcpIo;
use crate::{NetworkRuntime, RuntimeConfig, SecurityChange, SecurityMode};
use rnet_core::{ErrorCode, EventType};
use rnet_protocol::control::{
    decode_control, encode_control, Control, ControlKind, ProtectedKind, Record, RecordKind,
};
use rnet_security::transition::{Effect, Role, SecurityController};
use rnet_security::{InitiatorHandshake, Keypair, ResponderHandshake, SecureTransport};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

fn handshakes() -> (InitiatorHandshake, ResponderHandshake) {
    let client_key = Keypair::generate().unwrap();
    let server_key = Keypair::generate().unwrap();
    let mut client = InitiatorHandshake::new(&client_key.private, &server_key.public).unwrap();
    let mut server = ResponderHandshake::new(&server_key.private).unwrap();
    server.read_first(&client.write_first().unwrap()).unwrap();
    client
        .read_response(&server.write_response().unwrap())
        .unwrap();
    (client, server)
}

async fn read(stream: &mut TcpIo) -> Record {
    tokio::time::timeout(Duration::from_secs(2), read_wire(stream, 4096))
        .await
        .expect("security response timed out")
        .unwrap()
}

async fn reply(
    stream: &mut TcpIo,
    transport: &mut SecureTransport,
    controller: &mut SecurityController,
    record: Record,
) {
    let message = decrypt_protected(transport, &record, 4096).unwrap();
    assert_eq!(message.kind, ProtectedKind::Control);
    let transition = controller
        .handle(decode_control(&message.payload).unwrap())
        .unwrap();
    if transition.before_response == Effect::Rekey {
        transport.rekey_incoming();
        transport.rekey_outgoing();
    }
    write_protected(
        stream,
        transport,
        record.epoch,
        ProtectedKind::Control,
        &encode_control(transition.response.unwrap()),
        64,
    )
    .await
    .unwrap();
    if transition.after_response == Effect::Rekey {
        transport.rekey_incoming();
        transport.rekey_outgoing();
    }
}

#[derive(Clone, Copy, Debug)]
enum First {
    Rekey,
    Switch,
    Automatic,
}

fn tcp_queued_command(first: First, complete: bool) {
    let mut config = RuntimeConfig {
        worker_threads: 1,
        ..RuntimeConfig::production()
    };
    config.security_policy.allow_plaintext_business_data = true;
    config.security_policy.rekey_after = None;
    config.security_policy.rekey_after_bytes = matches!(first, First::Automatic).then_some(1);
    if !complete {
        config.handshake_timeout = Duration::from_secs(1);
    }
    let runtime = NetworkRuntime::new(config).unwrap();
    runtime.runtime.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        peer.set_nodelay(true).unwrap();
        let mut peer = TcpIo {
            socket: peer,
            closed: Arc::new(tokio::sync::Notify::new()),
            write_timeout: Duration::from_secs(2),
        };
        let (server_socket, _) = listener.accept().await.unwrap();
        server_socket.set_nodelay(true).unwrap();
        let (client, server) = handshakes();
        let (finish, mut peer_crypto) = client.finish(&[]).unwrap();
        let (_, _, server_crypto) = server.finish(&finish).unwrap();
        let (out_tx, out_rx) = crate::outbound_queue::channel(4);
        let (commands, commands_rx) = mpsc::channel(1);
        let session = runtime.insert_session(77, SessionTarget::Tcp(out_tx));
        runtime
            .shared
            .sessions
            .lock()
            .unwrap()
            .get_mut(session)
            .unwrap()
            .security_commands = Some(commands.clone());
        let task = runtime
            .runtime
            .spawn(crate::adaptive_tcp_session::run_adaptive_session(
                Arc::clone(&runtime.shared),
                77,
                session,
                TcpIo::new(server_socket, &runtime.shared, session).unwrap(),
                out_rx,
                Some(commands_rx),
                server_crypto,
                SecurityController::new(Role::Server, SecurityMode::Encrypted, 1),
            ));
        match first {
            First::Rekey => runtime.rekey_session(session).unwrap(),
            First::Switch => runtime
                .set_security_mode(session, SecurityMode::Plaintext)
                .unwrap(),
            First::Automatic => {
                runtime.send(session, b"trigger auto rekey").unwrap();
                let record = read(&mut peer).await;
                assert_eq!(
                    decrypt_protected(&mut peer_crypto, &record, 4096)
                        .unwrap()
                        .kind,
                    ProtectedKind::Data
                );
            }
        }
        let proposal = read(&mut peer).await;
        // Seeing the proposal proves the first command was consumed. Deliberately withhold
        // its authenticated reply: a queued second command must not disappear in this interval.
        if matches!(first, First::Switch) {
            runtime.rekey_session(session).unwrap();
        } else {
            runtime
                .set_security_mode(session, SecurityMode::Plaintext)
                .unwrap();
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), commands.reserve())
                .await
                .is_err(),
            "driver consumed the next command before the current barrier completed"
        );
        assert_eq!(
            runtime.rekey_session(session).unwrap_err().code(),
            ErrorCode::WouldBlock
        );

        if !complete {
            tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .expect("queued command must not suppress the barrier deadline")
                .unwrap();
            assert!(commands.is_closed());
            assert!(!crate::state::session_active(&runtime.shared, session));
            let events = runtime.poll_events(16, Duration::ZERO);
            let closed: Vec<_> = events
                .iter()
                .filter(|event| event.event_type == EventType::SessionClosed)
                .collect();
            assert_eq!(closed.len(), 1);
            assert_eq!(closed[0].session, session);
            assert_eq!(closed[0].status, ErrorCode::Timeout);
            assert!(!events
                .iter()
                .any(|event| event.event_type == EventType::SecurityChanged));
            return;
        }

        let mut controller = SecurityController::new(Role::Client, SecurityMode::Encrypted, 1);
        reply(&mut peer, &mut peer_crypto, &mut controller, proposal).await;
        let commit = read(&mut peer).await;
        reply(&mut peer, &mut peer_crypto, &mut controller, commit).await;
        let next = read(&mut peer).await;
        reply(&mut peer, &mut peer_crypto, &mut controller, next).await;
        let commit = read(&mut peer).await;
        reply(&mut peer, &mut peer_crypto, &mut controller, commit).await;
        assert_eq!(controller.epoch(), 3);
        assert_eq!(controller.mode(), SecurityMode::Plaintext);
        // Peer ACK submission is not local commitment: wait for the sender's barrier.
        // Admission before it completes conservatively preserves encryption.
        tokio::time::timeout(Duration::from_secs(1), async {
            while runtime
                .session_security_state(session)
                .unwrap()
                .settled_mode()
                != Some(SecurityMode::Plaintext)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("server did not commit the mode barrier");
        runtime.send(session, b"after both barriers").unwrap();
        let data = read(&mut peer).await;
        assert_eq!(data.kind, RecordKind::PlainData);
        assert_eq!(
            rnet_protocol::decode_datagram(&data.payload, 4096)
                .unwrap()
                .body
                .as_ref(),
            b"after both barriers"
        );
        let epochs: Vec<_> = runtime
            .poll_events(16, Duration::ZERO)
            .iter()
            .filter(|event| event.event_type == EventType::SecurityChanged)
            .map(|event| SecurityChange::from_event(event).unwrap().epoch)
            .collect();
        assert_eq!(
            epochs,
            [2, 3],
            "each local barrier must publish exactly once in order"
        );
        runtime
            .close_session(session, ErrorCode::Cancelled)
            .unwrap();
        task.abort();
        let _ = task.await;
    });
}

#[test]
fn tcp_retains_mode_request_during_rekey() {
    tcp_queued_command(First::Rekey, true);
}

#[test]
fn tcp_retains_rekey_request_during_mode_switch() {
    tcp_queued_command(First::Switch, true);
}

#[test]
fn tcp_retains_mode_request_during_automatic_rekey() {
    tcp_queued_command(First::Automatic, true);
}

#[test]
fn tcp_barrier_timeout_cancels_pending_commands_without_success_events() {
    tcp_queued_command(First::Rekey, false);
}

#[test]
fn datagram_retains_commands_during_manual_and_automatic_barriers() {
    use crate::adaptive_datagram_maintenance::drive_server;
    use crate::adaptive_peer::Peer;
    use crate::adaptive_wire::DatagramWire;
    use crate::auto_rekey::AutoRekey;
    use rnet_core::Transport;
    use std::collections::HashMap;
    use std::time::Instant;
    use tokio::net::UdpSocket;

    for kind in [Transport::Udp, Transport::Kcp] {
        for first in [First::Rekey, First::Switch, First::Automatic] {
            let mut config = RuntimeConfig {
                worker_threads: 1,
                ..RuntimeConfig::production()
            };
            config.security_policy.allow_plaintext_business_data = true;
            let runtime = NetworkRuntime::new(config).unwrap();
            runtime.runtime.block_on(async {
                let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
                let peer_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
                let peer = peer_socket.local_addr().unwrap();
                let (client, server) = handshakes();
                let (finish, _) = client.finish_datagram(&[]).unwrap();
                let (_, _, crypto) = server.finish_datagram(&finish).unwrap();
                let (tx, rx) = mpsc::channel(1);
                let mut peers = HashMap::from([(
                    peer,
                    Peer::Established {
                        session: 1,
                        transport: crypto,
                        controller: SecurityController::new(
                            Role::Server,
                            SecurityMode::Encrypted,
                            1,
                        ),
                        commands: Some(rx),
                        last_activity: Instant::now(),
                        transition_deadline: None,
                    },
                )]);
                let mut wire = DatagramWire::new(kind, 1200, 4);
                wire.authorize_peer(peer, 17).unwrap();
                let mut timer = AutoRekey::new(None, Some(1), Instant::now());
                match first {
                    First::Automatic => timer.record_encrypted_bytes(1),
                    First::Rekey => tx.try_send(SecurityCommand::Rekey).unwrap(),
                    First::Switch => tx
                        .try_send(SecurityCommand::SetMode(SecurityMode::Plaintext))
                        .unwrap(),
                }
                let mut timers = HashMap::from([(peer, timer)]);
                let mut scratch = Vec::new();
                drive_server(
                    &runtime.shared,
                    77,
                    &socket,
                    &mut wire,
                    &mut peers,
                    &mut scratch,
                    &mut timers,
                )
                .await;
                let next = if matches!(first, First::Switch) {
                    SecurityCommand::Rekey
                } else {
                    SecurityCommand::SetMode(SecurityMode::Plaintext)
                };
                tx.try_send(next).unwrap();
                for _ in 0..3 {
                    drive_server(
                        &runtime.shared,
                        77,
                        &socket,
                        &mut wire,
                        &mut peers,
                        &mut scratch,
                        &mut timers,
                    )
                    .await;
                    assert_eq!(
                        tx.capacity(),
                        0,
                        "{kind:?}, first={first:?}: queued command lost"
                    );
                }
                // Complete the first controller barrier deterministically. Existing loopback
                // tests cover the datagram cipher/wire exchange; here the driver queue is at issue.
                let Peer::Established {
                    controller,
                    transport,
                    transition_deadline,
                    ..
                } = peers.get_mut(&peer).unwrap()
                else {
                    panic!("peer disappeared")
                };
                let rekey = [ControlKind::RekeyReady, ControlKind::RekeyAck];
                let switch = [ControlKind::SwitchReady, ControlKind::SwitchAck];
                let (initial, next) = if matches!(first, First::Switch) {
                    (switch, rekey)
                } else {
                    (rekey, switch)
                };
                for op in initial {
                    let step = controller.handle(Control::barrier(op, 2)).unwrap();
                    crate::adaptive_codec::apply(transport, step.before_response);
                    crate::adaptive_codec::apply(transport, step.after_response);
                }
                *transition_deadline = None;
                drive_server(
                    &runtime.shared,
                    77,
                    &socket,
                    &mut wire,
                    &mut peers,
                    &mut scratch,
                    &mut timers,
                )
                .await;
                assert_eq!(tx.capacity(), 1, "next command was never executed");
                let Peer::Established { controller, .. } = peers.get_mut(&peer).unwrap() else {
                    panic!("peer disappeared")
                };
                for op in next {
                    controller.handle(Control::barrier(op, 3)).unwrap();
                }
                assert_eq!(controller.mode(), SecurityMode::Plaintext);
                assert_eq!(controller.epoch(), 3);
            });
        }
    }
}

#[test]
fn slow_tcp_receiver_expires_a_blocked_record_and_releases_queued_bytes() {
    blocked_tcp_record(false);
}

#[test]
fn explicit_close_cancels_a_blocked_tcp_record_before_its_write_timeout() {
    blocked_tcp_record(true);
}

fn blocked_tcp_record(close_requested: bool) {
    let runtime = NetworkRuntime::new(RuntimeConfig {
        worker_threads: 1,
        tcp_write_timeout: if close_requested {
            Duration::from_secs(10)
        } else {
            Duration::from_millis(40)
        },
        tcp_idle_timeout: Duration::from_secs(2),
        ..RuntimeConfig::production()
    })
    .unwrap();
    runtime.runtime.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        socket2::SockRef::from(&peer)
            .set_recv_buffer_size(1024)
            .unwrap();
        let (server_socket, _) = listener.accept().await.unwrap();
        socket2::SockRef::from(&server_socket)
            .set_send_buffer_size(1024)
            .unwrap();
        let (client, server) = handshakes();
        let (finish, _peer_crypto) = client.finish(&[]).unwrap();
        let (_, _, server_crypto) = server.finish(&finish).unwrap();
        let (out_tx, out_rx) = crate::outbound_queue::channel(256);
        let session = runtime.insert_session(77, SessionTarget::Tcp(out_tx));
        let task = runtime
            .runtime
            .spawn(crate::adaptive_tcp_session::run_adaptive_session(
                Arc::clone(&runtime.shared),
                77,
                session,
                TcpIo::new(server_socket, &runtime.shared, session).unwrap(),
                out_rx,
                None,
                server_crypto,
                SecurityController::new(Role::Client, SecurityMode::Encrypted, 1),
            ));
        let payload = vec![1; 60_000];
        let mut admitted = 0;
        for _ in 0..256 {
            match runtime.send(session, &payload) {
                Ok(()) => admitted += 1,
                Err(error) => {
                    assert_eq!(error.code(), ErrorCode::WouldBlock);
                    break;
                }
            }
        }
        assert!(admitted > 8, "fixture must exceed the kernel send window");
        if close_requested {
            tokio::time::sleep(Duration::from_millis(10)).await;
            assert!(
                runtime.metrics_snapshot().queued_send_bytes > 0,
                "fixture must still be backpressured"
            );
            runtime
                .close_session(session, ErrorCode::Cancelled)
                .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("TCP write never timed out")
            .unwrap();
        let events = runtime.poll_events(64, Duration::ZERO);
        let close = events
            .iter()
            .find(|e| e.event_type == EventType::SessionClosed)
            .expect("close");
        if close_requested {
            assert_eq!(close.status, ErrorCode::Cancelled);
        } else {
            assert_eq!(close.status, ErrorCode::Timeout);
            assert!(String::from_utf8_lossy(&close.data).contains("phase=tcp_write"));
        }
        assert_eq!(runtime.metrics_snapshot().queued_send_bytes, 0);
        drop(peer);
    });
    runtime.stop(Duration::ZERO).unwrap();
}

#[test]
fn tcp_partial_record_drips_do_not_extend_idle_deadline() {
    let runtime = NetworkRuntime::new(RuntimeConfig {
        worker_threads: 1,
        tcp_idle_timeout: Duration::from_millis(60),
        ..RuntimeConfig::production()
    })
    .unwrap();
    runtime.runtime.block_on(async {
        use tokio::io::AsyncWriteExt;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (socket, _) = listener.accept().await.unwrap();
        let (client, server) = handshakes();
        let (finish, _) = client.finish(&[]).unwrap();
        let (_, _, crypto) = server.finish(&finish).unwrap();
        let (tx, rx) = crate::outbound_queue::channel(8);
        let session = runtime.insert_session(77, SessionTarget::Tcp(tx));
        let task = runtime
            .runtime
            .spawn(crate::adaptive_tcp_session::run_adaptive_session(
                Arc::clone(&runtime.shared),
                77,
                session,
                TcpIo::new(socket, &runtime.shared, session).unwrap(),
                rx,
                None,
                crypto,
                SecurityController::new(Role::Client, SecurityMode::Encrypted, 1),
            ));
        // A valid length prefix with an incomplete body must not refresh liveness.
        peer.write_all(&1000u32.to_be_bytes()).await.unwrap();
        let drips = runtime.runtime.spawn(async move {
            for _ in 0..20 {
                if peer.write_all(&[0]).await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        tokio::time::timeout(Duration::from_millis(180), task)
            .await
            .expect("partial record kept idle session alive")
            .unwrap();
        drips.abort();
        let _ = drips.await;
        let closed = runtime
            .poll_events(32, Duration::ZERO)
            .into_iter()
            .find(|e| e.event_type == EventType::SessionClosed)
            .expect("idle close event");
        assert_eq!(closed.status, ErrorCode::Timeout);
        assert!(String::from_utf8_lossy(&closed.data).contains("tcp_idle"));
    });
}
