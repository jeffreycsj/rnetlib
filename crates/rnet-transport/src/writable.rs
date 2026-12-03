//! Coalesced poll-delivered recovery hints, outside the evictable event queue.
use crate::{
    state::{session_event, SessionTarget},
    NetworkRuntime,
};
use rnet_core::{Event, EventType, Handle, Lifecycle};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Waiters {
    // At most one request per live generation-bearing route. Store the smallest failed
    // frame: recovery means at least one rejected attempt could now fit, not a reservation.
    requests: BTreeMap<Handle, usize>,
    cursor: Handle,
    prefer_events: bool,
}
impl Waiters {
    pub(crate) fn forget(&mut self, session: Handle) {
        self.requests.remove(&session);
    }
}
impl NetworkRuntime {
    pub(crate) fn mark_send_blocked(&self, session: Handle, bytes: usize) {
        // Same sessions -> waiters order as close, preventing a late failed send from
        // reintroducing a notification after its route has been retired.
        let sessions = self.shared.sessions.lock().expect("session table poisoned");
        if sessions.get(session).is_none() {
            return;
        }
        self.shared
            .writable
            .lock()
            .expect("writable state poisoned")
            .requests
            .entry(session)
            .and_modify(|old| *old = (*old).min(bytes))
            .or_insert(bytes);
    }
    fn take_writable(&self) -> Option<Event> {
        if self.shared.state.load() != Lifecycle::Running {
            return None;
        }
        let sessions = self.shared.sessions.lock().expect("session table poisoned");
        let mut pending = self
            .shared
            .writable
            .lock()
            .expect("writable state poisoned");
        // With capacity=1, alternate recovery and queued traffic so neither can
        // monopolize the poller under continuous arrivals/backpressure.
        if pending.prefer_events && !self.shared.events.is_empty() {
            pending.prefer_events = false;
            return None;
        }
        let cursor = pending.cursor;
        let found = pending
            .requests
            .range(cursor..)
            .chain(pending.requests.range(..cursor))
            .find_map(|(&session, &bytes)| {
                let route = sessions.get(session)?;
                if !route.established
                    || !route.opened_observed
                    || route.queued_bytes.available() < bytes
                    || self.shared.send_budget.available() < bytes
                {
                    return None;
                }
                let available = match &route.target {
                    SessionTarget::Tcp(tx) => !tx.is_closed() && tx.capacity() > 0,
                    SessionTarget::Udp { sender, .. } | SessionTarget::Kcp { sender, .. } => {
                        !sender.is_closed() && sender.capacity() > 0
                    }
                };
                if !available {
                    return None;
                }
                let mut event = session_event(EventType::Writable, route.endpoint, session);
                event.transport = Some(route.target.transport());
                Some((session, event))
            });
        let (session, event) = found?;
        pending.requests.remove(&session);
        pending.cursor = session.saturating_add(1);
        pending.prefer_events = true;
        Some(event)
    }
    pub(crate) fn poll_with_writable(
        &self,
        capacity: usize,
        byte_limit: usize,
        timeout: Duration,
    ) -> Vec<Event> {
        if capacity == 0 {
            return Vec::new();
        }
        let started = Instant::now();
        loop {
            if let Some(event) = self.take_writable() {
                let mut events = vec![event];
                events.extend(self.shared.events.poll_with_byte_limit(
                    capacity - 1,
                    byte_limit,
                    Duration::ZERO,
                ));
                return events;
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            let watching = !self
                .shared
                .writable
                .lock()
                .expect("writable state poisoned")
                .requests
                .is_empty();
            // Workers need not allocate events or block on a full notification queue.
            // Only backpressured callers pay this bounded poll-driven readiness check.
            let wait = if watching {
                remaining.min(Duration::from_millis(10))
            } else {
                remaining
            };
            let events = self
                .shared
                .events
                .poll_with_byte_limit(capacity, byte_limit, wait);
            if !events.is_empty()
                || !self.shared.events.is_empty()
                || started.elapsed() >= timeout
                || !watching
            {
                return events;
            }
        }
    }
}
