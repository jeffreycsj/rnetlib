//! Recovery hints retain bounded per-session state until public backlog has room.
use crate::{GameEvent, GameRuntime};
use rnet_core::Handle;
use std::collections::BTreeMap;

pub(crate) struct BlockedSends<T> {
    requests: BTreeMap<Handle, T>,
    cursor: Handle,
}
impl<T> Default for BlockedSends<T> {
    fn default() -> Self {
        Self {
            requests: BTreeMap::new(),
            cursor: 0,
        }
    }
}
impl<T: Copy> BlockedSends<T> {
    pub(crate) fn record(&mut self, session: Handle, request: T, smaller: impl Fn(T, T) -> T) {
        self.requests
            .entry(session)
            .and_modify(|old| *old = smaller(*old, request))
            .or_insert(request);
    }
    pub(crate) fn forget(&mut self, session: Handle) {
        self.requests.remove(&session);
    }
    pub(crate) fn clear(&mut self) {
        self.requests.clear();
    }
    pub(crate) fn take_ready(&mut self, fits: impl Fn(Handle, T) -> bool) -> Option<Handle> {
        let session = self
            .requests
            .range(self.cursor..)
            .chain(self.requests.range(..self.cursor))
            .find_map(|(&session, &request)| fits(session, request).then_some(session))?;
        self.requests.remove(&session);
        self.cursor = session.saturating_add(1);
        Some(session)
    }
}

impl GameRuntime {
    pub(crate) fn publish_staging_writable(&self, output: &mut Vec<GameEvent>, capacity: usize) {
        // Poll owns serialization. Keep READY and existing business events ahead of hints,
        // and retain queue waiters when public storage is full instead of dropping hints.
        // Interleave both staging classes; bound maintenance even with many blocked peers.
        for _ in 0..32 {
            let mut progressed = false;
            for latest in [false, true] {
                if self
                    .range
                    .lock()
                    .expect("range state poisoned")
                    .public_capacity()
                    .0
                    == 0
                {
                    return;
                }
                let session = if latest {
                    self.realtime
                        .lock()
                        .expect("realtime queue poisoned")
                        .take_writable()
                } else {
                    self.scheduled
                        .lock()
                        .expect("scheduled queue poisoned")
                        .take_writable()
                };
                let Some(session) = session else { continue };
                progressed = true;
                if !self.admission.contains(session)
                    || self.network.validate_payload_len(session, 0).is_err()
                {
                    continue;
                }
                let endpoint = self
                    .session_endpoints
                    .lock()
                    .expect("game session table poisoned")
                    .get(&session)
                    .copied();
                if let Some(endpoint) = endpoint {
                    self.range
                        .lock()
                        .expect("range state poisoned")
                        .queue_public(GameEvent::Writable { endpoint, session }, output, capacity);
                }
            }
            if !progressed {
                break;
            }
        }
    }
}
