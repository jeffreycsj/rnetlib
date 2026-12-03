//! Bounded, key-coalescing pending queue for optional game-state snapshots.

use bytes::Bytes;
use rnet_core::{ErrorCode, Handle, Result, RnetError};
use std::collections::{HashMap, VecDeque};

const WORST_ENVELOPE_OVERHEAD: usize = 16;

/// Limits are in addition to the transport's own bounded send queue.
/// All fields must be positive. Byte accounting reserves payload bytes plus worst-case game
/// envelope space, not allocator metadata or a process RSS bound. See `Default` for the preset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RealtimeQueueConfig {
    /// Runtime-wide staging budget in bytes; default 16 MiB.
    pub max_queued_bytes: usize,
    /// Per-session staging byte budget; at most the runtime budget, default 256 KiB.
    pub max_session_queued_bytes: usize,
    /// Distinct pending snapshot keys per session; default 64. Replacing a key uses no new slot.
    pub max_keys_per_session: usize,
    /// Maximum snapshot-forward attempts at the start of each poll; default 256.
    pub flush_batch: usize,
}

impl Default for RealtimeQueueConfig {
    fn default() -> Self {
        Self {
            max_queued_bytes: 16 * 1024 * 1024,
            max_session_queued_bytes: 256 * 1024,
            max_keys_per_session: 64,
            flush_batch: 256,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueueEffect {
    Queued,
    Replaced,
}

/// Runtime-wide game snapshot staging gauges and cumulative counters; excludes transport slots.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RealtimeQueueSnapshot {
    /// Current number of distinct pending `(session, key)` entries.
    pub queued_messages: usize,
    /// Current reserved bytes, including worst-case game envelope allowance per entry.
    pub queued_bytes: usize,
    /// Enqueue attempts rejected by byte/key budgets, including failed requeue attempts.
    pub admission_rejected: u64,
    /// Pending values replaced by newer snapshots for the same session and key.
    pub replaced: u64,
    /// Pending snapshots discarded by session cleanup or runtime shutdown.
    pub closed_dropped: u64,
    /// Snapshots that could not be restored to staging after transport backpressure.
    pub backpressure_dropped: u64,
    /// Snapshots discarded when transport forwarding failed for a non-backpressure reason.
    pub send_failed: u64,
    /// Snapshots accepted by the transport, not confirmed delivered or applied remotely.
    pub forwarded: u64,
}

pub(crate) struct PendingRealtime {
    /// Protection floor belongs to this snapshot, including worker-held reservations.
    pub(crate) require_encryption: bool,
    pub(crate) session: Handle,
    pub(crate) key: u64,
    pub(crate) payload: Bytes,
    pub(crate) tick: Option<u32>,
}

impl PendingRealtime {
    fn reserved_bytes(&self) -> usize {
        self.payload.len() + WORST_ENVELOPE_OVERHEAD
    }
}

pub(crate) struct LatestQueue {
    blocked: crate::writable::BlockedSends<(u64, usize)>,
    max_total_bytes: usize,
    max_session_bytes: usize,
    max_keys_per_session: usize,
    max_pending_keys: usize,
    order: VecDeque<(Handle, u64)>,
    pending: HashMap<(Handle, u64), PendingRealtime>,
    session_usage: HashMap<Handle, (usize, usize)>,
    counters: RealtimeQueueSnapshot,
}

impl LatestQueue {
    pub(crate) fn from_config(config: RealtimeQueueConfig) -> Result<Self> {
        if config.flush_batch == 0 {
            return Err(RnetError::new(
                ErrorCode::InvalidArgument,
                "realtime flush batch must be positive",
            ));
        }
        Self::new(
            config.max_queued_bytes,
            config.max_session_queued_bytes,
            config.max_keys_per_session,
        )
    }
    pub(crate) fn new(
        max_total_bytes: usize,
        max_session_bytes: usize,
        max_keys_per_session: usize,
    ) -> Result<Self> {
        if max_total_bytes == 0
            || max_session_bytes == 0
            || max_session_bytes > max_total_bytes
            || max_keys_per_session == 0
        {
            return Err(RnetError::new(
                ErrorCode::InvalidArgument,
                "invalid realtime queue limits",
            ));
        }
        Ok(Self {
            blocked: Default::default(),
            max_total_bytes,
            max_session_bytes,
            max_keys_per_session,
            // Empty payloads still own map, order, and session entries. This cap prevents a
            // large byte budget from permitting millions of tiny-key allocations.
            max_pending_keys: (max_total_bytes / WORST_ENVELOPE_OVERHEAD).clamp(1, 65_536),
            order: VecDeque::new(),
            pending: HashMap::new(),
            session_usage: HashMap::new(),
            counters: RealtimeQueueSnapshot::default(),
        })
    }

    fn fits(&self, session: Handle, key: u64, bytes: usize) -> bool {
        // A worker-held snapshot still owns its reservation. Only a value remaining
        // replaceable in this map can donate its slot/bytes to a replacement.
        let old_bytes = self
            .pending
            .get(&(session, key))
            .map_or(0, PendingRealtime::reserved_bytes);
        let (keys, used) = self
            .session_usage
            .get(&session)
            .copied()
            .unwrap_or_default();
        self.counters
            .queued_bytes
            .saturating_sub(old_bytes)
            .checked_add(bytes)
            .is_some_and(|total| total <= self.max_total_bytes)
            && used
                .saturating_sub(old_bytes)
                .checked_add(bytes)
                .is_some_and(|total| total <= self.max_session_bytes)
            && (old_bytes != 0
                || (keys < self.max_keys_per_session
                    && self.counters.queued_messages < self.max_pending_keys))
    }

    pub(crate) fn take_writable(&mut self) -> Option<Handle> {
        let mut blocked = std::mem::take(&mut self.blocked);
        let session = blocked.take_ready(|session, (key, bytes)| self.fits(session, key, bytes));
        self.blocked = blocked;
        session
    }

    #[cfg(test)]
    pub(crate) fn enqueue(
        &mut self,
        session: Handle,
        key: u64,
        payload: Bytes,
        tick: Option<u32>,
    ) -> Result<QueueEffect> {
        self.enqueue_with_protection(session, key, payload, tick, false)
    }

    pub(crate) fn enqueue_with_protection(
        &mut self,
        session: Handle,
        key: u64,
        payload: Bytes,
        tick: Option<u32>,
        require_encryption: bool,
    ) -> Result<QueueEffect> {
        let candidate = PendingRealtime {
            require_encryption,
            session,
            key,
            payload,
            tick,
        };
        let new_bytes = candidate.reserved_bytes();
        let old_bytes = self
            .pending
            .get(&(session, key))
            .map_or(0, PendingRealtime::reserved_bytes);
        let (session_keys, session_bytes) = self
            .session_usage
            .get(&session)
            .copied()
            .unwrap_or_default();
        let new_total = self
            .counters
            .queued_bytes
            .saturating_sub(old_bytes)
            .checked_add(new_bytes);
        let new_session = session_bytes
            .saturating_sub(old_bytes)
            .checked_add(new_bytes);
        if !self.fits(session, key, new_bytes) {
            self.blocked.record(session, (key, new_bytes), |old, new| {
                if old.1 <= new.1 {
                    old
                } else {
                    new
                }
            });
            self.counters.admission_rejected = self.counters.admission_rejected.saturating_add(1);
            return Err(RnetError::new(
                ErrorCode::WouldBlock,
                "realtime queue budget is full",
            ));
        }
        let effect = if self.pending.insert((session, key), candidate).is_some() {
            self.counters.replaced = self.counters.replaced.saturating_add(1);
            QueueEffect::Replaced
        } else {
            self.order.push_back((session, key));
            self.counters.queued_messages += 1;
            QueueEffect::Queued
        };
        self.counters.queued_bytes = new_total.expect("validated total bytes");
        self.session_usage.insert(
            session,
            (
                session_keys + usize::from(effect == QueueEffect::Queued),
                new_session.expect("validated session bytes"),
            ),
        );
        Ok(effect)
    }

    pub(crate) fn pop_next(&mut self) -> Option<PendingRealtime> {
        while let Some(key) = self.order.pop_front() {
            if let Some(message) = self.pending.remove(&key) {
                // Keep the reservation while transport admission runs without this queue lock.
                // Concurrent enqueue must not steal the capacity needed for a failed send.
                return Some(message);
            }
        }
        None
    }

    /// A blocked send rotates behind other sessions; a newer value always wins the key.
    pub(crate) fn requeue(&mut self, message: PendingRealtime) {
        let key = (message.session, message.key);
        if self.pending.contains_key(&key) {
            self.release(&message);
            self.counters.replaced = self.counters.replaced.saturating_add(1);
            return;
        }
        self.order.push_back(key);
        self.pending.insert(key, message);
    }

    pub(crate) fn forget_session(&mut self, session: Handle) -> usize {
        self.blocked.forget(session);
        let keys: Vec<_> = self
            .pending
            .keys()
            .filter(|(owner, _)| *owner == session)
            .copied()
            .collect();
        for key in &keys {
            if let Some(message) = self.pending.remove(key) {
                self.release(&message);
            }
        }
        self.order.retain(|(owner, _)| *owner != session);
        self.counters.closed_dropped = self
            .counters
            .closed_dropped
            .saturating_add(keys.len() as u64);
        keys.len()
    }

    pub(crate) fn clear(&mut self) {
        self.blocked.clear();
        self.counters.closed_dropped = self
            .counters
            .closed_dropped
            .saturating_add(self.pending.len() as u64);
        self.counters.queued_messages = 0;
        self.counters.queued_bytes = 0;
        self.pending.clear();
        self.order.clear();
        self.session_usage.clear();
    }

    pub(crate) fn record_forwarded(&mut self, message: &PendingRealtime) {
        self.release(message);
        self.counters.forwarded = self.counters.forwarded.saturating_add(1);
    }

    pub(crate) fn record_send_failed(&mut self, message: &PendingRealtime) {
        self.release(message);
        self.counters.send_failed = self.counters.send_failed.saturating_add(1);
    }

    pub(crate) fn snapshot(&self) -> RealtimeQueueSnapshot {
        self.counters
    }

    fn release(&mut self, message: &PendingRealtime) {
        let bytes = message.reserved_bytes();
        self.counters.queued_messages -= 1;
        self.counters.queued_bytes -= bytes;
        if let Some((keys, used)) = self.session_usage.get_mut(&message.session) {
            *keys -= 1;
            *used -= bytes;
            if *keys == 0 {
                self.session_usage.remove(&message.session);
            }
        }
    }
}
