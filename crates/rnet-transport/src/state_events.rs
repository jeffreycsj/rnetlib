//! Transport event construction shared by socket drivers.
use rnet_core::{ErrorCode, Event, EventType, Handle};
use std::time::Instant;

pub(crate) fn session_event(event_type: EventType, endpoint: Handle, session: Handle) -> Event {
    let mut event = Event::simple(event_type);
    event.endpoint = endpoint;
    event.session = session;
    event
}

pub(crate) fn message_event_with_integrity(
    endpoint: Handle,
    session: Handle,
    frame: rnet_protocol::Frame,
    integrity_verified: bool,
) -> Event {
    Event {
        event_type: EventType::Message,
        transport: None,
        endpoint,
        session,
        correlation_id: frame.header.correlation_id,
        status: ErrorCode::Ok,
        data: frame.body.to_vec(),
        integrity_verified,
        queued_at: Instant::now(),
    }
}

pub(crate) fn game_control_event(endpoint: Handle, session: Handle, data: Vec<u8>) -> Event {
    let mut event = session_event(EventType::GameControl, endpoint, session);
    event.data = data;
    event
}
