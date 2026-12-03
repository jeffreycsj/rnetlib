//! Runtime-owned routing and resource reservations shared by socket tasks and public calls.
//!
//! A session route exists before the application handshake finishes, but `established` gates
//! business sends. Pending-handshake accounting is released exactly once when the route becomes
//! established or is removed. Outbound byte reservations follow the queued message by ownership,
//! so every queue rejection, socket failure, and normal dequeue releases both budgets.

use crate::config::RuntimeConfig;
use crate::metrics::AdmissionRejectReason;
use crate::metrics::Latencies;
use crate::metrics::Metrics;
use bytes::Bytes;
use rnet_core::ErrorCode;
use rnet_core::Event;
use rnet_core::EventQueue;
use rnet_core::EventType;
use rnet_core::Handle;
use rnet_core::HandleTable;
use rnet_core::Lifecycle;
use rnet_core::Result;
use rnet_core::RnetError;
use rnet_core::RuntimeState;
use rnet_security::SecurityError;
use std::future::pending;
use std::net::SocketAddr;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::mpsc;
use tokio::sync::oneshot;

#[derive(Clone, Copy, Debug)]
pub(crate) enum SecurityCommand {
    SetMode(rnet_protocol::control::SecurityMode),
    Rekey,
}

pub(crate) async fn receive_security_command(
    commands: &mut Option<mpsc::Receiver<SecurityCommand>>,
) -> Option<SecurityCommand> {
    match commands {
        Some(receiver) => receiver.recv().await,
        None => pending().await,
    }
}

pub(crate) async fn wait_for_deadline(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => pending().await,
    }
}
use tokio::task::AbortHandle;
use tokio::time::sleep;

pub(crate) struct EndpointRecord {
    pub(crate) local_addr: SocketAddr,
    pub(crate) transport: rnet_core::Transport,
    pub(crate) abort: Option<AbortHandle>,
}

pub(crate) struct SessionRoute {
    /// Owning local endpoint; several accepted routes may share one listener/socket task.
    pub(crate) endpoint: Handle,
    /// Worker channel and datagram peer routing, fixed by endpoint transport selection.
    pub(crate) target: SessionTarget,
    /// Only a completed Noise handshake plus server authorization sets this flag.
    pub(crate) established: bool,
    /// Writable cannot precede the session-open event returned by transport polling.
    pub(crate) opened_observed: bool,
    /// Server authorization capability consumed exactly once by auth_decide, cleared on open.
    pub(crate) auth_decision: Option<oneshot::Sender<bool>>,
    /// Server-only bounded transition queue; absent on clients that must follow peer policy.
    pub(crate) security_commands: Option<mpsc::Sender<SecurityCommand>>,
    /// Only adaptive Noise sessions may carry game controls outside the business-data mode.
    pub(crate) allows_game_controls: bool,
    /// Shared per-session reservation owner, retained by queued work even after route removal.
    pub(crate) queued_bytes: Arc<ByteBudget>,
    /// Sticky single-worker cancellation wakes an accepted TCP socket even during a write.
    pub(crate) closed: Arc<tokio::sync::Notify>,
    /// Committed mode retained by resume credentials after this route is removed.
    pub(crate) security: crate::SessionSecurityState,
}

pub(crate) struct Outbound {
    /// Encoded business frame or raw game control; placeholders keep bytes in their LatestSlot.
    pub(crate) bytes: Bytes,
    /// Selects business-mode protection versus always-protected internal game controls.
    pub(crate) kind: OutboundKind,
    /// Admission-time confidentiality floor, retained across later mode downgrades.
    pub(crate) require_encryption: bool,
    /// Local admission timestamp, refreshed by successful Latest replacement for queue telemetry.
    pub(crate) queued_at: Instant,
    /// Dropping an outbound message releases its runtime and session reservations together.
    _reservations: Vec<ByteReservation>,
    /// Pending-only indirection; worker pickup transfers the real outbound and ends recallability.
    latest_slot: Option<Arc<crate::latest::LatestSlot>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OutboundKind {
    Data,
    GameControl,
}

#[derive(Debug)]
pub(crate) struct ByteBudget {
    limit: usize,
    used: AtomicUsize,
    peak: AtomicUsize,
}

#[derive(Debug)]
struct ByteReservation {
    budget: Arc<ByteBudget>,
    bytes: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DatagramCleanup {
    pub(crate) peer: SocketAddr,
    pub(crate) session: Handle,
}

impl Outbound {
    #[cfg(test)]
    pub(crate) fn new(bytes: Bytes) -> Self {
        Self {
            bytes,
            kind: OutboundKind::Data,
            require_encryption: false,
            queued_at: Instant::now(),
            _reservations: Vec::new(),
            latest_slot: None,
        }
    }

