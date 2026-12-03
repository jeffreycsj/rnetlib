//! Keyed, replaceable transport-pending data slots. A worker's `take` is the recall boundary.

use crate::runtime::NetworkRuntime;
use crate::state::{ByteBudget, Outbound, SessionTarget};
use bytes::Bytes;
use rnet_core::{ErrorCode, Handle, Lifecycle, Result, RnetError};
use rnet_protocol::encode_frame;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::mpsc;

pub(crate) struct LatestSlot {
    current: Mutex<Option<Outbound>>,
    worker_pickups: Arc<AtomicU64>,
}

impl LatestSlot {
    pub(crate) fn new(outbound: Outbound, worker_pickups: Arc<AtomicU64>) -> Arc<Self> {
        Arc::new(Self {
            current: Mutex::new(Some(outbound)),
            worker_pickups,
        })
    }

    /// Returns false once the worker has taken the slot and its message is no longer recallable.
    #[cfg(test)]
    pub(crate) fn replace(&self, bytes: Bytes) -> Result<bool> {
        self.replace_with_protection(bytes, false)
    }
    fn replace_with_protection(&self, bytes: Bytes, protect: bool) -> Result<bool> {
        let mut current = self.current.lock().expect("latest slot poisoned");
        let Some(outbound) = current.as_mut() else {
            return Ok(false);
        };
        outbound.replace_bytes(bytes)?;
        outbound.require_encryption = protect;
        Ok(true)
    }

    pub(crate) fn take(&self) -> Option<Outbound> {
        let outbound = self.current.lock().expect("latest slot poisoned").take();
        if outbound.is_some() {
            self.worker_pickups.fetch_add(1, Ordering::Relaxed);
        }
        outbound
    }

    pub(crate) fn take_if(
        &self,
        admit: impl FnOnce(&Outbound) -> Result<()>,
    ) -> Result<Option<Outbound>> {
        let mut current = self.current.lock().expect("latest slot poisoned");
        if let Some(outbound) = current.as_ref() {
            admit(outbound)?;
        }
        let result = current.take();
        if result.is_some() {
            self.worker_pickups.fetch_add(1, Ordering::Relaxed);
        }
        Ok(result)
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.current.lock().expect("latest slot poisoned").is_some()
    }
}

/// Admission result for a keyed snapshot. `Replaced` means the old frame never left the
/// transport-pending slot; it does not imply cancellation after the I/O worker took that slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LatestSendOutcome {
    /// A new bounded pending slot was admitted; no previous frame was recalled.
    Queued,
    /// Same-session, same-key pending bytes were replaced before worker pickup.
    Replaced,
}

/// Cumulative, low-cardinality telemetry for replaceable transport-pending snapshots.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LatestTransportSnapshot {
    /// Existing TCP/KCP pending values replaced before I/O worker pickup across this runtime.
    pub pending_replaced: u64,
    /// Slots taken by an I/O worker. From this boundary onward the payload cannot be recalled.
    pub worker_pickups: u64,
    /// Admission attempts rejected by bounded transport capacity; may include retries.
    pub admission_would_block: u64,
    /// Admission attempts referencing unknown or retired session handles.
    pub admission_invalid_handle: u64,
    /// Admission attempts rejected because the runtime/session was not accepting work.
    pub admission_invalid_state: u64,
    /// Admission attempts before transport handshake completion.
    pub admission_handshake_required: u64,
    /// Admission attempts on unsupported transport paths; native UDP uses ordinary forwarding.
    pub admission_not_supported: u64,
    /// Admission attempts exceeding configured frame/payload limits.
    pub admission_message_too_large: u64,
    /// Admission failures not represented by the explicit error categories above.
    pub admission_other_failures: u64,
}

#[derive(Default)]
pub(crate) struct LatestRegistry {
    slots: Mutex<HashMap<Handle, HashMap<u64, Weak<LatestSlot>>>>,
    replaced: AtomicU64,
    worker_pickups: Arc<AtomicU64>,
    admission_would_block: AtomicU64,
    admission_invalid_handle: AtomicU64,
    admission_invalid_state: AtomicU64,
    admission_handshake_required: AtomicU64,
    admission_not_supported: AtomicU64,
    admission_message_too_large: AtomicU64,
    admission_other_failures: AtomicU64,
}

