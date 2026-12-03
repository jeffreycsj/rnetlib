//! Poll-driven heartbeat scheduling over transport-authenticated game controls.

use crate::envelope::{decode, ControlKind, DecodedEnvelope};
use crate::event::NetworkQuality;
use crate::heartbeat::{
    decode_heartbeat, encode_heartbeat, HeartbeatKind, HeartbeatPacket, HeartbeatTracker,
};
use crate::quality::classify;
use crate::runtime::GameRuntime;
use ring::rand::{SecureRandom, SystemRandom};
use rnet_core::{ErrorCode, Event, Handle, Result, RnetError};
use std::sync::atomic::Ordering;
use std::time::Instant;

impl GameRuntime {
    /// Returns the latest authenticated sample, or `None` before the first matching reply.
    /// `session` must have an active heartbeat tracker; unknown or cleaned-up handles return
    /// `InvalidHandle`. Reading does not drive probes. The grade may remain `Unknown` until
    /// enough samples exist; transport-specific loss/retransmission may be unavailable.
    pub fn network_quality(&self, session: Handle) -> Result<Option<NetworkQuality>> {
        let sample = {
            let trackers = self
                .heartbeat_trackers
                .lock()
                .expect("heartbeat table poisoned");
            let tracker = trackers.get(&session).ok_or_else(|| {
                RnetError::new(ErrorCode::InvalidHandle, "game session is not ready")
            })?;
            tracker.sample()
        };
        let udp_loss = self.udp_loss_snapshot(session)?;
        let kcp_retransmissions = self.kcp_retransmission_snapshot(session)?;
        Ok(sample.map(|sample| {
            let (grade, basis) =
                classify(sample, udp_loss, kcp_retransmissions, self.quality_policy);
            NetworkQuality {
                last_rtt: sample.last_rtt,
                smoothed_rtt: sample.smoothed_rtt,
                jitter: sample.jitter,
                samples: sample.samples,
                grade,
                basis,
                udp_loss,
                kcp_retransmissions,
            }
        }))
    }

    pub(crate) fn track_session(&self, session: Handle) {
        let tracker = HeartbeatTracker::new(
            self.heartbeat_interval,
            self.heartbeat_timeout,
            Instant::now(),
        )
        .expect("validated heartbeat policy");
        let next = tracker.next_deadline(Instant::now());
        let mut trackers = self
            .heartbeat_trackers
            .lock()
            .expect("heartbeat table poisoned");
        trackers.insert(session, tracker);
        self.heartbeat_due
            .lock()
            .expect("heartbeat timers poisoned")
            .set(session, next);
    }

    pub(crate) fn forget_session(&self, session: Handle) {
        let mut trackers = self
            .heartbeat_trackers
            .lock()
            .expect("heartbeat table poisoned");
        trackers.remove(&session);
        self.heartbeat_due
            .lock()
            .expect("heartbeat timers poisoned")
            .set(session, None);
    }

    pub(crate) fn handle_heartbeat_event(&self, event: &Event) -> Result<Option<crate::GameEvent>> {
        let DecodedEnvelope::Control {
            kind: ControlKind::Heartbeat,
            payload,
        } = decode(&event.data, self.maximum_envelope_len)?
        else {
            return Err(RnetError::new(
                ErrorCode::ProtocolError,
                "authenticated game control is not a heartbeat",
            ));
        };
        let packet = decode_heartbeat(&payload)?;
        match packet.kind {
            HeartbeatKind::Probe => {
                let admitted = self
                    .heartbeat_trackers
                    .lock()
                    .expect("heartbeat table poisoned")
                    .get_mut(&event.session)
                    .map(|tracker| tracker.admit_probe(event.queued_at));
                match admitted {
                    Some(true) => {}
                    Some(false) => {
                        self.heartbeat_metrics
                            .probes_rate_limited
                            .fetch_add(1, Ordering::Relaxed);
                        return Ok(None);
                    }
                    // A locally closed session may still have an authenticated control queued.
                    None => return Ok(None),
                }
                let mut trackers = self
                    .heartbeat_trackers
                    .lock()
                    .expect("heartbeat table poisoned");
                if let Some(tracker) = trackers.get_mut(&event.session) {
                    tracker.queue_reply(packet.challenge);
                    self.try_heartbeat_reply(event.session, tracker);
                    self.heartbeat_due
                        .lock()
                        .expect("heartbeat timers poisoned")
                        .set(event.session, tracker.next_deadline(Instant::now()));
                }
            }
            HeartbeatKind::Ack => {
                // Use the authenticated event's original queue timestamp, not the current
                // security mode or poll time. Delayed polling must not turn a timely reply
                // into a false timeout or count game-loop stalls as network RTT.
                let accepted = self
                    .heartbeat_trackers
                    .lock()
                    .expect("heartbeat table poisoned")
                    .get_mut(&event.session)
                    .map(|tracker| {
                        let now = Instant::now();
                        let sample = tracker.accept_ack(packet.challenge, event.queued_at, now);
                        self.heartbeat_due
                            .lock()
                            .expect("heartbeat timers poisoned")
                            .set(event.session, tracker.next_deadline(now));
                        sample
                    });
                match accepted {
                    Some(Some(sample)) => {
                        self.heartbeat_metrics.record_matched_rtt(sample.last_rtt);
                        if let Ok(Some(quality)) = self.network_quality(event.session) {
                            let publish = self
                                .heartbeat_trackers
                                .lock()
                                .expect("heartbeat table poisoned")
                                .get_mut(&event.session)
                                .is_some_and(|tracker| {
                                    tracker.quality_changed(quality.grade, quality.basis)
                                });
                            if publish {
                                return Ok(Some(crate::GameEvent::QualityChanged {
                                    endpoint: event.endpoint,
                                    session: event.session,
                                    quality,
                                }));
                            }
                        }
                    }
                    Some(None) => {
                        self.heartbeat_metrics
                            .replies_rejected
                            .fetch_add(1, Ordering::Relaxed);
                    }
                    None => return Ok(None),
                }
            }
        }
        Ok(None)
    }

