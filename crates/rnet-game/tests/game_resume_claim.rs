//! A claimed ticket reserves one takeover while authorization/READY are pending.
use rnet_core::{ErrorCode, Handle, Transport};
use rnet_game::{
    GameClientConfig, GameEvent, GameProtocol, GameRuntime, GameRuntimeConfig, GameServerConfig,
};
use rnet_security::Keypair;
use rnet_transport::ClientSecurity;
use std::time::{Duration, Instant};

fn wait(runtime: &GameRuntime, mut accept: impl FnMut(GameEvent) -> Option<Handle>) -> Handle {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        for event in runtime.poll(32, Duration::from_millis(5)) {
            if let Some(value) = accept(event) {
                return value;
            }
        }
    }
    panic!("expected game event did not arrive");
}

#[test]
fn consumed_ticket_blocks_reissue_until_failed_candidate_is_cleaned_up() {
    for transport in [Transport::Tcp, Transport::Udp, Transport::Kcp] {
        let key = Keypair::generate().unwrap();
        let runtime = GameRuntime::new_with_client_security(
            GameRuntimeConfig::production(),
            ClientSecurity::pinned(Keypair::generate().unwrap(), key.public.clone()),
        )
        .unwrap();
        let protocol = GameProtocol::new(71, 1, 2);
        let listener = runtime
            .listen(GameServerConfig {
                transport,
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                local_key: key,
                initial_encryption: true,
                protocol,
            })
            .unwrap();
        let config = || GameClientConfig {
            transport,
            bind_addr: None,
            remote_addr: runtime.endpoint_local_addr(listener).unwrap(),
            join_ticket: vec![],
            protocol,
        };
        let client = runtime.connect(config()).unwrap();
        let (mut old_server, mut old_client) = (0, 0);
        wait(&runtime, |event| {
            match event {
                GameEvent::AuthRequest { session, .. } => {
                    runtime.auth_decide(session, true).unwrap()
                }
                GameEvent::SessionReady { endpoint, session } if endpoint == listener => {
                    old_server = session
                }
                GameEvent::SessionReady { endpoint, session } if endpoint == client => {
                    old_client = session
                }
                _ => {}
            }
            (old_server != 0 && old_client != 0).then_some(old_server)
        });
        runtime
            .issue_resume_ticket(old_server, b"identity")
            .unwrap();
        let mut ticket = None;
        wait(&runtime, |event| {
            if let GameEvent::ResumeTicket { ticket: value, .. } = event {
                ticket = Some(value);
                Some(1)
            } else {
                None
            }
        });
        runtime
            .connect_resume(config(), old_client, &ticket.unwrap())
            .unwrap();
        let candidate = wait(&runtime, |event| {
            if let GameEvent::ResumeRequest { session, .. } = event {
                Some(session)
            } else {
                None
            }
        });
        let reissue = runtime.issue_resume_ticket(old_server, b"identity");
        assert!(
            matches!(reissue, Err(ref error) if error.code() == ErrorCode::WouldBlock),
            "another ticket can authorize a concurrent takeover: {reissue:?}"
        );
        runtime.auth_decide(candidate, false).unwrap();
        wait(&runtime, |event| {
            if let GameEvent::SessionClosed { session, .. } = event {
                (session == candidate).then_some(session)
            } else {
                None
            }
        });
        runtime
            .issue_resume_ticket(old_server, b"identity")
            .expect("failed candidate must release its claim");
        runtime.send(old_client, b"still alive").unwrap();
        wait(&runtime, |event| {
            if let GameEvent::Message(message) = event {
                (message.session == old_server && message.payload.as_ref() == b"still alive")
                    .then_some(message.session)
            } else {
                None
            }
        });
    }
}
