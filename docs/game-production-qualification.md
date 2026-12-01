# Game production qualification record

This record separates repository qualification from target-environment certification.

## Current release status (2026-12-01)

**Candidate, not target-environment certified. All nine local repository qualification
gates passed on clean commit `c053533b85dfe6aa031f6a9a8a1f8406a498de3c`.**
The 2026-11-30 run used strict resource limits and `suite --release`; its summary is
`passed`, not a dirty-worktree development result. Hosted qualification, approved
Release archival, real-game acceptance and independent security review remain
unverified. Target weak-network tests and 24–72 hour soak remain the final stage.

This record applies only to that commit and exact SDK. Later source/dependency changes
require new qualification; historical CI and local passes do not transfer automatically.
The documentation below was written after the run and is not in its source fingerprint
or packaged documentation. No runtime, SDK, build configuration or test changed in this
recording update. See the [migration record](single-current-api.md) for earlier checks.

Linux guard-page ABI checks do not qualify other operating systems. Managed integration evidence
is limited to Linux x86_64 / .NET 8, not Windows, macOS, Unity/IL2CPP or mobile. Target capacity and
long-term stability remain unmeasured; short loopback probes are not substitutes.

## Clean local qualification (2026-11-30; verified 2026-12-01)

All nine gates passed: `check` (including Loom and Rust/C/C++11/Go/C# consumers),
`go-race`, `msrv`, `fuzz-build`, `fuzz-asan`, `miri`, `supply-chain`, `package`, and
`package-smoke`. ASan covered six short campaigns; Miri covered core/protocol only.
MSRV was Rust 1.85. Main/fuzz dependency graphs and the vendored Snow/KCP upstream
identities passed the existing audit policy. No advisory waiver was added.

- Run ID: `f6a30812-5640-4ab2-a779-175a4ba2644e` (local UUID, not a GitHub run).
- Source SHA256: `1ed38d1e7c80d437fdd6c34d0391182d7438c3fb9eb955709aab0e424657436d`.
- Root lock SHA256: `7540aa9664b51547c92e3c151ff4def33fe1dacaa2547e4b33b94440346cff41`.
- SDK archive SHA256: `ba9675479da16d427e0cb24b36d7ccdbb97257bf38c6bac9b8ff44479fffb82e`.
- SDK manifest SHA256: `dba87fed6073f1f25c34c22de5d1a5f67c17a2579f125fc8eb4c3a4d610ecd80`.

All reports have identical clean before/after identities and a common run ID. Log and
environment hashes were rechecked, and package/package-smoke bind the same SDK.
Original reports: `target/release-evidence/20261130-c053533-clean-retry1/`.
The copied SDK, reports and checksum inventory are retained locally under
`target/release-candidates/20261130-c053533/`; these ignored files are not a permanent
Release archive. The earlier memory-limited failure remains separately recorded in
`target/release-evidence/20261130-c053533-clean/` and was not rewritten as a pass.

GitHub push/qualification run queries returned HTTP 403 during the 2026-12-01 check;
remote status could not be established. An empty commit-status list does not establish
Actions success or absence. No hosted workflow, approval configuration, tag, Release,
target weak-network injection or long soak was initiated by this verification.

## Ordinary CI verification (2026-11-25)

[Run 45579973608, attempt 1](https://github.com/jeffreycsj/rnetlib/actions/runs/45579973608)
passed all eight jobs: Python 3.10/3.14 compatibility, Linux SDK checks, Rust MSRV,
supply-chain, Loom, ASan fuzz smoke and Miri. The Linux job passed documentation,
Clippy, workspace tests, independent Rust consumption, C/C++/Go/C# integration,
Go race, ABI checks, packaging and extracted-package smoke before upload.
The two Python jobs each passed 109 script tests.

The [Linux job](https://github.com/jeffreycsj/rnetlib/actions/runs/45579973608/job/139087515947)
reported `dirty: false`, source SHA256
`8a14a170d86652145a9b05e1d4ebde86eee7dd1d4fe015258b0db9b3e96b984f`, and SDK
manifest SHA256 `058c7ec706a54b7593b042ca635d0671ec8d9329781709e5632213b0be2556a1`.
[Artifact 15006368176](https://github.com/jeffreycsj/rnetlib/actions/runs/45579973608/artifacts/15006368176)
has GitHub ZIP SHA256 `fe3d62fcc7995f5a380643e2c9a2fef03371eaef143856d27dc995981163da7b`;
this identifies the outer artifact ZIP, not the enclosed SDK tarball. Its scheduled
expiry is 2026-12-09 09:01:53 UTC; it is not a permanent Release attachment.

This run used the ordinary CI resource budget. It is not the strict nine-gate
`release-qualification` suite, a long fuzz campaign, target soak or an independent
security audit. Final qualification, approved permanent archival and target tests
remain required. This documentation update was written after the verified commit.

## Development verification (2026-10-28): external Rust KCP consumers

The serial suite `rust-consumer-kcp-20261028` passed all nine gates: `check`,
`go-race`, `msrv`, `fuzz-build`, `fuzz-asan`, `miri`, `supply-chain`, `package`,
and `package-smoke`. These are fresh checks after replacing the profile-dependent
upstream KCP with an isolated, explicitly wrapping direct dependency. Public API,
ABI and wire remain unchanged. The upstream MIT license/provenance ship in the SDK.

`check` now includes a genuinely independent Rust consumer workspace in default test
and checked release builds. Additional KCP tests cover signed/unsigned clock and
sequence rollover, selective ACK, fragmentation, loss, retransmission and queue drain.
The ten all-features KCP tests and fifty script tests passed. Optional KCP features
also passed strict Clippy and Rust 1.85 checks separately before the full suite.
Six ASan targets ran ten-second campaigns with a 2 GiB RSS limit and no leak-check
override. Miri remains limited to core/protocol. Both dependency graphs and the
original vendored `kcp 0.6.0` identity were audited; existing duplicate-version
warnings remain visible. No security advisory or additional license waiver was added.

All nine gates have identical before/after source identities:

- Revision: `7c118895301f9b7d124de1682f757cdb0600834b`, with local modifications.
- Source SHA256: `0f491ffd52f9a1d9abc1b9ec459534ae58be72b10021b22c1858ee9fb10da7a5`.
- Root lock SHA256: `3919f5fc1b1b16deb95e310dc75e45c72d6eb7b712c69a4a8b3e943c601fda69`.
- Linux x86_64 archive SHA256: `230e69929c2906d42e9258192c8936d7232a350058f8429f7f2cb2483b8e221c`.
- Package manifest SHA256: `123015b0b7aaaf6f3a6493d9c59b5f4061f93ae4103d511b83d3f7139a7f2926`.

Reports and logs: `target/release-evidence/rust-consumer-kcp-20261028/` (local ignored
outputs, not permanent CI evidence). The suite intentionally returns `incomplete`
because the snapshot is dirty; no gate command failed and no source changed during
the suite. This qualification entry and final spec/review notes were written afterwards
and are not in the tested fingerprint or packaged documentation. No code, test or
build configuration was changed after the suite. The previous generated SDK was
preserved at `/tmp/rnet-kcp-package-backup.adtRbz` before rebuilding the candidate.

No commit/push, remote CI, deployment, target long soak/weak-network matrix or
independent third-party security audit was performed. The earlier profile workaround
described below is historical and has been removed from both workspaces.

## Historical development verification (2026-10-26)

The serial suite `pre-soak-20261026-candidate` passed `check`, `go-race`, `msrv`,
`fuzz-build`, `fuzz-asan`, `miri`, `supply-chain`, `package` and `package-smoke`.
`check` includes strict Clippy, workspace/doc tests, Loom, ABI, C, C++11, Go and
C# integration, generated-header consistency and monitoring-rule tests. ASan ran all
six targets for ten seconds each with a 2 GiB RSS limit; no local leak-check override
was applied. Miri covered only `rnet-core` and `rnet-protocol`. MSRV used Rust 1.85.0.
These are bounded local checks, not a long fuzz campaign or capacity measurement.

The dependency gate first rejected Tokio 1.53.1 under RUSTSEC-2026-0386. Both lockfiles
and the manifest minimum were updated to patched 1.53.3 without an advisory waiver.
ASan then exposed a fuzz-profile mismatch in KCP's wrapping subtraction; explicit
profile defaults restored the existing KCP-only exception while retaining checks for
RNet. The saved failing input replayed successfully, followed by the full six-target pass.
Fresh audit scanned 128 root-lock dependencies; an additional
`cargo audit --file fuzz/Cargo.lock --deny warnings` scanned 115 fuzz-lock dependencies
without warnings. Duplicate-version warnings from `cargo deny` remain visible.

Every gate recorded the same before/after source fingerprint and revision:

- Revision: `b05e93a8a7d9c9b187be94e86eacb3992845e7f0`, with local modifications.
- Source input SHA256: `ffca1d3fbcae4f1e2bb71aecec6dccc6f25a71b7b7539c4cd7912dcdeea318fc`.
- Root lockfile SHA256: `dcb9a9f33bc9e3ae9b4db79748b779982cf9073f9c40e4a320f56d281591a9be`.
- Linux x86_64 archive SHA256: `7b382703a2f6f7308ab7663486dda19e41cf950ceca4cc40848faae0d30ec8b1`.
- Package manifest SHA256: `fbd4aefefd2b1ea38a9d947ae486d8262b800c93907f30605ed3202509d9ab3f`.

Package smoke exercised the actual extracted archive, including its independent probe,
monitoring examples and multilanguage SDK. Local reports/logs reside under
`target/release-evidence/pre-soak-20261026-candidate/`; the original audit/fuzz failures
remain in separate earlier records. These ignored local files are not a permanent CI archive.
The suite summary is deliberately `incomplete` because the tested tree was dirty, not
because any of its nine gate commands failed. This qualification entry was written after
the suite and is not part of the fingerprint or packaged documentation above.

No target-machine weak-network matrix, 24–72 hour soak, independent security audit,
remote CI run, production deployment or release commit was performed in this increment.

## Historical evidence (not current-HEAD qualification)

## Repository gates

- The subsequent established-TCP diagnostics increment preserves local close phase/cause without
  changing status codes or the game ABI. Tests cover real EOF, corrupted framing and lost rekey
  acknowledgements, concurrent close winners, bounded UTF-8 allocations, and byte-budget fallback
  that preserves lifecycle identity/status. Final serial workspace/Clippy gates pass, as do the
  three new queue tests under pinned Miri. Go/cgo verification now forces rebuild/test execution
  (`-a -p 1 -count=1`), including race, because Go does not track external native archives in its
  build cache. This change does not replace the final target soak.

- The 2026-09-23 game SDK review added a Linux x86_64 / .NET 8 C# facade and poll-driven game
  latency summaries, and fixed native/Go logger teardown deadlocks and Go native-TLS diagnostics.
  Strict Clippy, serial workspace tests, C++11, Go/race, Loom, ABI checks and C# checks pass locally.
  C# also passes against the actual packaged managed/native binaries, including all three
  transports, live security changes, recovery, version selection, sampled telemetry, wrong-key
  rejection, logger reentry and managed ownership. See [the review](game-library-review.md) for
  remaining limitations. ASan/Miri and short traffic measurements below are retained evidence
  from the preceding qualification, not campaigns repeated for this SDK change.

- Rust formatting, strict workspace Clippy, all workspace targets, structure limits, release ABI
  exports, C++11 final-link smoke tests, Go/cgo tests, and Go race tests pass.
- The Linux x86_64 SDK package was regenerated with its SHA256 manifest. Both shipped C++11 game
  examples compile against the packaged headers/static library and complete their loopback smoke
  flows. It also includes a prebuilt, hash-reporting game-soak probe and runner that works without
  the source tree, plus the game guide and this qualification record.
- All six fuzz targets (`control_parser`, `datagram_preflight`, `ffi_config`, `frame_parser`,
  `game_wire`, and `kcp_engine`) completed five-second, one-job, 1 GiB RSS-limited smoke campaigns
  with release arithmetic and AddressSanitizer on pinned `nightly-2026-09-21` / cargo-fuzz 0.13.2.
  The local sandbox forbids LeakSanitizer's ptrace operation, so this local run used
  `ASAN_OPTIONS=detect_leaks=0`; CI deliberately keeps the default leak check enabled. A newly
  found impossible future KCP ACK timestamp was preserved as a regression and is rejected before
  entering the pinned dependency.
- Miri executed all 26 tests in the pure `rnet-core` and `rnet-protocol` suites on the same pinned
  nightly with no undefined-behavior report. Nightly deprecation diagnostics also identified five
  atomic update calls. The future rename is suppressed at their narrow function boundaries because
  the replacement API would violate the declared Rust 1.85 MSRV.
- `cargo audit` scanned 104 locked dependencies without a reported advisory. `cargo deny check`
  passed advisories, licenses, bans, and sources; the known duplicate `getrandom`, `syn`, and
  `windows-sys` versions remain visible warnings.
- A bidirectional local three-second probe per transport used eight loopback clients, 256-byte
  payloads, and 100 sends per client per second. TCP and UDP each completed 2,248 client → server →
  client messages; KCP completed 2,240. All paths had zero duplicates, reorder/too-old observations,
  backpressure, closes, event drops, or protocol errors. TCP/UDP/KCP respectively observed
  7.0/12.6/7.4% process CPU and 3,588/3,852/3,860 KiB RSS on the recorded 48-core VM. Scheduled
  queue P99.9 was 1,098/1,870/1,099 µs, transport send-queue P99.9 was 1,286/684/2,048 µs, and event
  queue P99.9 was 1,032/1,752/3,064 µs. This is a smoke result, not a capacity claim.
- The soak harness verifies a bidirectional client/server echo, fails incomplete reliable drains,
  emits P99.9/max and bounded-queue/close-reason telemetry, and records the exact release probe and
  lockfile hashes.

## Tooling qualification and limits

- The host system toolchain remains unchanged. An isolated rustup installation under `/data/tmp`
  supplied pinned `nightly-2026-09-21`, Miri, rust-src, and cargo-fuzz 0.13.2 for the local evidence
  above. `make fuzz-asan-smoke` and `make miri-test` reproduce the repository commands on any host
  with that rustup toolchain and components installed.
- CI uses the same dated nightly and cargo-fuzz version. Its fuzz smoke retains the default
  AddressSanitizer leak detection and a 2 GiB per-process RSS limit; the local ptrace restriction is
  not encoded into repository defaults.
- The production send-admission gate is exercised with Loom across racing send/session-close and
  send/runtime-stop interleavings. `make loom-test` runs the same bounded model locally and in CI;
  deterministic concurrency regressions and Go race coverage remain enabled as separate layers.
- `snow` and the complete Noise/KCP integration have not received an independent third-party
  protocol audit.

## Final external gate

Do not label a target deployment certified until the release build completes the documented
24–72 hour TCP/UDP/KCP soak and `tc netem` loss, latency, jitter, duplication, and reorder matrix on
the actual kernel, hardware, network path, and application poll loop. Archive CPU, RSS, queue
gauges, close reasons, P95/P99/P99.9 latency, packet-quality counters, configuration, toolchain,
and package hash. Cross-instance recovery remains intentionally out of scope.
