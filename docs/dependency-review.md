# Phase 2 dependency review

## Noise and cryptography

- `rnet-snow = 0.1.0` (dependency alias `snow`), MIT/Apache-2.0, is a pinned local copy of Snow 0.10.2 with dependency updates and an all-zero X25519 shared-secret rejection and implements Noise revision 34. [Provenance and exact patch](../vendor/rnet-snow/UPSTREAM.md) retain the upstream identity. The upstream Snow version is newer than the 0.9.5 stateful transport nonce-desynchronization security fix and the 0.9.6 PSK validation fix.
- `ring = 0.17.14`, ISC-style license, is used for HMAC cookie generation and OS randomness.
- `zeroize = 1.9.0`, MIT/Apache-2.0, clears Rust-owned static private-key buffers on drop.
- The selected handshake is `Noise_XX_25519_ChaChaPoly_BLAKE2s`. Server identity is meaningful only because the client pins the expected server public key; XX without out-of-band verification would not prevent an active attacker.
- `snow` is not claimed to have a completed formal audit. This is an explicit production qualification risk, not a hidden assumption.

## KCP

- `rnet-kcp = 0.1.0` is an isolated local fork of `kcp = 0.6.0` (MIT,
  `Matrix-Zhang/kcp`). [Provenance and patch scope](../vendor/rnet-kcp/UPSTREAM.md)
  preserve the archive hash and upstream identity. It is a direct dependency,
  not a root-only Cargo patch, and does not change the RNet API/ABI or wire format.
- The crate is isolated behind `KcpEngine`; RNet controls MTU 1200, 128/128 windows, 10 ms interval, nodelay, resend 2, and congestion-control disablement.
- The adapter has deterministic loss/reordering recovery coverage. End-to-end KCP additionally passes Noise handshake, explicit application authorization, 4096-byte message transfer, and shutdown tests.
- Each connection negotiates a random nonzero conversation in the authenticated-cookie preflight. RNet rejects stale conversations and impossible future/older-than-60-second ACK timestamps before they enter the dependency; saved fuzz input and signed-wrap boundary regressions cover both cases.
- Clock/sequence arithmetic now explicitly wraps; durations, counts and sizes do not.
  No KCP overflow-check exception remains in either workspace. The earlier profile
  workaround was insufficient for external Rust consumers, whose root profiles take
  precedence. `make rust-consumer-check` exercises a genuinely separate workspace
  in default test and checked release profiles, including loss and fragmentation.
- `make dependency-check` additionally scans the fork's pinned upstream identity
  using `vendor/rnet-kcp/upstream.Cargo.lock`. This advisory sentinel is not a full
  build graph: the main and fuzz scans cover the actual dependency graphs. A local
  rename does not remove the requirement to track upstream security fixes.
- Residual qualification gaps are long-duration sanitizer/fuzz campaigns, broad `tc netem`
  matrices, independent dependency review, and production tuning against target latency/bandwidth
  profiles. Short ASan campaigns exercise all six fuzz boundaries, while Miri covers the pure core
  and protocol crates rather than the complete Noise/KCP stack.

## Toolchain

- The workspace declares Rust 1.87 as its MSRV, and CI pins 1.87.0 for a locked, all-target compilation gate.
- The final local production gate recorded in the qualification reports used TencentOS Rust 1.96.0. Formatting and Clippy do not replace the system compiler or PATH.
- The historical dependency gate scanned 104 locked packages; that result does not qualify later lockfiles. Current checks and their source fingerprints must be recorded separately.

## Tokio safety update (2026-10-26)

The fresh dependency gate rejected Tokio 1.53.1 under
[RUSTSEC-2026-0386](https://rustsec.org/advisories/RUSTSEC-2026-0386.html).
The advisory concerns I/O ownership in the Unix `AsyncFd` constructors and a possible
use-after-free. No direct use of these constructors was found in RNet; this is not evidence
of an exploitable RNet packet path, nor a reason to waive a dependency safety advisory.

The workspace minimum and both the application and fuzz lockfiles now use Tokio 1.53.3,
a patched version. Raising the manifest minimum also prevents downstream Cargo consumers
from selecting the older affected versions when they do not use this repository's lockfile.
No advisory ignore entry or security-policy relaxation was added. Keep the original failed
gate as evidence and rerun compilation, transport/SDK tests and specialist gates against
the updated source. This dependency change is not target-environment certification.

The exact repository results, sanitizer/Miri scope, short transport probe, and final external gates
are recorded in [game-production-qualification.md](game-production-qualification.md).


## Dalek safety update (2026-11-30, historical baseline)

The fresh gate for `d2155c1` failed on
[RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html).
The affected operation is AVX-512 Edwards/Ristretto scalar multiplication; the
advisory explicitly excludes X25519 x-only arithmetic used by RNet and Snow.
This is not evidence of an exploitable RNet handshake, nor an advisory waiver.

The workspace and local Snow copy now require dalek >=5.1.0; main and fuzz locks
resolved 5.1.0 at that checkpoint. Rust 1.85 was retained then. Snow's Rust sources/build script/tests were
unchanged from its pinned release archive, and the import guard checks their
hashes plus the exact permitted manifest patch. The vendor is a direct path
dependency excluded from workspace members, so its upstream benchmark dev
requirements cannot reintroduce dalek 4.x into SDK/fuzz graphs.

`make check`, `make dependency-check`, packaging and the separate Rust consumer
validate the effective crypto graph; an upgraded lock alone or root-only Cargo
patch does not meet this contract. The dependency gate additionally scans Snow's
upstream registry identity even though the local package is renamed. SDK archives
carry MIT/Apache notices, the patched dalek BSD notice and origin metadata.
No security ignore, license exception or new cryptographic implementation is added.

Standard RFC 7748 vectors cover identity restoration and the actual Snow DH
resolver. Independent consumers exercise RNet's existing handshake/pin/encryption
regressions. The vendored upstream dev/benchmark suite is not included in this
claim. Updated-source validation must be recorded separately; pre-update passes
and the old SDK archive do not qualify this change.

## Snow rollback advisory (2026-12-02)

The refreshed gate rejected upstream Snow 0.10.0 under RUSTSEC-2026-0626.
A real regression reproduced cipher keystream reuse after a failed write and
uncommitted remote identity after malformed input. The fork is reimported from
verified crates.io Snow 0.10.2; the complete upstream rollback fixes are retained,
along with RNet's separately pinned all-zero X25519 shared-secret rejection.
Rust MSRV is now 1.87, including CI and qualification commands. Earlier 1.85
results above are historical. No advisory ignore was added; the upstream sentinel
now describes the actual 0.10.2 archive, and all source hashes were regenerated
from that verified archive before the minimal local patch.
See [upstream fix](https://github.com/mcginty/snow/commit/1727bba89f9b576d17db102811ad50da51ef6af2)
and [import provenance](../vendor/rnet-snow/UPSTREAM.md).
