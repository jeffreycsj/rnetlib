//! Retained security policy for staged sends and single-runtime recovery.
use crate::runtime::NetworkRuntime;
use crate::state::Shared;
use crate::{SecurityMode, SecurityOperation};
use rnet_core::{ErrorCode, Handle, Result, RnetError};
use std::sync::{Arc, Mutex};

#[derive(Debug)]
struct State {
    mode: SecurityMode,
    pending: usize,
    closed: bool,
}

/// Read-only policy observation retained after transport teardown. Used by the game
/// facade to inherit the last committed mode, rather than a listener default or a
/// possibly stale application event. Not an authorization capability.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct SessionSecurityState(Arc<Mutex<State>>);
impl Default for SessionSecurityState {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            mode: SecurityMode::Encrypted,
            pending: 0,
            closed: false,
        })))
    }
}
impl SessionSecurityState {
    /// Last committed mode; None while a server mode command is queued/in flight.
    /// A closed route retains its final committed mode and cancels pending commands.
    pub fn settled_mode(&self) -> Option<SecurityMode> {
        let state = self.0.lock().expect("security policy poisoned");
        (state.pending == 0).then_some(state.mode)
    }
    /// True when newly admitted bytes need protection. An outstanding switch also
    /// chooses protection conservatively, so a queued upgrade cannot expose data.
    pub fn requires_encryption(&self) -> bool {
        let state = self.0.lock().expect("security policy poisoned");
        state.mode == SecurityMode::Encrypted || state.pending != 0
    }
    pub(crate) fn queued(&self) {
        self.0.lock().expect("security policy poisoned").pending += 1;
    }
    pub(crate) fn cancelled_command(&self) {
        let mut state = self.0.lock().expect("security policy poisoned");
        state.pending = state.pending.saturating_sub(1);
    }
    pub(crate) fn commit(&self, mode: SecurityMode, complete_command: bool) {
        let mut state = self.0.lock().expect("security policy poisoned");
        if !state.closed {
            state.mode = mode;
            if complete_command {
                state.pending = state.pending.saturating_sub(1);
            }
        }
    }
    pub(crate) fn close(&self) {
        let mut state = self.0.lock().expect("security policy poisoned");
        state.closed = true;
        state.pending = 0;
    }
}
impl NetworkRuntime {
    /// Read-only retained policy for this local route, including pending handshakes.
    #[doc(hidden)]
    pub fn session_security_state(&self, session: Handle) -> Result<SessionSecurityState> {
        self.shared
            .sessions
            .lock()
            .expect("session table poisoned")
            .get(session)
            .map(|route| route.security.clone())
            .ok_or_else(|| RnetError::new(ErrorCode::InvalidHandle, "invalid security session"))
    }
}
pub(crate) fn commit(
    shared: &Shared,
    session: Handle,
    mode: SecurityMode,
    operation: SecurityOperation,
) {
    if let Some(route) = shared
        .sessions
        .lock()
        .expect("session table poisoned")
        .get(session)
    {
        route
            .security
            .commit(mode, operation == SecurityOperation::ModeSwitch);
    }
}

#[cfg(test)]
mod tests {
    use crate::outbound_queue as mpsc;
    use crate::state::SessionTarget;
    use crate::{NetworkRuntime, RuntimeConfig, SecurityMode};
    use rnet_core::{ErrorCode, Transport};
    use std::time::Duration;

    #[test]
    fn every_local_close_settles_retained_policy_and_cancels_socket_waits() {
        for endpoint_close in [false, true] {
            let runtime = NetworkRuntime::new(RuntimeConfig {
                worker_threads: 1,
                ..RuntimeConfig::production()
            })
            .unwrap();
            let endpoint = runtime
                .insert_endpoint("127.0.0.1:0".parse().unwrap(), Transport::Tcp)
                .unwrap();
            let session = runtime.insert_session(endpoint, SessionTarget::Tcp(mpsc::channel(1).0));
            let policy = runtime.session_security_state(session).unwrap();
            policy.commit(SecurityMode::Plaintext, false);
            policy.queued();
            assert_eq!(policy.settled_mode(), None);
            let closed = runtime
                .shared
                .sessions
                .lock()
                .unwrap()
                .get(session)
                .unwrap()
                .closed
                .clone();
            if endpoint_close {
                runtime.close_endpoint(endpoint).unwrap();
            } else {
                runtime
                    .close_session(session, ErrorCode::Cancelled)
                    .unwrap();
            }
            assert_eq!(policy.settled_mode(), Some(SecurityMode::Plaintext));
            runtime.runtime.block_on(async {
                tokio::time::timeout(Duration::from_millis(100), closed.notified())
                    .await
                    .expect("close did not wake TCP worker");
            });
            // A racing completion cannot rewrite the final closed policy.
            policy.commit(SecurityMode::Encrypted, true);
            assert_eq!(policy.settled_mode(), Some(SecurityMode::Plaintext));
            runtime.stop(Duration::ZERO).unwrap();
        }
    }
}
