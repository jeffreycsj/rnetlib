# Snow provenance and patch boundary

Source: crates.io `snow` **0.10.0**, <https://github.com/mcginty/snow>.
Release archive SHA-256: `599b506ccc4aff8cf7844bc42cf783009a434c1e26c964432560fb6d6ad02d82`.
Upstream commit: `4bb43f50370bdb3e8b1b57814ac662864db2704f`.
`LICENSE-MIT` and `LICENSE-APACHE` preserve the upstream notices.

All shipped Rust sources, tests, vectors, benchmarks, build script and upstream
configuration files are byte-identical to that archive. Original normalized
`Cargo.toml` and release `Cargo.lock` are retained as `Cargo.toml.upstream` and
`Cargo.lock.upstream`: these are historical provenance, not active dependencies.
`upstream-manifest.json` hashes the imported files; `scripts/check_snow_source.py`
pins this inventory and verifies the exact permitted active-manifest edits:

- local package name `rnet-snow`, version `0.1.0`, `publish = false`;
- minimum `curve25519-dalek` version **5.1.0** instead of 4.1.3.

No cryptographic Rust code, Noise pattern, resolver, algorithm or wire behavior
is patched. RNet uses the unchanged `snow` dependency alias and library name.
The direct path dependency works for external Cargo consumers without root-only
patches, compiler flags or a raised MSRV. Both Snow and dalek 5.1.0 support Rust
1.85. The fork is excluded from workspace members: upstream benchmark dev deps
include x25519-dalek 2.x, which would reintroduce dalek 4.x in resolution.
Do not run the upstream manifest's dev/bench targets as part of RNet qualification;
its sources remain for comparison, not a claim that the upstream suite was run.
RNet validates standard vectors, real handshake/transport paths, fuzz boundaries
and separate consumers using the patched dependency graph.

[RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html)
affects AVX-512 Edwards/Ristretto multiplication; the advisory explicitly excludes
X25519 x-only arithmetic used here. That scope is not an advisory waiver. Main,
fuzz and independent consumer graphs must not resolve affected dalek releases.
`DALEK-LICENSE` preserves the BSD-3-Clause notice shipped with dalek 5.1.0; refresh
it together with the resolved version on upgrades.

`upstream.Cargo.lock` is a single-package registry-identity sentinel for Snow
0.10.0, scanned in addition to the actual main/fuzz graphs. Renaming a local
package must not hide future upstream advisories. The preserved historical lock
is not used as an advisory sentinel because its obsolete transitive versions are
not RNet's actual graph. No advisory ignore or license exception is introduced.

Maintenance: review upstream fixes and new advisories, retain exact source diffs
and hashes, rerun the source/graph guards and cryptographic/consumer tests, and
replace this fork with a supported upstream release when available. The local
copy is not an independent security audit. SDK packaging ships these notices,
provenance and the advisory sentinel.
