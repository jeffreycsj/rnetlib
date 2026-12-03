//! UDP control retransmission and KCP record transport for adaptive sessions.

use crate::kcp::{KcpEngine, KcpTelemetryRegistry, RustKcpEngine};
use bytes::BytesMut;
use rnet_core::{ErrorCode, Result, RnetError, Transport};
use rnet_protocol::control::{encode_record, Record};
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

#[path = "adaptive_wire_budget.rs"]
mod budget;
#[path = "adaptive_wire_schedule.rs"]
mod schedule;

const RETRY_INTERVAL: Duration = Duration::from_millis(100);
const MAX_RETRY_ATTEMPTS: u8 = 50;
const MAX_KCP_UPDATES_PER_FLUSH: usize = 256;

/// Carries complete adaptive records over raw UDP or a per-peer KCP engine.
///
/// Raw UDP keeps one stop-and-wait control record per peer. Exact duplicate protected records are
/// answered from a byte-for-byte response cache, avoiding a second Noise decrypt and replay error.
pub(crate) struct DatagramWire {
    kind: Transport,
    mtu: usize,
    max_peers: usize,
    max_session_queued_bytes: usize,
    max_runtime_queued_bytes: usize,
    kcp_queued_bytes: usize,
    deferred_control_burst: HashMap<SocketAddr, u8>,
    started: Instant,
    engines: HashMap<SocketAddr, RustKcpEngine>,
    authorized_peers: HashMap<SocketAddr, u32>,
    update_deadlines: BTreeSet<(u64, SocketAddr)>,
    scheduled_updates: HashMap<SocketAddr, u64>,
    pending: HashMap<SocketAddr, PendingRecord>,
    preflight_conversations: HashMap<SocketAddr, u32>,
    seen: HashMap<SocketAddr, SeenRecord>,
    active_input: Option<(SocketAddr, Vec<u8>)>,
    active_response: Option<Vec<u8>>,
    active_pending: Option<(SocketAddr, Vec<u8>)>,
    scratch_peers: Vec<SocketAddr>,
    output_packets: Vec<(SocketAddr, Vec<u8>)>,
    telemetry: Option<(u64, Arc<KcpTelemetryRegistry>)>,
}

struct PendingRecord {
    bytes: Vec<u8>,
    last_sent: Instant,
    attempts: u8,
}

struct SeenRecord {
    request: Vec<u8>,
    response: Option<Vec<u8>>,
}

impl DatagramWire {
    #[cfg(test)]
    pub(crate) fn new(kind: Transport, mtu: usize, max_peers: usize) -> Self {
        Self::new_with_limits(kind, mtu, max_peers, 4 * 1024 * 1024, 256 * 1024 * 1024)
    }

    pub(crate) fn new_with_limits(
        kind: Transport,
        mtu: usize,
        max_peers: usize,
        max_session_queued_bytes: usize,
        max_runtime_queued_bytes: usize,
    ) -> Self {
        Self {
            kind,
            mtu,
            max_peers,
            max_session_queued_bytes,
            max_runtime_queued_bytes,
            kcp_queued_bytes: 0,
            deferred_control_burst: HashMap::new(),
            started: Instant::now(),
            engines: HashMap::new(),
            authorized_peers: HashMap::new(),
            update_deadlines: BTreeSet::new(),
            scheduled_updates: HashMap::new(),
            pending: HashMap::new(),
            preflight_conversations: HashMap::new(),
            seen: HashMap::new(),
            active_input: None,
            active_response: None,
            active_pending: None,
            scratch_peers: Vec::new(),
            output_packets: Vec::new(),
            telemetry: None,
        }
    }

    pub(crate) fn with_telemetry(
        mut self,
        endpoint: u64,
        registry: Arc<KcpTelemetryRegistry>,
    ) -> Self {
        self.telemetry = Some((endpoint, registry));
        self
    }

