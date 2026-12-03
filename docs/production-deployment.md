# Production deployment gate

RNet supplies bounded runtime behavior and production-test tooling; capacity is accepted only after it is measured on the target kernel, hardware, network, and application event loop.

Current status: candidate, not certified. Planned legacy endpoints, duplicate game APIs/wires and historical frame fields have been removed; final clean-release qualification and packaging are still required. Historical green runs do not qualify a later commit. Follow the [single-current migration record](single-current-api.md) before target soak. Both peers must deploy the current native library: local ABI equality alone does not guarantee remote logical-frame compatibility.

## Required release checks

Run these from a clean source package:

```sh
make check
cargo check --locked --manifest-path fuzz/Cargo.toml --bins
make fuzz-asan-smoke
make miri-test
```

Pin and record the release commit, `Cargo.lock` hash, native/SDK package hashes, toolchains,
platform and all test logs. Rebuild the native archive before `go test -a -race -p 1 -count=1
./go/rnet`; a cached Go pass does not verify a newly linked library. Any subsequent source or
dependency change invalidates this record for release purposes. Short fuzz smoke is a sanity
check, not a third-party audit. Functional/API cleanup comes first, these repository gates and
package checks next, and the 24–72 hour target weak-network/soak matrix last.

The sanitizer and Miri targets require rustup toolchain `nightly-2026-09-21`, its Miri component,
and cargo-fuzz 0.13.2. `make check` includes the Loom send-admission model. CI additionally runs
RustSec, cargo-deny, the same six AddressSanitizer campaigns, concurrency model, and Miri suites.
Do not waive an advisory, license, yanked crate, or unknown source without a dated owner and expiry
recorded in `deny.toml` or the security review.

## Runtime policy

- Use the single current `rnet_config_t` or game configuration in C/C++/Go/C#, with SDK and native library rebuilt together. Rust `RuntimeConfig::default()` and `RuntimeConfig::production()` share secure defaults. Set explicit runtime-wide endpoint and pending-handshake limits instead of relying only on per-listener capacity.
- Unauthenticated endpoints and their opt-in switch no longer exist. Use only the current authenticated listen/connect APIs. Plaintext business mode is a separate, explicit server policy choice that preserves authenticated setup and control traffic but removes payload confidentiality and integrity. Client configuration does not select the server's business-data mode.
- Continuously poll every game runtime on both peers. Heartbeat scheduling/replies, clock samples and version-negotiation retries/timeouts are poll-driven. There is no background game protocol scheduler: a stalled loop can be timed out by the peer and can process overdue local timeouts when it resumes. Zero-capacity polls advance bounded internal work but do not replace draining application events. Do not block the poll loop on long business operations.
- `send_latest` is a best-effort coalescing path for replaceable snapshots. Every binding's game poll flushes its realtime queue; continue positive-capacity polling on both peers. Rust/C/C++11/Go/C# all expose explicit realtime flushing and LatestOnly envelope ticks (see the game guide for names). Explicit flush counts transport admissions, drives no game timers and cannot replace polling; zero tick is present, while the ordinary LatestOnly call omits tick. Monitor admission rejection, replacement, close/backpressure drops, send failures, and queued bytes. Keep commands that require reliable delivery on ordinary `send`.
- Ordinary and advanced game sends use the bounded fair scheduler. Tune Rust `ScheduledQueueConfig`, C `rnet_game_config_t`, C++11's configuration constructor, or Go `GameConfig.ScheduledQueue`; monitor per-priority admission/forwarding, backpressure requeues, expiry and queue-delay percentiles. An expiry is local and cannot recall socket/KCP-owned bytes.
- Resume tickets are single-runtime, bound to the original listener, and one-use. Recreating the runtime, restarting the process, rolling deployment or moving to another instance requires a fresh application login; none can recover identity with the old ticket. Keep the same client Noise static key, reauthorize every `ResumeRequest`, monitor `rnet_game_resume_*`, and revoke tickets on an application kick. Cross-instance/restart recovery is outside this library's current product scope, not an unverified supported feature.
- Persist private keys in an external keystore, pin or verify the server public key, and rotate identities according to the application's incident policy. Never log key, cookie, ticket, or payload bytes.
- Size event and send byte budgets from a process RSS limit. Alert before gauges remain above 80% of their configured limits.
- A wire-v4 game runtime uses `event_queue_capacity` and `max_event_bytes` again as an independent ceiling for authenticated business data that arrives before the ready event. Include both the transport event queue and this game-layer early-data allowance when calculating worst-case RSS; reservations survive negotiation completion until the application polls them.
- Size KCP unacknowledged-data budgets for the loss envelope. Application queue bytes and KCP retransmission bytes are independently bounded layers, so include both when deriving the process RSS limit; reserved control capacity prevents data saturation from blocking protocol progress.
- Leave TCP_NODELAY enabled for interactive traffic. Treat requested socket buffer sizes as kernel hints and verify effective values and host `sysctl` ceilings during qualification.
- Put Internet-facing listeners behind ingress filtering and volumetric DDoS controls. Cookie preflight and per-prefix admission protect process state; they do not absorb link saturation.
- Host names and textual IPv4/IPv6 addresses are accepted. TCP, UDP, and KCP retry resolved candidates under one overall deadline. UDP/KCP rebind their client socket when a later candidate changes address family and update the endpoint/session route atomically.

## Observability gate

