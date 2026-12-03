//! Single-winner session cleanup and bounded, local-only close diagnostics.

use crate::state::{publish_lifecycle, release_session_route, session_event, Shared};
use rnet_core::{ErrorCode, EventType, Handle, RnetError};
use std::sync::Arc;

pub(crate) fn remove_session(shared: &Arc<Shared>, endpoint: Handle, session: Handle) {
    remove_session_with_reason(shared, endpoint, session, ErrorCode::Ok);
}

pub(crate) fn remove_session_with_reason(
    shared: &Arc<Shared>,
    _endpoint: Handle,
    session: Handle,
    reason: ErrorCode,
) {
    close(shared, session, reason, None, false);
}

/// Errors must be generated locally by the library, never copied from peer/application payloads.
/// The event retains the original status; its optional data is diagnostic text, not a wire field.
pub(crate) fn remove_session_with_error(
    shared: &Arc<Shared>,
    session: Handle,
    phase: &'static str,
    error: RnetError,
) {
    close(shared, session, error.code(), Some((phase, &error)), false);
}

pub(crate) fn fail_endpoint_session(
    shared: &Arc<Shared>,
    session: Handle,
    phase: &'static str,
    error: &RnetError,
    joining: bool,
) {
    close(shared, session, error.code(), Some((phase, error)), joining);
}