    /// Releases all transport state owned by one remote address.
    pub(crate) fn remove_peer(&mut self, peer: SocketAddr) {
        if let Some(engine) = self.engines.remove(&peer) {
            self.kcp_queued_bytes = self.kcp_queued_bytes.saturating_sub(engine.queued_bytes());
        }
        if let Some((endpoint, registry)) = &self.telemetry {
            registry.remove(*endpoint, peer);
        }
        self.deferred_control_burst.remove(&peer);
        self.authorized_peers.remove(&peer);
        self.cancel_update(peer);
        self.pending.remove(&peer);
        self.preflight_conversations.remove(&peer);
        self.seen.remove(&peer);
        if self
            .active_input
            .as_ref()
            .is_some_and(|value| value.0 == peer)
        {
            self.active_input = None;
        }
        if self
            .active_pending
            .as_ref()
            .is_some_and(|value| value.0 == peer)
        {
            self.active_pending = None;
        }
    }

    /// Allows one authenticated address to allocate KCP state on its next packet or send.
    pub(crate) fn authorize_peer(&mut self, peer: SocketAddr, conv: u32) -> Result<()> {
        if conv == 0 {
            return Err(RnetError::new(
                ErrorCode::InvalidArgument,
                "KCP conversation must be nonzero",
            ));
        }
        if self.engines.contains_key(&peer) {
            return Ok(());
        }
        if let Some(current) = self.authorized_peers.get(&peer) {
            return if *current == conv {
                Ok(())
            } else {
                Err(RnetError::new(
                    ErrorCode::ProtocolError,
                    "KCP preflight changed an authorized conversation",
                ))
            };
        }
        if self
            .engines
            .len()
            .saturating_add(self.authorized_peers.len())
            >= self.max_peers
        {
            return Err(RnetError::new(
                ErrorCode::RateLimited,
                "KCP peer limit reached",
            ));
        }
        self.authorized_peers.insert(peer, conv);
        Ok(())
    }

    pub(crate) fn has_peer(&self, peer: SocketAddr) -> bool {
        self.engines.contains_key(&peer)
    }

    pub(crate) fn revoke_authorization(&mut self, peer: SocketAddr) {
        self.deferred_control_burst.remove(&peer);
        self.authorized_peers.remove(&peer);
    }

    /// Retains the client's own random conversation and exact cookie preflight for retry.
    /// KCP reliability starts later, so these raw UDP requests need their own retry budget.
    pub(crate) fn prepare_kcp_preflight(&mut self, peer: SocketAddr, conv: u32) -> Result<Vec<u8>> {
        if self.pending.len() >= self.max_peers && !self.pending.contains_key(&peer) {
            return Err(RnetError::new(
                ErrorCode::RateLimited,
                "KCP preflight limit reached",
            ));
        }
        let bytes = crate::kcp_preflight::encode_hello(conv, &[]);
        self.preflight_conversations.insert(peer, conv);
        self.pending.insert(
            peer,
            PendingRecord {
                bytes: bytes.clone(),
                last_sent: Instant::now(),
                attempts: 1,
            },
        );
        Ok(bytes)
    }

    pub(crate) fn accept_kcp_challenge(
        &mut self,
        peer: SocketAddr,
        conv: u32,
        cookie: &[u8],
    ) -> bool {
        if self.preflight_conversations.get(&peer) != Some(&conv) {
            return false;
        }
        let Some(pending) = self.pending.get_mut(&peer) else {
            return false;
        };
        // Keep retrying the cookie-bearing hello until a valid KCP response arrives: creating
        // our local engine does not prove the server received its authorization cookie.
        pending.bytes = crate::kcp_preflight::encode_hello(conv, cookie);
        pending.last_sent = Instant::now();
        true
    }

