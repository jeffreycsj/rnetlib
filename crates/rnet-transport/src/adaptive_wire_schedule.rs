//! One replaceable deadline per KCP peer; idle peers have no periodic update work.
use super::{DatagramWire, MAX_KCP_UPDATES_PER_FLUSH};
use crate::{kcp::KcpEngine, metrics::LatencyKind, state::Shared};
use rnet_core::{ErrorCode, Transport};
use std::{net::SocketAddr, sync::atomic::Ordering, time::Duration};
use tokio::net::UdpSocket;

impl DatagramWire {
    pub(crate) fn pop_deferred(
        &mut self,
        peer: SocketAddr,
        queue: &mut std::collections::VecDeque<crate::state::Outbound>,
    ) -> Option<crate::state::Outbound> {
        use crate::state::OutboundKind;
        let burst = self.deferred_control_burst.entry(peer).or_default();
        let preferred = if *burst < crate::outbound_queue::CONTROL_BURST {
            OutboundKind::GameControl
        } else {
            OutboundKind::Data
        };
        let index = queue
            .iter()
            .position(|message| message.kind == preferred)
            .unwrap_or(0);
        let result = queue.remove(index)?;
        *burst = if result.kind == OutboundKind::GameControl {
            burst
                .saturating_add(1)
                .min(crate::outbound_queue::CONTROL_BURST)
        } else {
            0
        };
        Some(result)
    }

    pub(crate) fn next_kcp_deadline(&self) -> Option<tokio::time::Instant> {
        let (deadline, _) = self.update_deadlines.first()?;
        self.started
            .checked_add(Duration::from_millis(*deadline))
            .map(Into::into)
    }

    pub(super) fn cancel_update(&mut self, peer: SocketAddr) {
        if let Some(old) = self.scheduled_updates.remove(&peer) {
            self.update_deadlines.remove(&(old, peer));
        }
    }

    pub(super) fn schedule_update(&mut self, peer: SocketAddr, deadline: u64) {
        if let Some(&old) = self.scheduled_updates.get(&peer) {
            if old <= deadline {
                return;
            }
            self.update_deadlines.remove(&(old, peer));
        }
        self.scheduled_updates.insert(peer, deadline);
        self.update_deadlines.insert((deadline, peer));
    }

    /// One bounded batch. An overdue remainder keeps the endpoint immediately runnable;
    /// the driver yields between batches instead of deferring it to a fixed 5ms tick.
    pub(crate) async fn flush(
        &mut self,
        socket: &UdpSocket,
        shared: &Shared,
    ) -> Vec<(SocketAddr, ErrorCode)> {
        if self.kind != Transport::Kcp {
            return Vec::new();
        }
        let mut terminated = Vec::new();
        for _ in 0..MAX_KCP_UPDATES_PER_FLUSH {
            let now = self.started.elapsed().as_millis() as u64;
            let Some(&(deadline, peer)) = self.update_deadlines.first() else {
                break;
            };
            if deadline > now {
                break;
            }
            self.cancel_update(peer);
            let Some(engine) = self.engines.get_mut(&peer) else {
                continue;
            };
            self.output_packets.clear();
            shared.latencies.record(
                LatencyKind::KcpUpdateDelay,
                Duration::from_millis(now.saturating_sub(deadline)),
            );
            if let Some(rtt) = engine.observed_rtt() {
                shared.latencies.record(LatencyKind::KcpRtt, rtt);
            }
            engine.update(now, &mut |packet| {
                self.output_packets.push((peer, packet.to_vec()))
            });
            if let Some(reason) = engine.terminal_error() {
                terminated.push((peer, reason));
                self.output_packets.clear();
                self.remove_peer(peer);
                continue;
            }
            if engine.needs_update() {
                let next = engine.next_update_ms();
                self.schedule_update(peer, next);
            }
            let packets = std::mem::take(&mut self.output_packets);
            for (packet_peer, packet) in &packets {
                if socket.send_to(packet, packet_peer).await.is_err() {
                    shared
                        .metrics
                        .protocol_errors
                        .fetch_add(1, Ordering::Relaxed);
                }
            }
            self.output_packets = packets;
            self.output_packets.clear();
        }
        terminated
    }
}