    pub(crate) fn with_budgets(
        bytes: Bytes,
        runtime: &Arc<ByteBudget>,
        session: &Arc<ByteBudget>,
    ) -> Result<Self> {
        Self::with_kind(bytes, OutboundKind::Data, runtime, session)
    }

    pub(crate) fn with_game_control(
        bytes: Bytes,
        runtime: &Arc<ByteBudget>,
        session: &Arc<ByteBudget>,
    ) -> Result<Self> {
        Self::with_kind(bytes, OutboundKind::GameControl, runtime, session)
    }

    fn with_kind(
        bytes: Bytes,
        kind: OutboundKind,
        runtime: &Arc<ByteBudget>,
        session: &Arc<ByteBudget>,
    ) -> Result<Self> {
        let size = bytes.len();
        // The first reservation is automatically rolled back if the second one fails.
        let (runtime_extra, session_extra) = if kind == OutboundKind::GameControl {
            (
                crate::outbound_queue::CONTROL_RUNTIME_BYTES,
                crate::outbound_queue::CONTROL_SESSION_BYTES,
            )
        } else {
            (0, 0)
        };
        let runtime_reservation = runtime.reserve_with_headroom(size, runtime_extra)?;
        let session_reservation = session.reserve_with_headroom(size, session_extra)?;
        Ok(Self {
            bytes,
            kind,
            require_encryption: false,
            queued_at: Instant::now(),
            _reservations: vec![runtime_reservation, session_reservation],
            latest_slot: None,
        })
    }

    pub(crate) fn with_latest_slot(slot: Arc<crate::latest::LatestSlot>) -> Self {
        Self {
            bytes: Bytes::new(),
            kind: OutboundKind::Data,
            require_encryption: false,
            queued_at: Instant::now(),
            _reservations: Vec::new(),
            latest_slot: Some(slot),
        }
    }

    /// Resolving at the worker preserves replaceability while the placeholder waits in mpsc.
    pub(crate) fn resolve_latest(self) -> Option<Self> {
        if let Some(slot) = &self.latest_slot {
            return slot.take();
        }
        Some(self)
    }

    /// Admission executes under the latest-slot lock, before ending replaceability or
    /// consuming a Noise nonce. A rejected KCP send leaves the same slot and budget intact.
    pub(crate) fn try_resolve_latest(
        &mut self,
        admit: impl FnOnce(&Outbound) -> Result<()>,
    ) -> Result<bool> {
        if let Some(slot) = &self.latest_slot {
            let Some(outbound) = slot.take_if(admit)? else {
                return Ok(false);
            };
            *self = outbound;
        } else {
            admit(self)?;
        }
        Ok(true)
    }

    pub(crate) fn replace_bytes(&mut self, bytes: Bytes) -> Result<()> {
        if self.kind != OutboundKind::Data || self._reservations.len() != 2 {
            return Err(RnetError::new(
                ErrorCode::InvalidState,
                "outbound is not replaceable",
            ));
        }
        let old_len = self.bytes.len();
        if bytes.len() > old_len {
            // Acquire both growth reservations before modifying either existing lease. If the
            // second fails, RAII releases the first and the old snapshot remains fully intact.
            let extra = bytes.len() - old_len;
            let runtime = self._reservations[0].budget.reserve(extra)?;
            let session = self._reservations[1].budget.reserve(extra)?;
            self._reservations[0].absorb(runtime);
            self._reservations[1].absorb(session);
        } else if bytes.len() < old_len {
            let released = old_len - bytes.len();
            for reservation in &mut self._reservations {
                reservation.release(released);
            }
        }
        self.bytes = bytes;
        self.queued_at = Instant::now();
        Ok(())
    }
}

impl ByteReservation {
    fn absorb(&mut self, mut other: Self) {
        debug_assert!(Arc::ptr_eq(&self.budget, &other.budget));
        self.bytes += other.bytes;
        other.bytes = 0;
    }

    fn release(&mut self, bytes: usize) {
        debug_assert!(self.bytes >= bytes);
        self.bytes -= bytes;
        self.budget.used.fetch_sub(bytes, Ordering::AcqRel);
    }
}

impl ByteBudget {
    pub(crate) fn available(&self) -> usize {
        self.limit.saturating_sub(self.used.load(Ordering::Acquire))
    }

