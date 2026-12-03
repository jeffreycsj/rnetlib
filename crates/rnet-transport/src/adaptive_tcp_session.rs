//! Established adaptive TCP data path and security-transition loop.

use crate::adaptive_tcp::{decrypt_protected, write_protected, write_wire};
use crate::auto_rekey::AutoRekey;
use crate::event::{completed_operation, security_changed_event, SecurityOperation};
use crate::metrics::LatencyKind;
use crate::record_reader::RecordReader;
use crate::session_close::remove_session_with_error;
use crate::state::{
    game_control_event, message_event_with_integrity, push_tcp_event, receive_security_command,
    session_active, wait_for_deadline, Outbound, OutboundKind, SecurityCommand, Shared,
};
use crate::tcp_io::TcpIo;
use rnet_core::{ErrorCode, Handle, Result, RnetError};
use rnet_protocol::control::{
    decode_control, decode_record, encode_control, ProtectedKind, ProtectedMessage, Record,
    RecordKind, SecurityMode,
};
use rnet_protocol::decode_datagram;
use rnet_security::transition::{Effect, SecurityController};
use rnet_security::SecureTransport;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_adaptive_session(
    shared: Arc<Shared>,
    endpoint: Handle,
    session: Handle,
    mut stream: TcpIo,
    mut receiver: crate::outbound_queue::Receiver<Outbound>,
    mut commands: Option<mpsc::Receiver<SecurityCommand>>,
    mut transport: SecureTransport,
    mut controller: SecurityController,
) {
    let max_payload = shared.config.max_body_len + rnet_protocol::HEADER_LEN + 64;
    let mut records = RecordReader::new(max_payload + 84);
    let mut transition_deadline = None;
    let closed = stream.closed.clone();
    let mut last_activity = Instant::now();
    let server_authoritative = commands.is_some();
    let mut automatic_rekey = AutoRekey::new(
        shared.config.security_policy.rekey_after,
        shared.config.security_policy.rekey_after_bytes,
        Instant::now(),
    );
    let (phase, error) = loop {
        // Partial input is not activity: a slow drip cannot reserve a route forever.
        if last_activity.elapsed() >= shared.config.tcp_idle_timeout {
            break (
                "tcp_idle",
                RnetError::new(ErrorCode::Timeout, "TCP session idle deadline expired"),
            );
        }
        // Drain complete records before polling again; an outbound wakeup cannot discard a
        // partially received length prefix or body from the previous read.
        match records.take() {
            Ok(Some(encoded)) => {
                let record = match decode_record(&encoded, max_payload + 64) {
                    Ok(record) => record,
                    Err(error) => break ("tcp_decode", error),
                };
                if let Err(error) = process_inbound(
                    &shared,
                    endpoint,
                    session,
                    &mut stream,
                    &mut transport,
                    &mut controller,
                    record,
                    max_payload,
                )
                .await
                {
                    shared
                        .metrics
                        .protocol_errors
                        .fetch_add(1, Ordering::Relaxed);
                    break ("tcp_inbound", error);
                }
                last_activity = Instant::now();
                if !controller.is_transitioning() {
                    transition_deadline = None;
                }
                continue;
            }
            Ok(None) => {}
            Err(error) => break ("tcp_framing", error),
        }
        let automatic_deadline = if server_authoritative
            && controller.mode() == SecurityMode::Encrypted
            && !controller.is_transitioning()
        {
            let now = Instant::now();
            if automatic_rekey.is_due(now) {
                Some(tokio::time::Instant::now())
            } else {
                automatic_rekey
                    .next_deadline()
                    .map(tokio::time::Instant::from_std)
            }
        } else {
            None
        };
        // Only the security barrier suspends outbound pickup; reads must remain enabled to
        // receive its acknowledgement. Encoding at pickup uses the active mode at that moment,
        // not the mode when the application originally queued its bytes.
        tokio::select! {
            _ = closed.notified() => break ("tcp_closed", RnetError::new(ErrorCode::Cancelled, "TCP session closed")),
            _ = tokio::time::sleep_until((last_activity + shared.config.tcp_idle_timeout).into()) => {
                break ("tcp_idle", RnetError::new(ErrorCode::Timeout, "TCP session idle deadline expired"));
            }
            inbound = stream.read_buf(records.buffer_mut()) => {
                match inbound {
                    Ok(0) => break ("tcp_read", RnetError::new(ErrorCode::IoError, "peer closed TCP stream")),
                    Ok(_) => {}
                    Err(error) => break ("tcp_read", error.into()),
                }
            }
            outbound = receiver.recv(), if !controller.is_transitioning() => {
                let Some(outbound) = outbound else { break ("tcp_write", RnetError::new(ErrorCode::Cancelled, "outbound queue closed")) };
                let Some(outbound) = outbound.resolve_latest() else { continue };
                if !session_active(&shared, session) { break ("tcp_write", RnetError::new(ErrorCode::Cancelled, "session no longer active")); }
                shared.latencies.record(LatencyKind::SendQueue, outbound.queued_at.elapsed());
                let result = match outbound.kind {
                    OutboundKind::GameControl => write_protected(
                        &mut stream, &mut transport, controller.epoch(), ProtectedKind::GameControl,
                        &outbound.bytes, max_payload,
                    ).await,
                    OutboundKind::Data if outbound.require_encryption || controller.mode() == SecurityMode::Encrypted => write_protected(
                        &mut stream, &mut transport, controller.epoch(), ProtectedKind::Data,
                        &outbound.bytes, max_payload,
                    ).await,
                    OutboundKind::Data => write_wire(
                        &mut stream,
                        &Record::new(RecordKind::PlainData, controller.epoch(), &outbound.bytes),
                        max_payload,
                    ).await,
                };
                if let Err(error) = result { break ("tcp_write", error); }
                last_activity = Instant::now();
                shared.metrics.bytes_sent.fetch_add(outbound.bytes.len() as u64, Ordering::Relaxed);
                if outbound.require_encryption || controller.mode() == SecurityMode::Encrypted || outbound.kind == OutboundKind::GameControl {
                    automatic_rekey.record_encrypted_bytes(outbound.bytes.len());
                }
            }
            // Leave the next request in its bounded queue until the current barrier commits.
            // Dequeuing now would make begin_switch/begin_rekey reject and silently lose it.
            command = receive_security_command(&mut commands), if !controller.is_transitioning() => {
                let Some(command) = command else { continue };
                let control = match command {
                    SecurityCommand::SetMode(mode) => controller.begin_switch(mode),
                    SecurityCommand::Rekey => {
                        automatic_rekey.mark_started(Instant::now());
                        controller.begin_rekey()
                    }
                };
                let Ok(control) = control else {
                    if matches!(command, SecurityCommand::SetMode(_)) {
                        crate::security_state::commit(&shared, session, controller.mode(), SecurityOperation::ModeSwitch);
                    }
                    continue;
                };
                if let Err(error) = write_control(
                    &mut stream, &mut transport, controller.epoch(), control, max_payload,
                ).await { break ("tcp_security_write", RnetError::new(ErrorCode::IoError, error.to_string())); }
                last_activity = Instant::now();
                transition_deadline = Some(
                    tokio::time::Instant::now() + shared.config.handshake_timeout,
                );
            }
            _ = wait_for_deadline(automatic_deadline), if automatic_deadline.is_some() => {
                let Ok(control) = controller.begin_rekey() else { continue };
                automatic_rekey.mark_started(Instant::now());
                if let Err(error) = write_control(
                    &mut stream, &mut transport, controller.epoch(), control, max_payload,
                ).await { break ("tcp_rekey_write", RnetError::new(ErrorCode::IoError, error.to_string())); }
                last_activity = Instant::now();
                transition_deadline = Some(
                    tokio::time::Instant::now() + shared.config.handshake_timeout,
                );
            }
            _ = wait_for_deadline(transition_deadline), if transition_deadline.is_some() => {
                break ("tcp_security_transition", RnetError::new(ErrorCode::Timeout, "security transition acknowledgement timed out"));
            },
        }
    };
    // Only clients own a single-session endpoint; an accepted server session shares its listener.
    // Keep endpoint -> session lock order and release capacity before publishing the I/O close.
    let _client_endpoint_guard = if server_authoritative {
        None
    } else {
        let mut endpoints = shared.endpoints.lock().expect("endpoint table poisoned");
        endpoints.remove(endpoint);
        Some(endpoints)
    };
    remove_session_with_error(&shared, session, phase, error);
}

