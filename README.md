# RNet Game Networking

RNet is a bounded, event-driven networking foundation for client/server games. The new Rust `rnet-game` facade selects TCP, UDP, or KCP once at listener/connect time, then sends opaque business bytes with `send(session, payload)`; protobuf or another application schema owns its own message type. The server owns the encryption policy and can change it for a live session without changing the client API.

The game facade is a production candidate, **not yet target-environment certified**. It provides one authenticated wire-v4 join/resume state machine with server-selected application versions (exact versions use min=max), a no-`msg_type` send/receive API, numeric-IP and hostname connections, server-led encryption changes, authenticated heartbeat/quality/clock measurements, bounded `LatestOnly` staging with TCP/KCP transport-pending replacement, priority/expiry scheduling, correlation/tick metadata, and single-runtime one-use reconnect tickets. Game-level C/C++11/Go facades cover the same flow and telemetry. Cross-instance/rolling-restart recovery is intentionally out of scope; 24–72 hour target-environment soak and independent security review remain release gates.

Hard integration limits: recovery requires the original, still-running server runtime and listener; even a new runtime in the same process cannot redeem its tickets. Restart, rolling deployment and instance migration require application login again. Both peers must continuously call game `poll`: heartbeat, clock sampling and version negotiation retries are poll-driven, not independent background services. A stalled game loop can lose its sessions to peer timeouts. Current validation is not a certification of the latest source tree; see the [qualification boundary](docs/game-production-qualification.md).