Follow the [game operations runbook](game-operations.md) for multi-language collection,
tested alert rules and signal semantics, and complete the [capacity/SLO acceptance
template](game-capacity-template.md). Example thresholds must match the actual configured
budgets; the library does not start a metrics HTTP listener. The lifetime Prometheus
percentiles are not sliding-window percentiles, even if their sample counter uses `increase`.

Export `rnet_metrics_snapshot` (Rust: `metrics_snapshot`) and rotate latency windows at the monitoring interval. At minimum alert on event drops, lifecycle rejection, admission rejection by reason, endpoint/session/pending-handshake gauges, protocol errors, close reason, send backpressure, queued bytes, KCP update delay, and P99/P99.9. Use the current `rnet_logger_t` to retain the timestamp, event name, runtime, endpoint, session, transport, error code, and correlation ID needed to join an incident timeline.

Game-layer malformed **unverified** business envelopes are silently dropped and counted in
`rnet_game_plaintext_invalid_envelopes_dropped_total`; authenticated malformed messages still
fail closed. This counter excludes valid pre-ready messages refused by local buffer limits.
Those increment `range_buffer_snapshot().session_admission_rejected` or
`runtime_admission_rejected`, emit `ProtocolViolation` with the budget cause in the configured
logger, and close the session with `ProtocolError` in both security modes. A resource ceiling
is a local failure boundary, not proof that the peer is malicious. Queued frames retain their
receive-time integrity even when the server changes encryption before game polling.

For Rust game deployments, also scrape `GameRuntime::prometheus_snapshot()` or sample `heartbeat_metrics_snapshot()`. Track heartbeat timeouts, rejected replies, probe/reply send failures, RTT P95/P99, scheduled queue delay P95/P99, tick-annotated queue delay and expiry together; percentile values are zero until their sample counter is nonzero. For incident-sensitive RTT percentiles, call `drain_heartbeat_rtt_window()` at each monitoring interval; it does not reset cumulative data. These are runtime-wide aggregates, not per-player or correlation labels. The per-session `network_quality(session)` snapshot is intended for targeted diagnosis and is removed when the session closes. A failed deferred send emits the bounded `game_scheduled_send_failed` log with its correlation ID and no payload.

Runtime/session/endpoint failure log records are emitted when the corresponding event is polled. Production consumers must continuously drain events; an application that stops polling also stops advancing these event-derived log records and applies backpressure to the bounded event queue.

## Capacity and soak

Run one transport at a time so results have an unambiguous resource profile:

```sh
./scripts/run-soak.sh tcp 86400 4096 /var/tmp/rnet-soak
./scripts/run-soak.sh udp 86400 1024 /var/tmp/rnet-soak
./scripts/run-soak.sh kcp 86400 4096 /var/tmp/rnet-soak
```

The transport probe above does not exercise the game facade. For a local game-layer baseline,
run each transport with the intended duration, client count, payload bytes, and send rate per
client (the examples below run 24 hours):

```sh
./scripts/run-game-soak.sh tcp 86400 128 256 20 /var/tmp/rnet-game-soak
./scripts/run-game-soak.sh udp 86400 128 256 20 /var/tmp/rnet-game-soak
./scripts/run-game-soak.sh kcp 86400 128 256 20 /var/tmp/rnet-game-soak
```

The game probe verifies a client → server → client echo path and reports completion, both receive
counts, backpressure, heartbeat RTT P95/P99/P99.9/max, scheduled and real-time queue state,
transport send/event queue tail latency, close-reason counters, process CPU, and RSS every 60
seconds. Reliable transports fail the run if the final bidirectional drain is incomplete. It keeps
client and server endpoints in one process on loopback, so it is a reproducible facade regression
and local soak, not a substitute for a distributed target-environment capacity test. An exit status
of zero means the probe completed without an unexpected session failure; apply deployment-specific
SLOs to the report before accepting a release. In a source tree the runner builds with `--locked`
before timing; the SDK package carries the same runner plus a prebuilt `bin/game_soak`, so target
hosts do not need a Rust toolchain. Both modes record the exact probe binary and `Cargo.lock`
SHA256 hashes. Reports also mark whether the source tree was dirty; a commit ID from a dirty run
does not identify the exact tested source. The script refuses to start below 15 GiB `MemAvailable`.
The `game_soak` cargo smoke test treats only that exact resource-guard refusal as an explicit skip
on smaller CI runners; a green test run with this skip is **not** soak evidence.

Repeat with production-sized connection counts and the application consumer. Add a `tc netem` matrix covering expected and failure-envelope RTT, jitter, loss, duplication, and reordering. A release passes only if its documented SLO is met, RSS reaches a stable plateau, queues recover after bursts, no close reason is unexplained, and no peer starves another. Archive the raw report with kernel, CPU, memory, toolchain, commit/package hash, and configuration.

## Remaining external assurance

The repository test suite is not a formal cryptographic certification or an independent audit of `snow`, `ring`, KCP, the complete protocol integration, key management, or the deployment environment. High-value deployments require an independent security review and incident-response exercise before exposure.

### Control capacity under send backpressure

Application sends cannot use the independent 64-slot internal-control lane per TCP session or
datagram endpoint. Internal controls may exceed the configured application byte ceiling by at
most 4 KiB per session and 64 KiB runtime-wide; queued-byte gauges and peaks include these bytes.
Both pickup and deferred datagram service give ready business data a turn after at most eight
controls. Controls remain bounded and may return WouldBlock if their own reserve is exhausted;
heartbeat replies retain a coalesced retry. A security transition still gates sends, and data
already in a TCP socket or KCP reliable stream cannot be bypassed or recalled.
