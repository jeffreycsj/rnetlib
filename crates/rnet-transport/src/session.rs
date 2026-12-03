use crate::runtime::NetworkRuntime;
use crate::state::Outbound;
use crate::state::OutboundKind;
use crate::state::SecurityCommand;
use crate::state::SessionTarget;
use bytes::Bytes;
use rnet_core::ErrorCode;
use rnet_core::Handle;
use rnet_core::Lifecycle;
use rnet_core::Result;
use rnet_core::RnetError;
use rnet_protocol::control::SecurityMode;
use rnet_protocol::encode_frame;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

/// Optional message metadata for request/response correlation.
///
/// Transport selection is fixed at endpoint creation. Most callers should use
/// [`NetworkRuntime::send`]; this type is only needed when a protocol requires a stable
/// correlation identifier across a request and its response.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SendOptions {
    /// Opaque application-chosen identifier copied to the peer's Message event; zero is default.
    /// No request tracking, uniqueness, response echoing or timeout is implemented by this field.
    pub correlation_id: u64,
}

impl NetworkRuntime {
    /// Checks size and ready-state without allocating or enqueuing a frame.
    /// Staging layers use the same Noise, UDP and KCP message ceilings as normal sends.
    /// `payload_len` excludes the transport header. Success reserves no capacity and can race
    /// close/backpressure; the later send may still fail. A pending handshake returns
    /// `HandshakeRequired`; stale handles and oversized bodies return their respective errors.
    pub fn validate_payload_len(&self, session: Handle, payload_len: usize) -> Result<()> {
        if self.shared.state.load() != Lifecycle::Running {
            return Err(RnetError::new(
                ErrorCode::InvalidState,
                "runtime is not accepting sends",
            ));
        }
        if payload_len > self.shared.config.max_body_len {
            return Err(RnetError::new(
                ErrorCode::MessageTooLarge,
                "payload exceeds configured body limit",
            ));
        }
        let sessions = self.shared.sessions.lock().expect("session table poisoned");
        let route = sessions
            .get(session)
            .ok_or_else(|| RnetError::new(ErrorCode::InvalidHandle, "invalid session"))?;
        if !route.established {
            return Err(RnetError::new(
                ErrorCode::HandshakeRequired,
                "session handshake has not completed",
            ));
        }
        let frame_len = payload_len
            .checked_add(rnet_protocol::HEADER_LEN)
            .ok_or_else(|| RnetError::new(ErrorCode::MessageTooLarge, "frame length overflow"))?;
        self.validate_frame_len(&route.target, frame_len)?;
        Ok(())
    }

    /// Bounds admitted bytes for either security mode so an asynchronous mode switch cannot
    /// turn an accepted message into an encoding failure. KCP's ceiling includes its outer
    /// record and explicit datagram nonce; UDP routes already subtract that wire overhead.
    fn validate_frame_len(&self, target: &SessionTarget, frame_len: usize) -> Result<()> {
        const NOISE_FRAME_MAX: usize = 65_535 - 16 - 5;
        let transport_max = match target {
            SessionTarget::Tcp(_) => NOISE_FRAME_MAX,
            SessionTarget::Udp { max_frame_len, .. } => *max_frame_len,
            SessionTarget::Kcp { .. } => self
                .shared
                .config
                .max_datagram_size
                .saturating_sub(24)
                .saturating_mul(127)
                .saturating_sub(crate::adaptive_codec::ENCRYPTED_UDP_WIRE_OVERHEAD),
        };
        if frame_len > transport_max.min(NOISE_FRAME_MAX) {
            return Err(RnetError::new(
                ErrorCode::MessageTooLarge,
                "message exceeds the transport's protected single-record limit",
            ));
        }
        Ok(())
    }

    /// Requests a server-led data security mode change for an established unified session.
    /// Only the server-side session owns this capability; clients follow automatically.
    /// Plaintext requires runtime policy opt-in and has no data integrity or confidentiality.
    /// Success queues the command, not its completion; `SecurityChanged` confirms a local barrier.
    /// A request admitted during an in-flight transition (including automatic rekey) stays in
    /// the bounded command queue until that barrier completes. Further requests can return
    /// `WouldBlock`; closing or failing the session cancels its pending commands.
    /// Requesting the already-active mode can be a no-op with no new event. Queue saturation
    /// returns `WouldBlock`; a client/noncontrolling session returns `InvalidState`.
    pub fn set_security_mode(&self, session: Handle, mode: SecurityMode) -> Result<()> {
        if mode == SecurityMode::Plaintext
            && !self
                .shared
                .config
                .security_policy
                .allow_plaintext_business_data
        {
            return Err(RnetError::new(
                ErrorCode::NotSupported,
                "plaintext business data is disabled by security policy",
            ));
        }
        self.send_security_command(session, SecurityCommand::SetMode(mode))
    }

    /// Requests a server-led Noise rekey without changing the data security mode.
    /// Uses the same command queue, server-only authority and asynchronous completion contract
    /// as [`Self::set_security_mode`]. Pending writes are coordinated by the security barrier.
    pub fn rekey_session(&self, session: Handle) -> Result<()> {
        self.send_security_command(session, SecurityCommand::Rekey)
    }