See [Game networking quick start](docs/game-networking.md) for Rust, C, C++11, and Go entry points and their security boundaries, and the [C# game SDK guide](docs/csharp.md) for .NET 8+ on Linux x86_64. The [seven-requirement review](docs/game-library-review.md) records fixes, evidence and remaining release gates.

## Implemented capabilities

- TCP, raw UDP, and KCP over UDP on one Tokio runtime, with bounded event/write queues and generation-checked handles.
- Application sessions independent of transport connection state. A TCP accept/connect does not produce `SESSION_OPENED` until the application handshake and server authorization complete.
- `Noise_XX_25519_ChaChaPoly_BLAKE2s` authenticated encryption. Clients pin the server static public key; servers receive the client public key plus encrypted join payload in `AUTH_REQUEST` and call `rnet_session_auth_decide`.
- Stateful encrypted records for ordered TCP and explicit-nonce stateless records with a 64-packet replay window for UDP/KCP.
- HMAC cookie challenges, bound to the source address and a 60-second time bucket, before UDP/KCP Noise/session allocation.
- KCP 0.6.0 with one timer loop per endpoint rather than one thread per session, configured MTU, deadline-aware updates, reused hot-path buffers, a random conversation negotiated during cookie preflight, and full modulo-2^32 serial arithmetic. Its core adapter is tested against loss, reordering, stale-conversation isolation, and the signed boundary.
- A 20-byte logical frame, incremental TCP framing, Protobuf helpers, metrics, bounded asynchronous logging, static/dynamic libraries, and final-link examples.
- Fixed-memory latency histograms for connect, Noise handshake, authorization wait, send/event queues, KCP RTT/update delay, and logger callbacks. Window snapshots and periodic summaries include P50/P90/P95/P99/P99.9/max in microseconds.
- Configurable per-endpoint admission, handshake deadlines, datagram idle reclamation, and session-isolated event backpressure for high-connection deployments.
- C++11-only public wrapper: no `string_view`, `exchange`, or later language dependency. Binary payloads support `const void * + size_t` and `std::string`.

New deployments should use the transport-neutral `listen`/`connect` APIs. TCP, UDP, or KCP is a configuration value fixed when the endpoint is created; it never appears in the send API. The server chooses the initial application-data security mode and may switch or rekey a live session. Clients follow those authenticated changes automatically.

This branch uses a single current SDK/wire implementation. Old SDKs are **not compatible** with the current API; rebuild the SDK and native library together on both peers. Separate legacy secure TCP/UDP/KCP implementations and their SDK entry points have been removed. Unauthenticated endpoints and their opt-in switch are also removed; only authenticated endpoints remain. Game joins use one wire and one public configuration/API across Rust, C, C++11, Go and C#. Historical frame routing fields are removed; final release qualification remains outstanding: see [migration status](docs/single-current-api.md).

## Game API quick start

Rust games use the same listener and send calls for TCP, UDP, and KCP. `GameProfile` supplies encrypted scenario defaults (`Realtime` → UDP, `ReliableRealtime` → KCP, `Session` → TCP); advanced callers may still fill the explicit transport field:

```rust
use rnet_game::{GameProfile, GameProtocol, GameRuntime, GameRuntimeConfig, GameServerConfig};
use rnet_security::Keypair;

let runtime = GameRuntime::new(GameRuntimeConfig::production())?;
let listener = runtime.listen(GameServerConfig::for_profile(
    GameProfile::ReliableRealtime,
    "127.0.0.1:7000".parse()?,
    Keypair::generate()?,
    GameProtocol::new(0x4741_4d45, 1, 1),
))?;
```

Create the client runtime with `GameRuntime::new_with_client_security` and a pinned server public key, then call `connect` with a numeric address or `connect_host` with a hostname. The server receives `GameEvent::AuthRequest` and calls `auth_decide` after validating the join ticket. Both peers receive `GameEvent::SessionReady` before they use `send(session, payload)` and `poll(...)`. No business message type, stream ID, or transport argument is required on send. The server alone can call `set_encryption` or `rekey`; clients follow the authenticated change using the same session handle.

Equivalent helpers are `rnet_game_profile_defaults` in C, `rnet::game_*_options(GameProfile)` in C++11, `Game*ConfigForProfile` in Go, and `GameProfiles.Defaults(GameProfile)` in C#. Profiles only create existing configs; they are not transmitted and never change a live session's transport.

Sending and receiving use the same event loop on servers and clients. Keep polling for the lifetime of the runtime; internal handshake, heartbeat, clock-sync and security controls also advance through `poll`:

```rust
for event in runtime.poll(64, std::time::Duration::from_millis(10)) {
    match event {
        // Server only: validate the opaque login ticket before accepting this session.
        GameEvent::AuthRequest { session, join_ticket, .. } => {
            runtime.auth_decide(session, validate_login(join_ticket.as_bytes()))?;
        }
        // A session handle becomes sendable only after SessionReady.
        GameEvent::SessionReady { session, .. } => {
            runtime.send(session, protobuf_message.encode_to_vec().as_slice())?;
        }
        // The payload is exactly the opaque byte slice supplied by the peer.
        GameEvent::Message(message) => {
            let request = MyMessage::decode(message.payload.as_ref())?;
            runtime.send(message.session, build_reply(request).encode_to_vec().as_slice())?;
        }
        GameEvent::Writable { session, .. } => retry_backpressured_send(session),
        GameEvent::SessionClosed { session, reason, .. } => on_disconnect(session, reason),
        _ => {}
    }
}
```

`send` is nonblocking and bounded. If it returns `WouldBlock`, retain the business message, keep polling so the scheduler can drain, then retry; a successful return means locally staged, not delivered. Transport backpressure after admission keeps the message in the scheduler for a later bounded flush. Never send before `SessionReady`. A complete executable server/client echo is in [`game_quickstart.rs`](crates/rnet-game/examples/game_quickstart.rs) and can be run with `cargo run -p rnet-game --example game_quickstart`.

To exercise real bounded admission, run `cargo run -p rnet-game --example game_quickstart -- tcp --one-slot` (also accepts `udp` or `kcp`). It verifies binary/empty echoes, retains bounded pending copies on backpressure, injects a logger and stops both runtimes. `--deny` demonstrates authorization failure and intentionally exits nonzero. Its tests run in `cargo test --workspace`.

Advanced sends remain optional. `send_with_options` adds a fair local priority, a pre-transport expiry, tick/sequence metadata and a correlation ID; transport selection and business packet type still do not appear in the call. All ordinary and advanced sends first enter a bounded per-session-fair scheduler that `poll` flushes automatically. `scheduled_queue_snapshot()` and Prometheus report per-priority admission/forwarding, backpressure requeues, expiry, and local queue-delay P90/P95/P99/max. Expiry cannot recall bytes already owned by a socket or KCP.

| Language | Send | Receive and lifecycle |
| --- | --- | --- |
| Rust | `runtime.send(session, payload)` | `runtime.poll(...)` → `GameEvent::Message` |
| C | `rnet_game_send(...)` | `rnet_game_poll_events(...)` → `RNET_GAME_MESSAGE` |
| C++11 | `runtime.send(session, payload)` | `runtime.poll(...)` → `RNET_GAME_MESSAGE` |
| Go | `runtime.Send(session, payload)` | `runtime.Poll(...)` → `GameMessage` |
| C# (.NET 8+) | `runtime.Send(session, payload)` | `runtime.Poll(...)` → `GameEventType.Message` |

The [game networking guide](docs/game-networking.md#sending-and-receiving) contains event-loop snippets for Rust, C, C++11 and Go, including C buffer-token release; use the [C# guide](docs/csharp.md) for .NET integration. These snippets explain dispatch, while the linked runnable examples/tests cover setup and teardown.

For replaceable state snapshots, use `send_latest(session, key, payload)`. Rust/C/C++11/Go/C# also expose `send_latest_with_tick` / `SendLatestWithTick` and explicit realtime flushing; [signatures and limits](docs/game-networking.md) explain tick presence and transport-admission counts. Explicit flushing does not replace polling. Repeated sends with the same `(session, key)` coalesce in a bounded game queue before `poll(...)` or `flush_realtime(capacity)` forwards them. TCP/KCP can also replace a keyed snapshot while it remains in the transport-pending slot; once the I/O worker takes the slot, socket writes and KCP-owned data cannot be recalled. `transport_latest_snapshot()` exposes pending replacements, irreversible worker pickups and admission failures by stable reason. Ordinary reliable sends retain FIFO semantics.

Use `GameProtocol::new(id, min_version, max_version)` with `listen` / `connect` (or `connect_host`). Bounds are inclusive; equal bounds require an exact application version. The server chooses the highest common version under authenticated control, and `selected_protocol_version(session)` exposes it during authorization. Both peers must poll until game readiness. C, C++11, Go and C# use the same min/max configuration through their ordinary listen/connect/resume methods; there are no separate range aliases. Previous SDK wire formats and ABI layouts are rejected; the sole current ABI discriminator is 5. See the [negotiation integration test](crates/rnet-game/tests/game_range.rs) and [C++11 example](examples/cpp/game_range_smoke.cpp).

See the [game networking guide](docs/game-networking.md), the [TCP/UDP/KCP integration test](crates/rnet-game/tests/game_runtime.rs), the [C++11 example](examples/cpp/game_echo_smoke.cpp), and the [Go quickstart](examples/go/game_quickstart/runtime.go) for client setup and event handling. Additional security transitions are covered by the [Go tests](go/rnet/game_test.go). Raw UDP does not guarantee delivery; choose KCP or TCP if your game requires reliable messages.

## Advanced transport APIs

The underlying `NetworkRuntime` exposes transport-level configuration and events for integrations that need them. Its C ABI, C++11 wrapper, and Go wrapper remain available, but game integrations should use the game-level interfaces above so framing and authenticated controls are handled by the library.

The equivalent public names are:

- C: `rnet_server_listen` / `rnet_client_connect`
- C++11: `Runtime::listen` / `Runtime::connect`
- Go: `Runtime.Listen` / `Runtime.Connect`

See [Getting started](docs/getting-started.md) for transport-level Rust, C, C++11, and Go examples, authentication, events, mode changes, latency percentiles, and shutdown order.

## Build and test

Requirements are Rust 1.87 or newer, C11 and C++11 compilers, Go 1.22 or newer, .NET SDK 8+ for the C# checks/package, and a Linux-like linker. Header automation and packaging require Python 3.10 or newer; documentation checks additionally require Clang/Clang++ with JSON AST support (validated locally with Clang 17). No Python packages are required. CI runs the script tests on Python 3.10 and 3.14; both must pass before the Linux SDK build and upload job can run. C example failure tests use Linux linker `--wrap` support.

`include/rnet.h` is generated, not hand-maintained. Edit the Rust FFI declarations
and their documentation, then run `make header-update` and review the diff.
`make header-check` rejects stale declarations or comments without overwriting them;
native SDK checks and packaging include this gate. Cargo builds generate a header
in `OUT_DIR` using the locked cbindgen build dependency without writing into the
source tree. Release consumers receive the matching header and libraries and do
not need cbindgen. See [header generation](docs/generated-c-header.md) for details.

```sh
cargo build -p rnet-ffi --release
make check
```

`make check` runs structure checks, formatting, documentation checks, Clippy, Rust/Loom tests, ABI export checks, and the C11, C++11, Go and C# smoke tests. `make csharp-test DOTNET=/path/to/dotnet` selects an SDK installed outside PATH. Formatting and Clippy require the matching rustfmt/clippy components for the active Rust toolchain.

`make c-test` builds the [complete C game echo](examples/c/game_echo.c), validates TCP/UDP/KCP binary and empty payloads, authorization rejection, bounded backpressure retries and event-token cleanup on failure. Run `./target/rnet-c-game-echo tcp` (or `udp`/`kcp`) afterwards. See the [C game guide](docs/game-networking.md#c-abi) for manual compilation and release-package use.

`make cpp-test` also builds the [C++11 two-runtime echo](examples/cpp/game_quickstart.cpp), checks retry/exception boundaries, then exercises all three transports and negative authorization/trust cases. Run `./target/rnet-cpp-game-quickstart tcp --one-slot` to observe real game-queue backpressure. The CLI test runner needs Python 3; details and package compilation are in the [C++11 guide](docs/game-networking.md#c11).

`make go-test` refreshes the native archive, tests the Go SDK and [complete Go game example](examples/go/game_quickstart/runtime.go), and builds `target/rnet-go-game-quickstart`. Run `./target/rnet-go-game-quickstart tcp --one-slot` (or `udp`/`kcp`) for binary/empty echo and real bounded-send retries; `--deny` intentionally fails authorization. See the [Go guide](docs/game-networking.md#go) for logging, cleanup and building from release-package sources.

`make csharp-test` checks the existing SDK smoke and the [C# game quickstart](csharp/RNet.Quickstart/GameExample.cs), including bounded retry/cleanup failures and real TCP/UDP/KCP echoes. Run `LD_LIBRARY_PATH="$PWD/target/debug" dotnet run --project csharp/RNet.Quickstart -c Release -- tcp --one-slot`. The [C# guide](docs/csharp.md) covers package use and checked Close errors/retries and the SafeHandle Dispose fallback. Validated platform scope remains Linux x86_64/.NET 8.

`make native-doc-check` checks attached documentation on C/C++ public declarations using Clang and runs deletion/error-path regressions for the checker. It is also part of `make doc-check` and Linux CI. Select tools with `CLANG=/path/to/clang CLANGXX=/path/to/clang++ PYTHON=/path/to/python3`. Missing tools, compiler errors and unhandled public declaration forms fail the gate; they are not silently skipped. Macros, namespace summaries and correctness/completeness of prose are outside this presence check. See [documentation validation](docs/getting-started.md#文档防回退检查) for language-specific gates and remaining limits.

Game loggers default to a poll-driven 30-second `game_latency_summary`, with cumulative sample counts, P90/P95/P99/P99.9/max in microseconds and queue/logger counters. Configure or disable it with `set_metrics_log_interval` (Rust/C++), `rnet_game_metrics_log_interval_set` (C), or `SetMetricsLogInterval` (Go/C#); zero disables summaries. Supply your own callback at runtime creation. Callbacks must return promptly and must not stop/destroy their runtime; no business payload or credential is logged. See the language guides for ownership rules.

## C lifecycle

1. Initialize `rnet_config_t` with `rnet_config_init`, then create `rnet_runtime_t` with `rnet_runtime_create`. This complete layout includes socket tuning and runtime-wide endpoint/pending-handshake limits. Check `rnet_abi_version() == RNET_ABI_VERSION` before initialization.
2. Generate or load 32-byte X25519 static keys. Use `rnet_keypair_generate` for generation and `rnet_keypair_from_private` to restore the public key from durable private-key storage.
3. A server calls `rnet_server_listen`; `rnet_server_config_t.transport` fixes the transport and `initial_security` fixes the initial application-data mode.
4. A client runtime is created with `rnet_runtime_create` and runtime-scoped identity/trust, then calls `rnet_client_connect`. The connect config contains transport, address, and join payload but no encryption selection.
5. The server receives `RNET_EVENT_AUTH_REQUEST`. Event data is `client_public_key[32] || join_payload`; after validation it calls `rnet_session_auth_decide`.
6. Only after acceptance do both sides receive `RNET_EVENT_SESSION_OPENED`. Sending earlier returns `RNET_E_HANDSHAKE_REQUIRED`.
7. Send with `rnet_session_send`; only use `rnet_session_send_ex` when a correlation ID is needed. Both take opaque payloads without message-type or stream arguments.
8. Poll with `rnet_poll_events`, which separates status from event count, and release every nonzero `buffer_token` exactly once. Stop and destroy the runtime when all buffers have been returned.

`rnet_latency_snapshot` returns all latency kinds including P99.9 and can rotate the current window without clearing cumulative samples. `rnet_metrics_snapshot` includes endpoint/session/pending-handshake gauges, admission failures by reason, and close counts by stable error code. `rnet_logger_t` emits timestamped structured events. Logging remains bounded, so a slow callback increases `logs_dropped` instead of blocking network work.

The C++11 wrapper exposes `listen`, `connect`, `send`, `poll`, `set_security`, `rekey`, and latency metrics. The Go wrapper exposes the equivalent `Listen`, `Connect`, `Send`, `Poll`, `SetSecurity`, `Rekey`, and typed authentication accessors. Legacy send methods have been removed; event correlation is exposed as `correlation_id` / `CorrelationID`.

All pointer/length inputs are borrowed only for the call. Key material is copied into zeroizing Rust storage when it must outlive the call. C/C++/Go applications must also clear their own private-key copies.

## Wire and transport behavior

The current logical business frame uses a 20-byte header, all integers in network byte order:

```text
magic:u32 | version:u16 | flags:u16 | body_len:u32 | correlation_id:u64
body:[u8; body_len]
```

The sole accepted logical-frame version is 2, with flags restricted to zero; the previous 28-byte/version-1 format is rejected, not translated. This discriminator is separate from the game join marker and application version range; there is only one implementation of each layer. `send` uses correlation zero; `send_with_options` carries caller correlation without implying deduplication. Rust raw events also use `correlation_id`; no `msg_type`, `stream_id`, or `request_id` compatibility fields remain.

In encrypted mode the complete logical frame is protected, including correlation and body. Server-selected plaintext business data has neither confidentiality nor integrity; authenticated control messages still use Noise. TCP adds a bounded record length. UDP carries one record per datagram. KCP fragments/retransmits the record and preserves message boundaries. The C ABI layout is unchanged by this frame cleanup, but both peers' native libraries must be updated together; passing the local ABI check does not establish remote wire compatibility.

Raw UDP is intentionally unreliable and unordered. KCP is reliable and ordered but does not supply security itself; RNet's Noise layer is above KCP. Event and send queues, handshake state, KCP buffers, frame sizes, and replay windows are bounded.

## Repository layout

- `crates/rnet-core`: errors, lifecycle, handles, event queue, and buffer ownership.
- `crates/rnet-protocol`: logical frame and Protobuf helpers.
- `crates/rnet-security`: Noise handshake, stateful/stateless encryption, and replay window.
- `crates/rnet-transport`: runtime/state orchestration plus separate TCP, UDP,
  KCP, secure transport, cookie, and metrics modules.
- `crates/rnet-game`: game-facing Rust facade, authenticated join metadata, and opaque payload envelope.
- `crates/rnet-observe`: bounded logger.
- `crates/rnet-ffi`: stable C ABI split by runtime, endpoint, session, events,
  observation, and handle registry responsibilities.
- `include`: the stable C ABI header.
- `cpp`: a small `rnet.hpp` umbrella over typed C++11 headers in `cpp/rnet`.
- `go/rnet`: Go SDK split by config, runtime, endpoint, session, event,
  observation, and keypair responsibilities; `native.h` owns the cgo shims.
- `csharp/RNet`: .NET 8 game SDK split by configuration, endpoints, events, metrics,
  keys and native lifetimes; `csharp/RNet.Smoke` exercises the actual shared library.
- `fuzz`: frame, security-control, cookie/preflight, KCP, game-wire, and FFI configuration fuzz targets.

See [Production deployment](docs/production-deployment.md), the current [game qualification record](docs/game-production-qualification.md), [SECURITY.md](SECURITY.md), [dependency-review.md](docs/dependency-review.md), and [adversarial-review.md](docs/adversarial-review.md) before production exposure.

[Release evidence](docs/release-evidence.md) provides a serial, memory-guarded gate
runner and package provenance. Clean-source reports bind logs and SDK checks to
one revision; they do not replace final target-environment qualification.

[Independent game probe](docs/distributed-game-probe.md) runs separate authenticated
server and client processes over TCP/UDP/KCP. The SDK package includes the executable;
reports distinguish offered load, admission, actual echoes, backpressure and RTT samples.
Local multi-process checks are not a target-machine capacity or long-soak result.

[Game operations](docs/game-operations.md) includes actual-metric collection contracts,
tested example alerts and upgrade/rollback procedures. Fill the
[capacity/SLO acceptance template](docs/game-capacity-template.md) for each target deployment;
example thresholds are not production guarantees. `make check` also requires `promtool`
(override its path with `PROMTOOL`) to validate the shipped rules offline.

## License

RNet is licensed under the [MIT License](LICENSE).


GitHub Packages 已发布 `0.1.0-rc.1`：[NuGet / OCI 接入说明](docs/github-packages.md)。
两个包当前为 private，安装需要包读取权限和认证；现有 Release SDK 下载方式保持不变。
