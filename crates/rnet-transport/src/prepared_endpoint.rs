//! Two-phase client setup. DNS/socket waits must precede game registration locks.
use crate::{ClientConfig, NetworkRuntime};
use rnet_core::{ErrorCode, Handle, Lifecycle, Result, RnetError, Transport};
use tokio::sync::oneshot;

/// An endpoint with a connected/bound socket whose I/O task still waits on a gate.
/// Dropping without start cancels it and releases its endpoint/session reservations.
/// This internal facade bridge is not a ready game session.
#[doc(hidden)]
pub struct PreparedEndpoint<'a> {
    runtime: &'a NetworkRuntime,
    endpoint: Handle,
    gate: Option<oneshot::Sender<()>>,
    started: bool,
}
impl<'a> PreparedEndpoint<'a> {
    pub(crate) fn new(
        runtime: &'a NetworkRuntime,
        endpoint: Handle,
        gate: oneshot::Sender<()>,
    ) -> Self {
        Self {
            runtime,
            endpoint,
            gate: Some(gate),
            started: false,
        }
    }
    /// Publish the endpoint and release authentication workers. Call only after the
    /// owning facade has acquired its short registration lock. Stop/close may win.
    pub fn start(mut self) -> Result<Handle> {
        if self.runtime.shared.state.load() != Lifecycle::Running {
            return Err(RnetError::new(
                ErrorCode::InvalidState,
                "runtime stopped during connection setup",
            ));
        }
        self.runtime.endpoint_local_addr(self.endpoint)?;
        self.runtime.push_endpoint_opened(self.endpoint)?;
        self.gate
            .take()
            .expect("unused endpoint gate")
            .send(())
            .map_err(|_| {
                RnetError::new(ErrorCode::Cancelled, "endpoint task cancelled before start")
            })?;
        self.started = true;
        Ok(self.endpoint)
    }
}
impl Drop for PreparedEndpoint<'_> {
    fn drop(&mut self) {
        if !self.started {
            let _ = self.runtime.close_endpoint(self.endpoint);
        }
    }
}
impl NetworkRuntime {
    /// Prepare a numeric connection without publishing or starting protocol traffic.
    /// Blocking socket work happens here; `start` only performs bounded registration.
    #[doc(hidden)]
    pub fn prepare_connect(&self, config: ClientConfig) -> Result<PreparedEndpoint<'_>> {
        let config: crate::config::EndpointConfig = config.into();
        self.validate_endpoint(&config)?;
        match config.transport {
            Transport::Tcp => {
                let crate::config::EndpointSecurity::AdaptiveClient { join_payload } =
                    config.security.clone()
                else {
                    unreachable!("client config")
                };
                self.open_adaptive_tcp_client_with_timeout(
                    config,
                    join_payload,
                    self.shared.config.connect_timeout,
                )
            }
            Transport::Udp | Transport::Kcp => {
                let security = config.security.clone();
                self.open_adaptive_datagram_candidates(config, security, Vec::new())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ClientConfig, ClientSecurity, NetworkRuntime, RuntimeConfig, SecurityMode, ServerConfig,
    };
    use rnet_core::{EventType, Transport};
    use rnet_security::Keypair;
    use std::time::{Duration, Instant};

    #[test]
    fn prepared_clients_do_not_handshake_until_start_and_drop_reclaims_routes() {
        for transport in [Transport::Tcp, Transport::Udp, Transport::Kcp] {
            for start in [false, true] {
                let key = Keypair::generate().unwrap();
                let runtime = NetworkRuntime::new_with_client_security(
                    RuntimeConfig {
                        worker_threads: 1,
                        ..RuntimeConfig::production()
                    },
                    Some(ClientSecurity::pinned(
                        Keypair::generate().unwrap(),
                        key.public.clone(),
                    )),
                )
                .unwrap();
                let listener = runtime
                    .listen(ServerConfig {
                        transport,
                        bind_addr: "127.0.0.1:0".parse().unwrap(),
                        local_key: key,
                        initial_security: SecurityMode::Encrypted,
                    })
                    .unwrap();
                runtime.poll_events(32, Duration::ZERO);
                let prepared = runtime
                    .prepare_connect(ClientConfig {
                        transport,
                        bind_addr: None,
                        remote_addr: runtime.endpoint_local_addr(listener).unwrap(),
                        join_payload: vec![],
                    })
                    .unwrap();
                assert!(
                    runtime
                        .poll_events(32, Duration::from_millis(20))
                        .is_empty(),
                    "prepared endpoint leaked protocol events"
                );
                if start {
                    prepared.start().unwrap();
                    let limit = Instant::now() + Duration::from_secs(3);
                    let mut opened = 0;
                    while opened < 2 && Instant::now() < limit {
                        for event in runtime.poll_events(32, Duration::from_millis(5)) {
                            match event.event_type {
                                EventType::AuthRequest => {
                                    runtime.auth_decide(event.session, true).unwrap()
                                }
                                EventType::SessionOpened => opened += 1,
                                _ => {}
                            }
                        }
                    }
                    assert_eq!(opened, 2);
                } else {
                    drop(prepared);
                    // A TCP accept can exist server-side before the local prepared client
                    // starts. Its EOF cleanup is asynchronous, so wait for both route budgets.
                    let limit = Instant::now() + Duration::from_secs(3);
                    while runtime.metrics_snapshot().pending_handshakes != 0
                        && Instant::now() < limit
                    {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    assert_eq!(runtime.metrics_snapshot().pending_handshakes, 0);
                    assert_eq!(runtime.metrics_snapshot().current_endpoints, 1);
                    assert_eq!(runtime.metrics_snapshot().current_sessions, 0);
                    assert!(!runtime
                        .poll_events(32, Duration::ZERO)
                        .iter()
                        .any(|e| e.event_type == EventType::AuthRequest));
                }
                runtime.stop(Duration::ZERO).unwrap();
            }
        }
    }
}