impl LatestRegistry {
    #[cfg(test)]
    pub(crate) fn enqueue(
        &self,
        session: Handle,
        key: u64,
        frame: Bytes,
        target: &SessionTarget,
        runtime_budget: &Arc<ByteBudget>,
        session_budget: &Arc<ByteBudget>,
    ) -> Result<LatestSendOutcome> {
        self.enqueue_with_protection(
            session,
            key,
            frame,
            target,
            runtime_budget,
            session_budget,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_with_protection(
        &self,
        session: Handle,
        key: u64,
        frame: Bytes,
        target: &SessionTarget,
        runtime_budget: &Arc<ByteBudget>,
        session_budget: &Arc<ByteBudget>,
        protect: bool,
    ) -> Result<LatestSendOutcome> {
        let mut slots = self.slots.lock().expect("latest registry poisoned");
        let session_slots = slots.entry(session).or_default();
        // Stale weak entries are removed on each admission for this session. This bounds map
        // cardinality by live pending keys, not all keys ever used by a long-lived player.
        session_slots.retain(|_, weak| weak.upgrade().is_some_and(|slot| slot.is_pending()));
        if let Some(slot) = session_slots.get(&key).and_then(Weak::upgrade) {
            if slot.replace_with_protection(frame.clone(), protect)? {
                self.replaced.fetch_add(1, Ordering::Relaxed);
                return Ok(LatestSendOutcome::Replaced);
            }
        }
        let mut outbound = Outbound::with_budgets(frame, runtime_budget, session_budget)?;
        outbound.require_encryption = protect;
        let slot = LatestSlot::new(outbound, Arc::clone(&self.worker_pickups));
        let pending = Outbound::with_latest_slot(Arc::clone(&slot));
        match target {
            SessionTarget::Tcp(sender) => sender.try_send(pending).map_err(map_tcp_send_error)?,
            SessionTarget::Kcp { sender, peer, .. } => sender
                .try_send((*peer, pending))
                .map_err(map_kcp_send_error)?,
            SessionTarget::Udp { .. } => {
                return Err(RnetError::new(
                    ErrorCode::NotSupported,
                    "UDP uses its own datagram latest path",
                ))
            }
        }
        session_slots.insert(key, Arc::downgrade(&slot));
        Ok(LatestSendOutcome::Queued)
    }

    pub(crate) fn forget_session(&self, session: Handle) {
        self.slots
            .lock()
            .expect("latest registry poisoned")
            .remove(&session);
    }

    pub(crate) fn replacements(&self) -> u64 {
        self.replaced.load(Ordering::Relaxed)
    }

    pub(crate) fn record_admission_failure(&self, code: ErrorCode) {
        let counter = match code {
            ErrorCode::WouldBlock => &self.admission_would_block,
            ErrorCode::InvalidHandle => &self.admission_invalid_handle,
            ErrorCode::InvalidState => &self.admission_invalid_state,
            ErrorCode::HandshakeRequired => &self.admission_handshake_required,
            ErrorCode::NotSupported => &self.admission_not_supported,
            ErrorCode::MessageTooLarge => &self.admission_message_too_large,
            _ => &self.admission_other_failures,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(&self) -> LatestTransportSnapshot {
        LatestTransportSnapshot {
            pending_replaced: self.replaced.load(Ordering::Relaxed),
            worker_pickups: self.worker_pickups.load(Ordering::Relaxed),
            admission_would_block: self.admission_would_block.load(Ordering::Relaxed),
            admission_invalid_handle: self.admission_invalid_handle.load(Ordering::Relaxed),
            admission_invalid_state: self.admission_invalid_state.load(Ordering::Relaxed),
            admission_handshake_required: self.admission_handshake_required.load(Ordering::Relaxed),
            admission_not_supported: self.admission_not_supported.load(Ordering::Relaxed),
            admission_message_too_large: self.admission_message_too_large.load(Ordering::Relaxed),
            admission_other_failures: self.admission_other_failures.load(Ordering::Relaxed),
        }
    }
}

fn map_tcp_send_error(error: mpsc::error::TrySendError<Outbound>) -> RnetError {
    match error {
        mpsc::error::TrySendError::Full(_) => {
            RnetError::new(ErrorCode::WouldBlock, "session latest queue is full")
        }
        mpsc::error::TrySendError::Closed(_) => {
            RnetError::new(ErrorCode::InvalidState, "session latest queue is closed")
        }
    }
}

fn map_kcp_send_error(
    error: mpsc::error::TrySendError<(std::net::SocketAddr, Outbound)>,
) -> RnetError {
    match error {
        mpsc::error::TrySendError::Full(_) => {
            RnetError::new(ErrorCode::WouldBlock, "KCP latest queue is full")
        }
        mpsc::error::TrySendError::Closed(_) => {
            RnetError::new(ErrorCode::InvalidState, "KCP latest queue is closed")
        }
    }
}

impl NetworkRuntime {
    /// Enqueues one game snapshot with a per-session key while preserving the normal send API.
    /// Copies `payload`; `key` is a local replacement key (zero is valid), not a wire message
    /// type. TCP/KCP replace only a slot not yet taken by the worker; socket/KCP-owned data
    /// cannot be recalled. Native UDP returns `NotSupported` here; the game facade supplies
    /// UDP replacement in its own staging queue. Size, handshake and backpressure errors follow
    /// [`Self::send`]; a rejected replacement retains the previously pending payload.
    pub fn send_payload_latest(
        &self,
        session: Handle,
        key: u64,
        payload: &[u8],
    ) -> Result<LatestSendOutcome> {
        self.send_latest_with_protection(session, key, payload, false)
    }

    /// Internal staging handoff preserving earlier confidentiality; never forces plaintext.
    #[doc(hidden)]
    pub fn send_latest_with_protection(
        &self,
        session: Handle,
        key: u64,
        payload: &[u8],
        protect: bool,
    ) -> Result<LatestSendOutcome> {
        let result = self.send_payload_latest_inner(session, key, payload, protect);
        if let Err(error) = &result {
            self.shared.latest.record_admission_failure(error.code());
            if error.code() == ErrorCode::WouldBlock {
                self.mark_send_blocked(
                    session,
                    payload.len().saturating_add(rnet_protocol::HEADER_LEN),
                );
            }
        }
        result
    }

    fn send_payload_latest_inner(
        &self,
        session: Handle,
        key: u64,
        payload: &[u8],
        protect: bool,
    ) -> Result<LatestSendOutcome> {
        if self.shared.state.load() != Lifecycle::Running {
            return Err(RnetError::new(
                ErrorCode::InvalidState,
                "runtime is not accepting sends",
            ));
        }
        self.validate_payload_len(session, payload.len())?;
        let frame = encode_frame(0, 0, payload, self.shared.config.max_body_len)?;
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
            if !route.allows_game_controls {
                return Err(RnetError::new(
                    ErrorCode::NotSupported,
                    "latest transport slots require an adaptive game session",
                ));
            }
            (
                route.target.clone(),
                Arc::clone(&route.queued_bytes),
                protect || route.security.requires_encryption(),
            )
        };
        let outcome = self
            .shared
            .latest
            .enqueue_with_protection(
                session,
                key,
                frame,
                &target,
                &self.shared.send_budget,
                &session_budget,
                protect,
            )
            .inspect_err(|error| {
                if error.code() == ErrorCode::WouldBlock {
                    self.shared
                        .metrics
                        .send_would_block
                        .fetch_add(1, Ordering::Relaxed);
                }
            })?;
        if outcome == LatestSendOutcome::Queued {
            self.shared
                .metrics
                .frames_sent
                .fetch_add(1, Ordering::Relaxed);
        }
        Ok(outcome)
    }

    /// Returns lifetime successful pending-slot replacements across all sessions, without reset.
    pub fn latest_transport_replacements(&self) -> u64 {
        self.shared.latest.replacements()
    }

    /// Reads lifetime latest-slot admission/pickup counters; independent atomic fields may race
    /// with workers and are not a single point-in-time snapshot. Does not reset counters.
    pub fn latest_transport_snapshot(&self) -> LatestTransportSnapshot {
        self.shared.latest.snapshot()
    }
}

#[cfg(test)]
#[path = "latest_tests.rs"]
mod tests;