fn close(
    shared: &Arc<Shared>,
    session: Handle,
    reason: ErrorCode,
    detail: Option<(&'static str, &RnetError)>,
    joining: bool,
) {
    if let Some(route) = shared
        .sessions
        .lock()
        .expect("session table poisoned")
        .remove(session)
    {
        // Removing the route chooses the winner: concurrent cleanup cannot duplicate either the
        // event or counters. Keep the same cleanup/notification order for callers without detail.
        shared.latest.forget_session(session);
        release_session_route(shared, session, &route);
        shared.metrics.record_session_closed(reason);
        route.target.request_cleanup(session);
        if joining && !route.established {
            let mut event = session_event(EventType::JoinFailed, route.endpoint, session);
            event.transport = Some(route.target.transport());
            event.status = reason;
            if let Some((phase, error)) = detail {
                event.data = diagnostic_bytes(phase, error);
            }
            publish_lifecycle(shared, event);
        }
        let mut event = session_event(EventType::SessionClosed, route.endpoint, session);
        event.transport = Some(route.target.transport());
        event.status = reason;
        if let Some((phase, error)) = detail {
            event.data = diagnostic_bytes(phase, error);
        }
        publish_lifecycle(shared, event);
    }
}

pub(crate) fn diagnostic_bytes(phase: &str, error: &RnetError) -> Vec<u8> {
    let mut text = format!("phase={phase} {error}");
    let mut limit = text.len().min(1024);
    while !text.is_char_boundary(limit) {
        limit -= 1;
    }
    text.truncate(limit);
    // Vec/String truncation alone retains the original allocation outside queue byte accounting.
    text.into_bytes().into_boxed_slice().into_vec()
}

#[cfg(test)]
mod tests {
    use super::{diagnostic_bytes, remove_session_with_error, remove_session_with_reason};
    use crate::outbound_queue as mpsc;
    use crate::state::SessionTarget;
    use crate::{NetworkRuntime, RuntimeConfig};
    use rnet_core::{ErrorCode, EventType, RnetError};
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    #[test]
    fn racing_failures_publish_and_count_one_close() {
        let runtime = NetworkRuntime::new(RuntimeConfig::production()).unwrap();
        runtime.poll_events(8, Duration::ZERO);
        let (tx, _rx) = mpsc::channel(1);
        let session = runtime.insert_session(77, SessionTarget::Tcp(tx));
        let gate = Arc::new(Barrier::new(8));
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let shared = runtime.shared.clone();
                let gate = gate.clone();
                scope.spawn(move || {
                    gate.wait();
                    remove_session_with_error(
                        &shared,
                        session,
                        "tcp_read",
                        RnetError::new(ErrorCode::IoError, "test failure"),
                    );
                });
            }
        });
        remove_session_with_reason(&runtime.shared, 77, session, ErrorCode::Cancelled);
        let events = runtime.poll_events(8, Duration::ZERO);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, EventType::SessionClosed);
        assert_eq!(events[0].session, session);
        assert_eq!(events[0].endpoint, 77);
        assert!(std::str::from_utf8(&events[0].data)
            .unwrap()
            .contains("test failure"));
        let metrics = runtime.metrics_snapshot();
        assert_eq!(metrics.closed_sessions(ErrorCode::IoError), 1);
        assert_eq!(metrics.closed_sessions(ErrorCode::Cancelled), 0);
        assert_eq!(metrics.current_sessions, 0);
        runtime.stop(Duration::ZERO).unwrap();
    }

    #[test]
    fn late_handshake_error_does_not_publish_after_endpoint_cleanup() {
        let runtime = NetworkRuntime::new(RuntimeConfig::production()).unwrap();
        runtime.poll_events(8, Duration::ZERO);
        let endpoint = runtime
            .insert_endpoint("127.0.0.1:0".parse().unwrap(), rnet_core::Transport::Tcp)
            .unwrap();
        let (tx, _rx) = mpsc::channel(1);
        let session = runtime
            .insert_pending_session(endpoint, SessionTarget::Tcp(tx), None, true)
            .unwrap();
        crate::endpoint_failure::fail_endpoint(
            &runtime.shared,
            endpoint,
            None,
            "tcp_accept",
            RnetError::new(ErrorCode::IoError, "listener failed"),
        );
        runtime.poll_events(8, Duration::ZERO);
        crate::state::fail_secure_session(
            &runtime.shared,
            endpoint,
            session,
            RnetError::new(ErrorCode::Cancelled, "authorization sender dropped"),
        );
        assert!(
            runtime.poll_events(8, Duration::ZERO).is_empty(),
            "late handshake emitted a duplicate failure"
        );
        assert_eq!(
            runtime
                .metrics_snapshot()
                .closed_sessions(ErrorCode::IoError),
            1
        );
        assert_eq!(runtime.metrics_snapshot().pending_handshakes, 0);
    }

    #[test]
    fn close_details_are_bounded_utf8_with_the_phase_preserved() {
        for message in [String::new(), "x".repeat(4096), "中".repeat(4096)] {
            let error = RnetError::new(ErrorCode::IoError, message);
            let bytes = diagnostic_bytes("tcp_read", &error);
            assert!(bytes.len() <= 1024);
            assert!(
                bytes.capacity() <= 1024,
                "truncation retained an oversized allocation"
            );
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.starts_with("phase=tcp_read IoError:"));
        }
    }

    #[test]
    fn teardown_events_keep_transport_after_endpoint_removal() {
        use rnet_core::{EventType, Transport};
        for transport in [Transport::Tcp, Transport::Udp, Transport::Kcp] {
            for operation in ["session", "endpoint", "io", "endpoint_error"] {
                let runtime = NetworkRuntime::new(RuntimeConfig::production()).unwrap();
                runtime.poll_events(8, Duration::ZERO);
                let peer = "127.0.0.1:1".parse().unwrap();
                let endpoint = runtime.insert_endpoint(peer, transport).unwrap();
                let target = match transport {
                    Transport::Tcp => SessionTarget::Tcp(mpsc::channel(1).0),
                    Transport::Udp => SessionTarget::Udp {
                        sender: mpsc::channel(1).0,
                        peer,
                        max_frame_len: 4096,
                        cleanup: None,
                    },
                    Transport::Kcp => SessionTarget::Kcp {
                        sender: mpsc::channel(1).0,
                        peer,
                        cleanup: None,
                    },
                };
                let session = runtime.insert_session(endpoint, target);
                let error = RnetError::new(ErrorCode::IoError, "fixture I/O error");
                match operation {
                    "session" => runtime
                        .close_session(session, ErrorCode::Cancelled)
                        .unwrap(),
                    "endpoint" => runtime.close_endpoint(endpoint).unwrap(),
                    "io" => remove_session_with_error(&runtime.shared, session, "read", error),
                    _ => crate::endpoint_failure::fail_endpoint(
                        &runtime.shared,
                        endpoint,
                        None,
                        "read",
                        error,
                    ),
                }
                let _ = runtime.close_endpoint(endpoint);
                assert!(runtime.endpoint_transport(endpoint).is_err());
                let events = runtime.poll_events(8, Duration::ZERO);
                assert_eq!(
                    events.len(),
                    if operation == "endpoint_error" { 2 } else { 1 }
                );
                assert!(
                    events
                        .iter()
                        .all(|event| event.transport == Some(transport)),
                    "{transport:?} {operation}: {events:?}"
                );
                let closes: Vec<_> = events
                    .iter()
                    .filter(|event| event.event_type == EventType::SessionClosed)
                    .collect();
                assert_eq!(closes.len(), 1);
                assert_eq!(closes[0].session, session);
                runtime.stop(Duration::ZERO).unwrap();
            }
        }
    }
}