    /// Returns zero or more complete records delivered by one socket datagram.
    pub(crate) fn receive(&mut self, peer: SocketAddr, packet: &[u8]) -> Result<Vec<Vec<u8>>> {
        if self.kind != Transport::Kcp {
            return Ok(vec![packet.to_vec()]);
        }
        let authorized_conv = if self.engines.contains_key(&peer) {
            None
        } else {
            Some(self.authorized_peers.remove(&peer).ok_or_else(|| {
                RnetError::new(
                    ErrorCode::AuthRejected,
                    "KCP preflight authorization required",
                )
            })?)
        };
        let now = self.started.elapsed().as_millis() as u64;
        if self.engines.len() >= self.max_peers && !self.engines.contains_key(&peer) {
            return Err(RnetError::new(
                ErrorCode::RateLimited,
                "KCP peer limit reached",
            ));
        }
        let (records, deadline, before, after) = {
            let mut created = false;
            let engine = match self.engines.entry(peer) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let mut engine = RustKcpEngine::new_with_limits(
                        authorized_conv.expect("vacant KCP engine has preflight conversation"),
                        self.mtu,
                        self.max_session_queued_bytes,
                    )?;
                    engine.input(packet, now)?;
                    created = true;
                    if let Some((endpoint, registry)) = &self.telemetry {
                        registry.insert_engine(*endpoint, peer, &engine);
                    }
                    entry.insert(engine)
                }
            };
            let before = engine.queued_bytes();
            // KCP may accept an ACK before rejecting a later segment in the same datagram.
            // Reconcile its actual queue even when input/recv fails part way through.
            let records = (|| -> Result<Vec<Vec<u8>>> {
                if !created {
                    engine.input(packet, now)?;
                }
                let mut records = Vec::new();
                loop {
                    let mut record = BytesMut::new();
                    match engine.recv(&mut record)? {
                        Some(_) => records.push(record.to_vec()),
                        None => break,
                    }
                }
                Ok(records)
            })();
            (records, now, before, engine.queued_bytes())
        };
        self.reconcile_kcp_bytes(before, after);
        self.schedule_update(peer, deadline);
        if records.is_ok() {
            self.preflight_conversations.remove(&peer);
            self.pending.remove(&peer);
        }
        records
    }

    /// Sends application data once for UDP, or queues it in KCP's reliable stream.
    pub(crate) async fn send(
        &mut self,
        socket: &UdpSocket,
        peer: SocketAddr,
        record: &Record,
        max: usize,
        control: bool,
    ) -> Result<()> {
        let bytes = encode_record(
            record,
            if self.kind == Transport::Kcp {
                u32::MAX as usize
            } else {
                max
            },
        )?;
        if self.kind == Transport::Kcp {
            self.queue_kcp(peer, &bytes, control)?;
            self.schedule_update(peer, self.started.elapsed().as_millis() as u64);
            Ok(())
        } else {
            socket.send_to(&bytes, peer).await?;
            Ok(())
        }
    }

    /// Sends a handshake/control record and retains its exact ciphertext for UDP retransmission.
    pub(crate) async fn send_reliable(
        &mut self,
        socket: &UdpSocket,
        peer: SocketAddr,
        record: &Record,
        max: usize,
    ) -> Result<()> {
        let bytes = encode_record(record, max)?;
        if self.kind == Transport::Kcp {
            self.queue_kcp(peer, &bytes, true)?;
            self.schedule_update(peer, self.started.elapsed().as_millis() as u64);
            return Ok(());
        }
        if self.pending.len() >= self.max_peers && !self.pending.contains_key(&peer) {
            return Err(RnetError::new(
                ErrorCode::RateLimited,
                "UDP control limit reached",
            ));
        }
        socket.send_to(&bytes, peer).await?;
        self.pending.insert(
            peer,
            PendingRecord {
                bytes: bytes.clone(),
                last_sent: Instant::now(),
                attempts: 1,
            },
        );
        if self
            .active_input
            .as_ref()
            .is_some_and(|(input_peer, _)| *input_peer == peer)
        {
            self.active_response = Some(bytes);
        }
        Ok(())
    }

    /// Sends a terminal response without waiting for a response to that response.
    pub(crate) async fn send_response(
        &mut self,
        socket: &UdpSocket,
        peer: SocketAddr,
        record: &Record,
        max: usize,
    ) -> Result<()> {
        let bytes = encode_record(record, max)?;
        if self.kind == Transport::Kcp {
            self.queue_kcp(peer, &bytes, true)?;
            self.schedule_update(peer, self.started.elapsed().as_millis() as u64);
            return Ok(());
        }
        socket.send_to(&bytes, peer).await?;
        if self
            .active_input
            .as_ref()
            .is_some_and(|(input_peer, _)| *input_peer == peer)
        {
            self.active_response = Some(bytes);
        }
        Ok(())
    }

    /// Marks an inbound protected/control record and returns a cached duplicate response.
    pub(crate) fn begin_input(
        &mut self,
        peer: SocketAddr,
        bytes: &[u8],
    ) -> (bool, Option<Vec<u8>>) {
        if self.kind == Transport::Kcp {
            return (false, None);
        }
        if let Some(seen) = self.seen.get(&peer) {
            if seen.request == bytes {
                return (true, seen.response.clone());
            }
        }
        self.active_response = None;
        self.active_input = Some((peer, bytes.to_vec()));
        self.active_pending = self
            .pending
            .get(&peer)
            .map(|pending| (peer, pending.bytes.clone()));
        (false, None)
    }

    /// A pending request is acknowledged only after its response was parsed successfully.
    pub(crate) fn end_input(&mut self, success: bool) {
        if success {
            // Only a validated state-machine transition may replace the duplicate cache.
            // Encrypted business/game data is authenticated but is not a control acknowledgement.
            if let Some((peer, request)) = self.active_input.take() {
                if self.seen.len() < self.max_peers || self.seen.contains_key(&peer) {
                    self.seen.insert(
                        peer,
                        SeenRecord {
                            request,
                            response: self.active_response.take(),
                        },
                    );
                }
            }
            if let Some((peer, old_bytes)) = &self.active_pending {
                let still_old = self
                    .pending
                    .get(peer)
                    .is_some_and(|pending| pending.bytes == *old_bytes);
                if still_old {
                    self.pending.remove(peer);
                }
            }
        }
        self.active_input = None;
        self.active_response = None;
        self.active_pending = None;
    }

    /// Retransmits due UDP control records without advancing Noise nonces.
    pub(crate) async fn retry(&mut self, socket: &UdpSocket) -> Vec<SocketAddr> {
        let now = Instant::now();
        let mut expired = Vec::new();
        self.scratch_peers.clear();
        self.scratch_peers.extend(self.pending.keys().copied());
        for index in 0..self.scratch_peers.len() {
            let peer = self.scratch_peers[index];
            let Some(pending) = self.pending.get_mut(&peer) else {
                continue;
            };
            if now.duration_since(pending.last_sent) < RETRY_INTERVAL {
                continue;
            }
            if pending.attempts >= MAX_RETRY_ATTEMPTS {
                self.pending.remove(&peer);
                expired.push(peer);
                continue;
            }
            let _ = socket.send_to(&pending.bytes, peer).await;
            pending.last_sent = now;
            pending.attempts += 1;
        }
        expired
    }

    fn engine(&mut self, peer: SocketAddr) -> Result<&mut RustKcpEngine> {
        let authorized_conv = if self.engines.contains_key(&peer) {
            None
        } else {
            Some(self.authorized_peers.remove(&peer).ok_or_else(|| {
                RnetError::new(
                    ErrorCode::AuthRejected,
                    "KCP preflight authorization required",
                )
            })?)
        };
        if self.engines.len() >= self.max_peers && !self.engines.contains_key(&peer) {
            return Err(RnetError::new(
                ErrorCode::RateLimited,
                "KCP peer limit reached",
            ));
        }
        match self.engines.entry(peer) {
            std::collections::hash_map::Entry::Occupied(entry) => Ok(entry.into_mut()),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let engine = RustKcpEngine::new_with_limits(
                    authorized_conv.expect("vacant KCP engine has preflight conversation"),
                    self.mtu,
                    self.max_session_queued_bytes,
                )?;
                if let Some((endpoint, registry)) = &self.telemetry {
                    registry.insert_engine(*endpoint, peer, &engine);
                }
                Ok(entry.insert(engine))
            }
        }
    }
}

impl Drop for DatagramWire {
    fn drop(&mut self) {
        if let Some((endpoint, registry)) = &self.telemetry {
            for peer in self.engines.keys() {
                registry.remove(*endpoint, *peer);
            }
        }
    }
}

#[cfg(test)]
#[path = "adaptive_wire_tests.rs"]
mod tests;