    fn send_security_command(&self, session: Handle, command: SecurityCommand) -> Result<()> {
        let sessions = self.shared.sessions.lock().expect("session table poisoned");
        let route = sessions
            .get(session)
            .ok_or_else(|| RnetError::new(ErrorCode::InvalidHandle, "invalid session"))?;
        let sender = route.security_commands.as_ref().ok_or_else(|| {
            RnetError::new(
                ErrorCode::InvalidState,
                "session is not controlled by an adaptive server",
            )
        })?;
        let mode_command = matches!(command, SecurityCommand::SetMode(_));
        // Account before publication; a fast worker may complete before try_send returns.
        if mode_command {
            route.security.queued();
        }
        sender.try_send(command).map_err(|error| {
            if mode_command {
                route.security.cancelled_command();
            }
            match error {
                mpsc::error::TrySendError::Full(_) => {
                    RnetError::new(ErrorCode::WouldBlock, "security transition already queued")
                }
                mpsc::error::TrySendError::Closed(_) => {
                    RnetError::new(ErrorCode::InvalidState, "session is closed")
                }
            }
        })
    }

    /// Consumes the one-shot authorization request for `session` on this runtime.
    /// `accept = true` permits transport setup to finish; wait for `SessionOpened` before sends.
    /// `false` rejects it. Stale handles return `InvalidHandle`; duplicate/expired decisions
    /// return `InvalidState`. A failed expired decision cannot be retried on the same request.
    pub fn auth_decide(&self, session: Handle, accept: bool) -> Result<()> {
        let sender = self
            .shared
            .sessions
            .lock()
            .expect("session table poisoned")
            .get_mut(session)
            .ok_or_else(|| RnetError::new(ErrorCode::InvalidHandle, "invalid session"))?
            .auth_decision
            .take()
            .ok_or_else(|| {
                RnetError::new(
                    ErrorCode::InvalidState,
                    "session is not awaiting authentication",
                )
            })?;
        sender
            .send(accept)
            .map_err(|_| RnetError::new(ErrorCode::InvalidState, "authentication request expired"))
    }

    /// Enqueues opaque application bytes on the session's fixed TCP, UDP, or KCP transport.
    /// Success means accepted by the local bounded queue, not delivered to the peer.
    /// An unfinished handshake, closed session, oversized payload, or full queue returns an error.
    /// `payload` may be empty and is copied before return; the caller retains its buffer.
    /// UDP must fit the configured datagram ceiling including framing/security overhead.
    /// TCP/KCP reliability does not guarantee delivery after a close or local queue rejection.
    /// All modes enforce the protected single-record ceiling (at most 65,494 body bytes);
    /// KCP's MTU/fragment limit or UDP's datagram limit can reduce this further.
    ///
    /// Business message types belong in the payload; typed and legacy sends are not supported.
    ///
    /// ```compile_fail,E0061
    /// # fn old_send(runtime: &rnet_transport::NetworkRuntime) {
    /// runtime.send(1, 7, b"payload").unwrap();
    /// # }
    /// ```
    ///
    /// ```compile_fail,E0061
    /// # fn old_options(runtime: &rnet_transport::NetworkRuntime) {
    /// runtime.send_with_options(1, 7, b"payload", Default::default()).unwrap();
    /// # }
    /// ```
    ///
    /// ```compile_fail,E0599
    /// # fn old_legacy(runtime: &rnet_transport::NetworkRuntime) {
    /// runtime.send_legacy(1, 7, 2, 99, b"payload").unwrap();
    /// # }
    /// ```
    ///
    /// ```compile_fail,E0599
    /// # fn old_alias(runtime: &rnet_transport::NetworkRuntime) {
    /// runtime.send_payload(1, b"payload").unwrap();
    /// # }
    /// ```
    ///
    /// ```compile_fail,E0599
    /// # fn old_options_alias(runtime: &rnet_transport::NetworkRuntime) {
    /// runtime.send_payload_with_options(1, b"payload", Default::default()).unwrap();
    /// # }
    /// ```
    pub fn send(&self, session: Handle, payload: &[u8]) -> Result<()> {
        self.send_with_options(session, payload, SendOptions::default())
    }

    /// Enqueues one application message with optional request/response correlation metadata.
    /// Shares [`Self::send`]'s ownership, size and error contracts. `options` only carries
    /// metadata; it does not change transport, priority, retry behavior or encryption.
    pub fn send_with_options(
        &self,
        session: Handle,
        payload: &[u8],
        options: SendOptions,
    ) -> Result<()> {
        self.send_with_protection(session, payload, options, false)
    }

