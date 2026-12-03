//! Poll scheduling and transport-to-game event batching.

use crate::event::GameEvent;
use crate::runtime::GameRuntime;
use rnet_core::{ErrorCode, Event, EventType};
use std::time::{Duration, Instant};

// Limit per-call internal work even when authenticated peers keep producing hidden controls.
// Exhausting the budget yields to the game loop; it must continue polling to make progress.
const NONBLOCKING_EVENT_BATCH: usize = 64;
const MAX_INTERNAL_EVENTS_PER_POLL: usize = 1024;

#[cfg(test)]
#[path = "poll_runtime_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "poll_backpressure_tests.rs"]
mod backpressure_tests;

impl GameRuntime {
    /// Drives game state and returns at most `capacity` owned application events.
    ///
    /// `timeout` bounds event waiting after the poll lock is acquired, not total execution
    /// time; lock contention, conversion and maintenance add overhead. Zero requests no event
    /// wait. `capacity = 0` returns no public events but still performs bounded internal work,
    /// flushes staging, checks deadlines and drives negotiation/clock/heartbeat controls.
    /// Public backlog has independent count/byte limits inherited from the network event queue.
    /// At its limit, transport draining pauses (including controls behind the FIFO head), but
    /// timers keep running. Both peers must regularly poll with positive capacity to release
    /// backpressure; zero-capacity maintenance alone cannot prevent heartbeat timeouts.
    ///
    /// Keep polling both peers even when no business data is expected. I/O workers alone do
    /// not advance game timers. Returned payloads remain valid across subsequent calls; an
    /// empty vector is not proof of disconnection. Terminal failures arrive as events/logs.
    /// Calls serialize with other polls, explicit flushes and lifecycle operations.
    pub fn poll(&self, capacity: usize, timeout: Duration) -> Vec<GameEvent> {
        // Game controls are handled by the same event queue as lifecycle changes. Serializing
        // polls preserves their order and keeps challenge state single-writer.
        let _guard = self.poll_guard.lock().expect("game poll lock poisoned");
        self.reap_closed_endpoints();
        self.maybe_log_metrics();
        let mut flushed = false;
        let mut flush_business = || {
            if !flushed {
                self.flush_scheduled_inner(self.scheduled_flush_batch);
                self.flush_realtime_inner(self.realtime_flush_batch);
                flushed = true;
            }
        };
        let mut carried = Vec::new();
        {
            let mut range = self.range.lock().expect("range state poisoned");
            range.drain_completed(&mut carried, capacity);
        }
        let mut internal_events = 0usize;
        if capacity == 0 || !carried.is_empty() {
            // Use spare staging capacity to process queued acknowledgements and negotiation.
            // This is bounded FIFO work, not a control bypass when the staging budget is full.
            // New public events remain ordered when the caller has no output capacity left.
            self.drain_network_nonblocking(&mut carried, capacity, &mut internal_events);
            self.drive_heartbeats();
            self.drive_clock_sync();
            self.drive_range_negotiation();
            flush_business();
            self.publish_staging_writable(&mut carried, capacity);
            return carried;
        }
        let deadline = Instant::now().checked_add(timeout);
        loop {
            // Authenticated replies already queued by I/O workers take precedence over timeout.
            // Drain even when a batch contains only internal controls, so a small public capacity
            // cannot leave a timely acknowledgement stranded behind other control events.
            let mut output = Vec::new();
            self.drain_network_nonblocking(&mut output, capacity, &mut internal_events);
            if internal_events != 0 {
                // Hidden controls and public events alike must not defer liveness scheduling.
                // Conversion runs first so already queued authenticated acknowledgements win.
                self.drive_heartbeats();
                self.drive_clock_sync();
                self.drive_range_negotiation();
                flush_business();
                self.publish_staging_writable(&mut output, capacity);
                if !output.is_empty() {
                    return output;
                }
                // A malicious authenticated peer cannot keep one poll call trapped forever by
                // continuously filling the queue with controls that are hidden from game code.
                if internal_events >= MAX_INTERNAL_EVENTS_PER_POLL {
                    return Vec::new();
                }
            }
            self.drive_heartbeats();
            self.drive_clock_sync();
            self.drive_range_negotiation();
            flush_business();
            self.publish_staging_writable(&mut output, capacity);
            if !output.is_empty() {
                return output;
            }
            let remaining = deadline
                .map(|deadline| deadline.saturating_duration_since(Instant::now()))
                .unwrap_or(timeout);
            let next_heartbeat = self
                .heartbeat_due
                .lock()
                .expect("heartbeat timers poisoned")
                .next();
            let next_clock = self.clock_due.lock().expect("clock timers poisoned").next();
            let next_range = self
                .range
                .lock()
                .expect("range state poisoned")
                .next_deadline();
            let wait = [next_heartbeat, next_clock, next_range]
                .into_iter()
                .flatten()
                .min()
                .map_or(remaining, |next| {
                    remaining.min(next.saturating_duration_since(Instant::now()))
                });
            let events = self.poll_network_with_budget(
                capacity.min(MAX_INTERNAL_EVENTS_PER_POLL - internal_events),
                wait,
            );
            self.reap_closed_endpoints();
            internal_events = internal_events.saturating_add(events.len());
            let mut output = Vec::new();
            self.convert_events_into(events, &mut output, capacity);
            self.drive_heartbeats();
            self.drive_clock_sync();
            self.drive_range_negotiation();
            flush_business();
            self.publish_staging_writable(&mut output, capacity);
            if !output.is_empty()
                || timeout.is_zero()
                || deadline.is_some_and(|deadline| Instant::now() >= deadline)
                || internal_events >= MAX_INTERNAL_EVENTS_PER_POLL
            {
                return output;
            }
        }
    }