    pub(crate) fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        })
    }

    fn reserve(self: &Arc<Self>, bytes: usize) -> Result<ByteReservation> {
        self.reserve_with_headroom(bytes, 0)
    }

    // Internal controls have fixed extra headroom. Both lanes share accounting so metrics,
    // shutdown and RAII still include every retained byte; data cannot consume the reserve.
    fn reserve_with_headroom(
        self: &Arc<Self>,
        bytes: usize,
        extra: usize,
    ) -> Result<ByteReservation> {
        let limit = self.limit.saturating_add(extra);
        let mut current = self.used.load(Ordering::Relaxed);
        loop {
            let Some(next) = current.checked_add(bytes) else {
                return Err(RnetError::new(
                    ErrorCode::WouldBlock,
                    "send byte budget overflow",
                ));
            };
            if next > limit {
                return Err(RnetError::new(
                    ErrorCode::WouldBlock,
                    "send byte budget exhausted",
                ));
            }
            match self.used.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    self.peak.fetch_max(next, Ordering::Relaxed);
                    return Ok(ByteReservation {
                        budget: Arc::clone(self),
                        bytes,
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }

    pub(crate) fn used(&self) -> usize {
        self.used.load(Ordering::Relaxed)
    }

    pub(crate) fn peak(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }
}

impl Drop for ByteReservation {
    fn drop(&mut self) {
        // Queue ownership is the accounting lease; no separate asynchronous release path exists.
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub(crate) enum SessionTarget {
    Tcp(crate::outbound_queue::Sender<Outbound>),
    Udp {
        sender: crate::outbound_queue::Sender<(SocketAddr, Outbound)>,
        peer: SocketAddr,
        max_frame_len: usize,
        cleanup: Option<mpsc::UnboundedSender<DatagramCleanup>>,
    },
    Kcp {
        sender: crate::outbound_queue::Sender<(SocketAddr, Outbound)>,
        peer: SocketAddr,
        cleanup: Option<mpsc::UnboundedSender<DatagramCleanup>>,
    },
}

impl SessionTarget {
    // The route owns this identity even after its endpoint has left the registry.
    pub(crate) fn transport(&self) -> rnet_core::Transport {
        match self {
            Self::Tcp(_) => rnet_core::Transport::Tcp,
            Self::Udp { .. } => rnet_core::Transport::Udp,
            Self::Kcp { .. } => rnet_core::Transport::Kcp,
        }
    }

    pub(crate) fn request_cleanup(&self, session: Handle) {
        let addressed = match self {
            Self::Udp { peer, cleanup, .. } | Self::Kcp { peer, cleanup, .. } => {
                cleanup.as_ref().map(|sender| (*peer, sender))
            }
            Self::Tcp(_) => None,
        };
        if let Some((peer, sender)) = addressed {
            let _ = sender.send(DatagramCleanup { peer, session });
        }
    }
}

pub(crate) struct Shared {
    pub(crate) config: RuntimeConfig,
    pub(crate) client_security: Option<crate::config::ClientSecurity>,
    pub(crate) state: RuntimeState,
    pub(crate) events: EventQueue,
    pub(crate) endpoints: Mutex<HandleTable<EndpointRecord>>,
    pub(crate) sessions: Mutex<HandleTable<SessionRoute>>,
    pub(crate) metrics: Metrics,
    pub(crate) latencies: Latencies,
    pub(crate) kcp_telemetry: Arc<crate::kcp::KcpTelemetryRegistry>,
    pub(crate) send_budget: Arc<ByteBudget>,
    pub(crate) latest: crate::latest::LatestRegistry,
    pub(crate) stopped_event_emitted: Mutex<bool>,
    pub(crate) writable: Mutex<crate::writable::Waiters>,
}

pub(crate) fn mark_session_established(
    shared: &Arc<Shared>,
    session: Handle,
    mode: rnet_protocol::control::SecurityMode,
) -> Result<()> {
    let mut sessions = shared.sessions.lock().expect("session table poisoned");
    let route = sessions
        .get_mut(session)
        .ok_or_else(|| RnetError::new(ErrorCode::InvalidHandle, "invalid session"))?;
    if !route.established {
        route.established = true;
        shared.metrics.release_pending_handshake();
    }
    route.security.commit(mode, false);
    route.auth_decision = None;
    Ok(())
}

pub(crate) fn insert_session_route(shared: &Arc<Shared>, route: SessionRoute) -> Result<Handle> {
    let pending = !route.established;
    if pending
        && !shared
            .metrics
            .try_reserve_pending_handshake(shared.config.max_pending_handshakes)
    {
        shared
            .metrics
            .record_admission_rejected(AdmissionRejectReason::PendingHandshakeLimit);
        return Err(RnetError::new(
            ErrorCode::WouldBlock,
            "runtime pending-handshake limit reached",
        ));
    }
    let handle = shared
        .sessions
        .lock()
        .expect("session table poisoned")
        .insert(route);
    Ok(handle)
}

/// All route-removal paths converge here, including explicit close and endpoint shutdown.
/// Retained ticket observations must settle even when no close event can be delivered.
pub(crate) fn release_session_route(shared: &Arc<Shared>, session: Handle, route: &SessionRoute) {
    shared
        .writable
        .lock()
        .expect("writable state poisoned")
        .forget(session);
    route.security.close();
    route.closed.notify_one();
    if !route.established {
        shared.metrics.release_pending_handshake();
    }
}

pub(crate) fn map_security_error(error: SecurityError) -> RnetError {
    let code = match error {
        SecurityError::PeerKeyMismatch => ErrorCode::PeerKeyMismatch,
        SecurityError::InvalidState => ErrorCode::HandshakeFailed,
        SecurityError::Crypto => ErrorCode::CryptoError,
        SecurityError::ReplayDetected => ErrorCode::ReplayDetected,
    };
    RnetError::new(code, error.to_string())
}

pub(crate) fn fail_secure_session(
    shared: &Arc<Shared>,
    _endpoint: Handle,
    session: Handle,
    error: RnetError,
) {
    // A listener failure may already have removed this route. The session removal winner,
    // not the order in which async tasks finish, owns both diagnostics and close accounting.
    crate::session_close::fail_endpoint_session(shared, session, "handshake", &error, true);
}

pub(crate) fn session_active(shared: &Arc<Shared>, session: Handle) -> bool {
    shared
        .sessions
        .lock()
        .expect("session table poisoned")
        .get(session)
        .is_some()
}

pub(crate) fn retarget_datagram_session(
    shared: &Arc<Shared>,
    session: Handle,
    peer: SocketAddr,
) -> Result<()> {
    let mut sessions = shared.sessions.lock().expect("session table poisoned");
    let route = sessions
        .get_mut(session)
        .ok_or_else(|| RnetError::new(ErrorCode::InvalidHandle, "invalid session"))?;
    match &mut route.target {
        SessionTarget::Udp { peer: target, .. } | SessionTarget::Kcp { peer: target, .. } => {
            *target = peer;
            Ok(())
        }
        SessionTarget::Tcp(_) => Err(RnetError::new(
            ErrorCode::InvalidState,
            "TCP session cannot switch a datagram address",
        )),
    }
}

pub(crate) fn retarget_datagram_endpoint(
    shared: &Arc<Shared>,
    endpoint: Handle,
    local_addr: SocketAddr,
) -> Result<()> {
    let mut endpoints = shared.endpoints.lock().expect("endpoint table poisoned");
    let record = endpoints
        .get_mut(endpoint)
        .ok_or_else(|| RnetError::new(ErrorCode::InvalidHandle, "invalid endpoint"))?;
    record.local_addr = local_addr;
    Ok(())
}

pub(crate) use crate::session_close::{remove_session, remove_session_with_reason};

/// Publishes a bounded lifecycle notification, preferring it over stale data notifications.
pub(crate) fn publish_lifecycle(shared: &Arc<Shared>, event: Event) {
    match shared.events.push_priority(event) {
        Ok(true) => {
            shared
                .metrics
                .events_dropped
                .fetch_add(1, Ordering::Relaxed);
        }
        Ok(false) => {}
        Err(_) => {
            shared
                .metrics
                .lifecycle_events_rejected
                .fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Publishes a per-session event without ever waiting on a shared datagram driver.
///
/// Queue saturation terminates only the offending session; a priority close notification makes
/// the overload explicit to the consumer and prevents one slow consumer from freezing peers.
pub(crate) fn try_push_session_event(shared: &Arc<Shared>, event: Event) -> Result<()> {
    let (endpoint, session) = (event.endpoint, event.session);
    if shared.events.try_push(event).is_ok() {
        return Ok(());
    }
    shared
        .metrics
        .events_dropped
        .fetch_add(1, Ordering::Relaxed);
    if session != 0 {
        remove_session(shared, endpoint, session);
    }
    Err(RnetError::new(
        ErrorCode::WouldBlock,
        "event queue is full; overloaded session was closed",
    ))
}

pub(crate) async fn push_tcp_event(shared: &Arc<Shared>, mut event: Event) {
    loop {
        if matches!(
            event.event_type,
            EventType::Message | EventType::Writable | EventType::GameControl
        ) && !session_active(shared, event.session)
        {
            return;
        }
        match shared.events.try_push_owned(event) {
            Ok(()) => return,
            Err(returned) => event = returned,
        }
        if shared.state.load() != Lifecycle::Running {
            shared
                .metrics
                .events_dropped
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        sleep(Duration::from_millis(1)).await;
    }
}

pub(crate) use crate::state_events::{
    game_control_event, message_event_with_integrity, session_event,
};

pub(crate) fn push_endpoint_error(
    shared: &Arc<Shared>,
    endpoint: Handle,
    status: ErrorCode,
    text: String,
) {
    let mut event = Event::simple(EventType::EndpointError);
    event.endpoint = endpoint;
    event.status = status;
    event.data = text.into_bytes();
    if shared.events.try_push(event).is_err() {
        shared
            .metrics
            .events_dropped
            .fetch_add(1, Ordering::Relaxed);
    }
}