    /// Internal staging handoff: true retains an earlier confidentiality requirement;
    /// false still follows the current transport policy and never forces plaintext.
    #[doc(hidden)]
    pub fn send_with_protection(
        &self,
        session: Handle,
        payload: &[u8],
        options: SendOptions,
        require_encryption: bool,
    ) -> Result<()> {
        if self.shared.state.load() != Lifecycle::Running {
            return Err(RnetError::new(
                ErrorCode::InvalidState,
                "runtime is not accepting sends",
            ));
        }
        self.validate_payload_len(session, payload.len())?;
        let frame = encode_frame(
            options.correlation_id,
            0,
            payload,
            self.shared.config.max_body_len,
        )?;
        let length = frame.len();
        self.enqueue_encoded(session, frame, OutboundKind::Data, require_encryption)
            .inspect_err(|error| {
                if error.code() == ErrorCode::WouldBlock {
                    self.mark_send_blocked(session, length);
                }
            })
    }

    /// Sends a game-library control through Noise even when business data is plaintext.
    /// The game facade owns the control envelope; ordinary applications should use `send`.
    #[doc(hidden)]
    pub fn send_game_control(&self, session: Handle, payload: &[u8]) -> Result<()> {
        if self.shared.state.load() != Lifecycle::Running {
            return Err(RnetError::new(
                ErrorCode::InvalidState,
                "runtime is not accepting sends",
            ));
        }
        if payload.len() > self.shared.config.max_body_len {
            return Err(RnetError::new(
                ErrorCode::MessageTooLarge,
                "game control exceeds the configured body limit",
            ));
        }
        self.enqueue_encoded(
            session,
            Bytes::copy_from_slice(payload),
            OutboundKind::GameControl,
            true,
        )
    }

    fn enqueue_encoded(
        &self,
        session: Handle,
        frame: Bytes,
        kind: OutboundKind,
        require_encryption: bool,
    ) -> Result<()> {
        if self.shared.state.load() != Lifecycle::Running {
            return Err(RnetError::new(
                ErrorCode::InvalidState,
                "runtime is not accepting sends",
            ));
        }
        let (target, session_budget, protect) = {
            let sessions = self.shared.sessions.lock().expect("session table poisoned");
            let route = sessions
                .get(session)
                .ok_or_else(|| RnetError::new(ErrorCode::InvalidHandle, "invalid session"))?;
            if !route.established {
                return Err(RnetError::new(
                    ErrorCode::HandshakeRequired,
                    "session handshake has not completed",
                ));
            }
            if kind == OutboundKind::GameControl && !route.allows_game_controls {
                return Err(RnetError::new(
                    ErrorCode::NotSupported,
                    "game controls require an adaptive Noise session",
                ));
            }
            (
                route.target.clone(),
                route.queued_bytes.clone(),
                require_encryption || route.security.requires_encryption(),
            )
        };
        self.validate_frame_len(&target, frame.len())?;
        let mut outbound = match kind {
            OutboundKind::Data => {
                Outbound::with_budgets(frame, &self.shared.send_budget, &session_budget)
            }
            OutboundKind::GameControl => {
                Outbound::with_game_control(frame, &self.shared.send_budget, &session_budget)
            }
        }
        .inspect_err(|_| {
            self.shared
                .metrics
                .send_would_block
                .fetch_add(1, Ordering::Relaxed);
        })?;
        outbound.require_encryption = protect;
        let result = match target {
            SessionTarget::Tcp(sender) => sender.try_send(outbound),
            SessionTarget::Udp { sender, peer, .. } => {
                sender
                    .try_send((peer, outbound))
                    .map_err(|error| map_datagram_send_error(&self.shared, error, "UDP"))?;
                self.shared
                    .metrics
                    .frames_sent
                    .fetch_add(1, Ordering::Relaxed);
                return Ok(());
            }
            SessionTarget::Kcp { sender, peer, .. } => {
                sender
                    .try_send((peer, outbound))
                    .map_err(|error| map_datagram_send_error(&self.shared, error, "KCP"))?;
                self.shared
                    .metrics
                    .frames_sent
                    .fetch_add(1, Ordering::Relaxed);
                return Ok(());
            }
        };
        result.map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => {
                self.shared
                    .metrics
                    .send_would_block
                    .fetch_add(1, Ordering::Relaxed);
                RnetError::new(ErrorCode::WouldBlock, "session write queue is full")
            }
            mpsc::error::TrySendError::Closed(_) => {
                RnetError::new(ErrorCode::InvalidState, "session is closed")
            }
        })?;
        self.shared
            .metrics
            .frames_sent
            .fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

fn map_datagram_send_error(
    shared: &crate::state::Shared,
    error: mpsc::error::TrySendError<(SocketAddr, Outbound)>,
    transport: &str,
) -> RnetError {
    match error {
        mpsc::error::TrySendError::Full(_) => {
            shared
                .metrics
                .send_would_block
                .fetch_add(1, Ordering::Relaxed);
            RnetError::new(
                ErrorCode::WouldBlock,
                format!("{transport} send queue is full"),
            )
        }
        mpsc::error::TrySendError::Closed(_) => RnetError::new(
            ErrorCode::InvalidState,
            format!("{transport} endpoint is closed"),
        ),
    }
}

#[cfg(test)]
#[path = "session_frame_tests.rs"]
mod tests;