    fn drain_network_nonblocking(
        &self,
        output: &mut Vec<GameEvent>,
        capacity: usize,
        internal_events: &mut usize,
    ) {
        while *internal_events < MAX_INTERNAL_EVENTS_PER_POLL {
            // With no output slots left, inspect one event at a time and stop on the first
            // deferred public event. Admission also respects the cross-call count/byte budget;
            // no event is popped unless its converted public result could be retained.
            // Control progress is best effort, not priority extraction past business data.
            let remaining_output = capacity.saturating_sub(output.len());
            let batch = if remaining_output == 0 {
                1
            } else {
                (MAX_INTERNAL_EVENTS_PER_POLL - *internal_events)
                    .min(NONBLOCKING_EVENT_BATCH)
                    .min(remaining_output)
            };
            let events = self.poll_network_with_budget(batch, Duration::ZERO);
            if events.is_empty() {
                break;
            }
            *internal_events = (*internal_events).saturating_add(events.len());
            if self.convert_events_into(events, output, capacity) {
                break;
            }
        }
    }

    fn poll_network_with_budget(&self, capacity: usize, timeout: Duration) -> Vec<Event> {
        let (slots, bytes) = self
            .range
            .lock()
            .expect("range state poisoned")
            .public_capacity();
        self.network
            .poll_events_with_byte_limit(capacity.min(slots), bytes, timeout)
    }

    fn convert_events_into(
        &self,
        events: Vec<Event>,
        output: &mut Vec<GameEvent>,
        capacity: usize,
    ) -> bool {
        let mut deferred_public = false;
        for event in events {
            let admitted_bytes = event.data.len();
            let endpoint = event.endpoint;
            let transport = event.transport;
            let session = event.session;
            // These lifecycle payloads are local diagnostics, unlike opaque application bytes
            // and authentication tickets. Preserve the cause before typed conversion drops it.
            let detail = (matches!(
                event.event_type,
                EventType::EndpointError | EventType::JoinFailed | EventType::SessionClosed
            ) && !event.data.is_empty())
            .then(|| String::from_utf8_lossy(&event.data).into_owned());
            match self.convert_event(event) {
                Ok(Some(event)) => {
                    debug_assert!(
                        crate::range_state::public_payload_bytes(&event) <= admitted_bytes
                    );
                    self.log_game_event_detail(&event, detail.as_deref(), transport);
                    deferred_public |= self
                        .range
                        .lock()
                        .expect("range state poisoned")
                        .queue_public(event, output, capacity);
                }
                Ok(None) => {}
                Err(error) => {
                    if session != 0 {
                        let _ = self
                            .network
                            .close_session(session, ErrorCode::ProtocolError);
                    }
                    let violation = GameEvent::ProtocolViolation { endpoint, session };
                    self.log_game_event_detail(&violation, Some(&error.to_string()), transport);
                    deferred_public |= self
                        .range
                        .lock()
                        .expect("range state poisoned")
                        .queue_public(violation, output, capacity);
                }
            }
            self.range
                .lock()
                .expect("range state poisoned")
                .drain_completed(output, capacity);
        }
        deferred_public
    }
}
