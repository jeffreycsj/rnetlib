//! A replacement cannot advertise SELECT/READY until its inherited mode commits.
use crate::{range_state::Phase, runtime::GameRuntime};
use rnet_core::ErrorCode;
use std::time::Instant;

impl GameRuntime {
    pub(crate) fn drive_resume_security(&self) {
        // Only consumed candidates participate; this scan is bounded by pending recovery,
        // not all established sessions. Copy observations before taking range/network locks.
        let candidates: Vec<_> = self
            .resume
            .lock()
            .expect("resume state poisoned")
            .pending_server
            .iter()
            .map(|(&session, claim)| (session, claim.security.clone()))
            .collect();
        for (session, prior) in candidates {
            let waiting = self
                .range
                .lock()
                .expect("range state poisoned")
                .sessions
                .get(&session)
                .is_some_and(|s| s.phase == Phase::ServerAwaitSecurity);
            if !waiting {
                continue;
            }
            let Some(prior) = prior else {
                let _ = self
                    .network
                    .close_session(session, ErrorCode::ProtocolError);
                self.forget_ready_session(session);
                continue;
            };
            // Already queued old-route commands may finish after ticket consumption. Freeze
            // new game commands and wait for these, rather than copying a transient mode.
            let Some(required) = prior.settled_mode() else {
                continue;
            };
            let Ok(current) = self.network.session_security_state(session) else {
                continue;
            };
            let Some(active) = current.settled_mode() else {
                continue;
            };
            if active != required {
                if let Err(error) = self.network.set_security_mode(session, required) {
                    if error.code() != ErrorCode::WouldBlock {
                        let _ = self.network.close_session(session, error.code());
                        self.forget_ready_session(session);
                    }
                }
                continue;
            }
            let mut range = self.range.lock().expect("range state poisoned");
            if let Some(state) = range.sessions.get_mut(&session) {
                if state.phase == Phase::ServerAwaitSecurity {
                    state.phase = Phase::ServerAwaitAck;
                    // The ordinary retry driver sends SELECT in this same poll. Preserve
                    // the original negotiation deadline across the restoration barrier.
                    state.next_retry = Instant::now();
                }
            }
            range.refresh_deadline(session);
        }
    }
}