    fn try_heartbeat_reply(&self, session: Handle, tracker: &mut HeartbeatTracker) {
        let result = tracker.try_reply(|challenge| {
            let ack = encode_heartbeat(
                HeartbeatPacket {
                    kind: HeartbeatKind::Ack,
                    challenge,
                },
                self.maximum_envelope_len,
            )?;
            self.network.send_game_control(session, &ack)
        });
        match result {
            Ok(true) => {
                self.heartbeat_metrics
                    .replies_sent
                    .fetch_add(1, Ordering::Relaxed);
            }
            Ok(false) => {}
            Err(_) => {
                self.heartbeat_metrics
                    .reply_send_failures
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub(crate) fn drive_heartbeats(&self) {
        let now = Instant::now();
        let random = SystemRandom::new();
        let mut close = Vec::new();
        let mut trackers = self
            .heartbeat_trackers
            .lock()
            .expect("heartbeat table poisoned");
        let due = self
            .heartbeat_due
            .lock()
            .expect("heartbeat timers poisoned")
            .pop_due(now);
        for session in due {
            let Some(tracker) = trackers.get_mut(&session) else {
                continue;
            };
            // Allow one poll tick for a timely acknowledgement that I/O enqueued concurrently
            // with the empty-queue check. The packet's recorded arrival time still decides
            // whether it met the configured deadline.
            if now
                .checked_sub(std::time::Duration::from_millis(50))
                .is_some_and(|earlier| tracker.timed_out(earlier))
            {
                self.heartbeat_metrics
                    .timeouts
                    .fetch_add(1, Ordering::Relaxed);
                close.push((session, ErrorCode::Timeout));
                continue;
            }
            self.try_heartbeat_reply(session, tracker);
            if !tracker.should_probe(now) {
                self.heartbeat_due
                    .lock()
                    .expect("heartbeat timers poisoned")
                    .set(session, tracker.next_deadline(now));
                continue;
            }
            let mut challenge = [0_u8; 8];
            if random.fill(&mut challenge).is_err() {
                close.push((session, ErrorCode::CryptoError));
                continue;
            }
            let challenge = u64::from_be_bytes(challenge);
            let encoded = match encode_heartbeat(
                HeartbeatPacket {
                    kind: HeartbeatKind::Probe,
                    challenge,
                },
                self.maximum_envelope_len,
            ) {
                Ok(encoded) => encoded,
                Err(_) => {
                    close.push((session, ErrorCode::MessageTooLarge));
                    continue;
                }
            };
            // Arm the challenge only after local control admission. Failed sends still count
            // toward the no-progress timeout via last_ack; a full queue cannot grant immortality.
            if self.network.send_game_control(session, &encoded).is_ok() {
                let _ = tracker.mark_sent(challenge, now);
                self.heartbeat_metrics
                    .probes_sent
                    .fetch_add(1, Ordering::Relaxed);
            } else {
                self.heartbeat_metrics
                    .probe_send_failures
                    .fetch_add(1, Ordering::Relaxed);
            }
            self.heartbeat_due
                .lock()
                .expect("heartbeat timers poisoned")
                .set(session, tracker.next_deadline(now));
        }
        // Session cleanup can revisit this table, so perform it only after releasing its lock.
        drop(trackers);
        for (session, reason) in close {
            let _ = self.network.close_session(session, reason);
            self.forget_session(session);
        }
    }
}
