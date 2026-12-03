//! Replaceable deadlines: no stale heap nodes and no scan over non-due sessions.
use rnet_core::Handle;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

pub(crate) const TIMER_BATCH: usize = 256;
#[derive(Default)]
pub(crate) struct Deadlines {
    by_session: BTreeMap<Handle, Instant>,
    ordered: BTreeSet<(Instant, Handle)>,
}
impl Deadlines {
    pub(crate) fn set(&mut self, session: Handle, next: Option<Instant>) {
        if let Some(old) = self.by_session.remove(&session) {
            self.ordered.remove(&(old, session));
        }
        if let Some(next) = next {
            self.by_session.insert(session, next);
            self.ordered.insert((next, session));
        }
    }
    pub(crate) fn next(&self) -> Option<Instant> {
        self.ordered.first().map(|(time, _)| *time)
    }
    pub(crate) fn pop_due(&mut self, now: Instant) -> Vec<Handle> {
        let mut due = Vec::new();
        while due.len() < TIMER_BATCH {
            let Some(&(time, session)) = self.ordered.first() else {
                break;
            };
            if time > now {
                break;
            }
            self.set(session, None);
            due.push(session);
        }
        due
    }
    pub(crate) fn clear(&mut self) {
        self.by_session.clear();
        self.ordered.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{Deadlines, TIMER_BATCH};
    use std::time::{Duration, Instant};
    #[test]
    fn replacing_and_cancelling_deadlines_retains_no_stale_entries() {
        let now = Instant::now();
        let mut timers = Deadlines::default();
        for offset in 0..10_000 {
            timers.set(1, Some(now + Duration::from_millis(offset)));
        }
        assert_eq!(timers.ordered.len(), 1);
        assert_eq!(timers.by_session.len(), 1);
        assert!(timers.pop_due(now).is_empty());
        timers.set(1, None);
        assert!(timers.next().is_none());
        for session in 1..=1024 {
            timers.set(session, Some(now));
        }
        for batch in 0..4 {
            let due = timers.pop_due(now);
            assert_eq!(due.len(), TIMER_BATCH);
            assert_eq!(due[0], (batch * TIMER_BATCH + 1) as u64);
        }
        assert!(timers.pop_due(now).is_empty());
    }
}
