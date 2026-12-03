//! Socket preparation runs without locks needed by the active game poller.
use crate::range_state::ClientPending;
use crate::{GameClientConfig, GameHostClientConfig, GameProtocol, GameRuntime};
use rnet_core::{ErrorCode, Handle, Result, RnetError, Transport};
use rnet_transport::{ClientConfig, HostClientConfig, PreparedEndpoint};
use zeroize::Zeroizing;

impl GameRuntime {
    pub(crate) fn connect_prepared(
        &self,
        config: GameClientConfig,
        payload: Vec<u8>,
        old: Option<Handle>,
        nonce: [u8; 16],
    ) -> Result<Handle> {
        let _ticket = Zeroizing::new(config.join_ticket);
        self.register_connection(
            || {
                self.network.prepare_connect(ClientConfig {
                    transport: config.transport,
                    bind_addr: config.bind_addr,
                    remote_addr: config.remote_addr,
                    join_payload: payload,
                })
            },
            config.transport,
            config.protocol,
            old,
            nonce,
        )
    }
    pub(crate) fn connect_host_prepared(
        &self,
        config: GameHostClientConfig,
        payload: Vec<u8>,
        old: Option<Handle>,
        nonce: [u8; 16],
    ) -> Result<Handle> {
        let _ticket = Zeroizing::new(config.join_ticket);
        self.register_connection(
            || {
                self.network.prepare_connect_host(HostClientConfig {
                    bind_addr: config.bind_addr,
                    transport: config.transport,
                    host: config.host,
                    port: config.port,
                    join_payload: payload,
                })
            },
            config.transport,
            config.protocol,
            old,
            nonce,
        )
    }
    fn register_connection<'a>(
        &'a self,
        prepare: impl FnOnce() -> Result<PreparedEndpoint<'a>>,
        transport: Transport,
        protocol: GameProtocol,
        old: Option<Handle>,
        nonce: [u8; 16],
    ) -> Result<Handle> {
        let prepared = prepare()?;
        let _registration = self
            .endpoint_registration
            .lock()
            .expect("endpoint registration poisoned");
        if self.admission.is_stopping() {
            return Err(RnetError::new(
                ErrorCode::InvalidState,
                "game runtime stopped during connection setup",
            ));
        }
        // Auth/session conversion and endpoint cleanup take this same lock. No worker
        // event can be interpreted against missing game state after the gate opens.
        let endpoint = prepared.start()?;
        self.endpoint_transports
            .lock()
            .expect("game endpoint table poisoned")
            .insert(endpoint, transport);
        self.range
            .lock()
            .expect("range state poisoned")
            .client_endpoints
            .insert(endpoint, ClientPending { protocol, nonce });
        if let Some(old) = old {
            self.resume
                .lock()
                .expect("resume state poisoned")
                .client_endpoints
                .insert(endpoint, old);
        }
        Ok(endpoint)
    }
}

#[cfg(test)]
mod tests {
    use crate::{GameProtocol, GameRuntime, GameRuntimeConfig};
    use rnet_core::{ErrorCode, RnetError, Transport};
    use std::sync::mpsc;
    use std::time::Duration;
    #[test]
    fn blocked_connection_preparation_does_not_block_game_poll() {
        let runtime = GameRuntime::new(GameRuntimeConfig::production()).unwrap();
        runtime.poll(32, Duration::ZERO);
        let (entered, waiting) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let runtime = &runtime;
        std::thread::scope(|scope| {
            let join = scope.spawn(move || {
                runtime.register_connection(
                    || {
                        entered.send(()).unwrap();
                        gate.recv().unwrap();
                        Err(RnetError::new(
                            ErrorCode::Timeout,
                            "controlled slow socket setup",
                        ))
                    },
                    Transport::Tcp,
                    GameProtocol::new(1, 1, 1),
                    None,
                    [1; 16],
                )
            });
            waiting.recv_timeout(Duration::from_secs(1)).unwrap();
            let (done, polled) = mpsc::channel();
            scope.spawn(move || {
                runtime.poll(1, Duration::ZERO);
                let _ = done.send(());
            });
            let outcome = polled.recv_timeout(Duration::from_millis(250));
            release.send(()).unwrap();
            assert!(
                outcome.is_ok(),
                "slow connection held a lock needed by poll"
            );
            assert_eq!(join.join().unwrap().unwrap_err().code(), ErrorCode::Timeout);
        });
    }
}