#[allow(clippy::too_many_arguments)]
async fn process_inbound(
    shared: &Arc<Shared>,
    endpoint: Handle,
    session: Handle,
    stream: &mut TcpIo,
    transport: &mut SecureTransport,
    controller: &mut SecurityController,
    record: Record,
    max_payload: usize,
) -> Result<()> {
    if !session_active(shared, session) || record.epoch != controller.epoch() {
        return Err(RnetError::new(
            ErrorCode::ProtocolError,
            "invalid security epoch",
        ));
    }
    let message = match record.kind {
        RecordKind::PlainData if controller.mode() == SecurityMode::Plaintext => {
            ProtectedMessage::new(ProtectedKind::Data, &record.payload)
        }
        RecordKind::Protected => decrypt_protected(transport, &record, max_payload)?,
        _ => {
            return Err(RnetError::new(
                ErrorCode::ProtocolError,
                "record mode mismatch",
            ))
        }
    };
    match message.kind {
        ProtectedKind::Data => {
            // Protected backlog may cross a plaintext downgrade. Authentication is
            // stronger than the active minimum; accepting it never admits plaintext
            // into encrypted mode (the outer record-kind check still rejects that).
            let frame = decode_datagram(&message.payload, shared.config.max_body_len)?;
            shared
                .metrics
                .frames_received
                .fetch_add(1, Ordering::Relaxed);
            shared
                .metrics
                .bytes_received
                .fetch_add(frame.body.len() as u64, Ordering::Relaxed);
            push_tcp_event(
                shared,
                message_event_with_integrity(
                    endpoint,
                    session,
                    frame,
                    record.kind == RecordKind::Protected,
                ),
            )
            .await;
        }
        ProtectedKind::GameControl if record.kind == RecordKind::Protected => {
            if message.payload.len() > shared.config.max_body_len {
                return Err(RnetError::new(
                    ErrorCode::MessageTooLarge,
                    "game control exceeds the configured body limit",
                ));
            }
            push_tcp_event(
                shared,
                game_control_event(endpoint, session, message.payload),
            )
            .await;
        }
        ProtectedKind::GameControl => {
            return Err(RnetError::new(
                ErrorCode::ProtocolError,
                "game controls must be authenticated",
            ));
        }
        ProtectedKind::Control => {
            let control = decode_control(&message.payload)?;
            let operation = completed_operation(control.kind);
            let transition = controller.handle(control)?;
            // Rekey commit must be written under the old keys, its ACK under the new keys.
            // Preserve the controller's before/after-response split; a write failure closes
            // the route rather than pretending the cryptographic state can be rolled back.
            apply_effect(transport, transition.before_response);
            if let Some(response) = transition.response {
                write_control(stream, transport, record.epoch, response, max_payload).await?;
            }
            apply_effect(transport, transition.after_response);
            if !controller.is_transitioning() {
                if let Some(operation) = operation {
                    push_security_changed(shared, endpoint, session, controller, operation).await;
                }
            }
        }
        ProtectedKind::AuthDecision | ProtectedKind::AuthAck => {
            return Err(RnetError::new(
                ErrorCode::ProtocolError,
                "unexpected auth decision",
            ));
        }
    }
    Ok(())
}

fn apply_effect(transport: &mut SecureTransport, effect: Effect) {
    if effect == Effect::Rekey {
        transport.rekey_incoming();
        transport.rekey_outgoing();
    }
}

async fn push_security_changed(
    shared: &Arc<Shared>,
    endpoint: Handle,
    session: Handle,
    controller: &SecurityController,
    operation: SecurityOperation,
) {
    crate::security_state::commit(shared, session, controller.mode(), operation);
    let event = security_changed_event(
        endpoint,
        session,
        operation,
        controller.mode(),
        controller.epoch(),
    );
    push_tcp_event(shared, event).await;
}

async fn write_control(
    stream: &mut TcpIo,
    transport: &mut SecureTransport,
    epoch: u64,
    control: rnet_protocol::control::Control,
    max_payload: usize,
) -> Result<()> {
    write_protected(
        stream,
        transport,
        epoch,
        ProtectedKind::Control,
        &encode_control(control),
        max_payload,
    )
    .await
}
