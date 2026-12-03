# Snow provenance and patch boundary

Source: crates.io `snow` **0.10.2**, <https://github.com/mcginty/snow>.
Release archive SHA-256: `dd7f01aca7063954ab1efe91709da064b8f069ca38324e163472b29c6a2ea445`.
Upstream commit: `6c47288209f338c99dc4138f6bdb0513fd3cf620`.
`LICENSE-MIT` and `LICENSE-APACHE` preserve the upstream notices.

All shipped Rust sources, tests, vectors, build script and upstream
configuration files are byte-identical to that archive except the precisely pinned
`src/resolvers/default.rs` contributory-DH patch described below. Original normalized
`Cargo.toml` and release `Cargo.lock` are retained as `Cargo.toml.upstream` and
`Cargo.lock.upstream`: these are historical provenance, not active dependencies.
`upstream-manifest.json` hashes the imported files; `scripts/check_snow_source.py`
pins this inventory, the patched source hash, and the exact permitted active-manifest edits:

- local package name `rnet-snow`, version `0.1.0`, `publish = false`;
- minimum `curve25519-dalek` version **5.1.0** instead of the broader 5.1 requirement.

The X25519 default resolver rejects an all-zero shared secret in constant time
before copying output to its caller. This rejects low-order peer inputs that
remove the local private key's contribution. RFC 7748 noncanonical inputs are
still accepted modulo the field; a zero private input is clamped normally and
is not conflated with a zero shared secret. Normal Noise patterns and record
formats are unchanged; degenerate handshakes now fail with `Error::Dh`.
`rnet-security/tests/x25519_vectors.rs` covers low-order points, output preservation,
noncanonical aliases and the standard RFC vector. The source guard requires the
exact patched file hash and rejects removal or any additional mutation of the check.
RNet uses the unchanged `snow` dependency alias and library name.
The direct path dependency works for external Cargo consumers without root-only
patches or compiler flags. Snow 0.10.2 raises the minimum compiler to Rust 1.87;
RNet follows that requirement. The fork remains excluded from workspace members:
its optional algorithms and upstream development suite are not RNet's default
production feature graph. Preserved upstream tests support comparison, not a
claim that every upstream feature suite was run.
RNet validates standard vectors, real handshake/transport paths, fuzz boundaries
and separate consumers using the patched dependency graph.

[RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html)
affects AVX-512 Edwards/Ristretto multiplication; the advisory explicitly excludes
X25519 x-only arithmetic used here. That scope is not an advisory waiver. Main,
fuzz and independent consumer graphs must not resolve affected dalek releases.
`DALEK-LICENSE` preserves the BSD-3-Clause notice shipped with dalek 5.1.0; refresh
it together with the resolved version on upgrades.

`upstream.Cargo.lock` is a single-package registry-identity sentinel for Snow
0.10.2, scanned in addition to the actual main/fuzz graphs. Renaming a local
package must not hide future upstream advisories. The preserved historical lock
is not used as an advisory sentinel because its obsolete transitive versions are
not RNet's actual graph. No advisory ignore or license exception is introduced.

Maintenance: review upstream fixes and new advisories, retain exact source diffs
and hashes, rerun the source/graph guards and cryptographic/consumer tests, and
replace this fork with a supported upstream release when available. The local
copy is not an independent security audit. SDK packaging ships these notices,
provenance and the advisory sentinel.

The 0.10.2 import includes upstream's complete handshake checkpoint/restore fix
for RUSTSEC-2026-0626 (cipher key, nonce, and peer identity rollback). It also
checks output bounds before encryption. This is a new verified upstream import,
not a renamed 0.10.0 sentinel or an advisory ignore. The integration regression
`handshake_rollback` reproduced keystream reuse and leaked uncommitted identity
on the old import, then checks recovery and bidirectional transport on this one.
Upstream fix: https://github.com/mcginty/snow/commit/1727bba89f9b576d17db102811ad50da51ef6af2
