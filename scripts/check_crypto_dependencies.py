#!/usr/bin/env python3
"""Fail closed if actual main, fuzz or consumer graphs undo the dalek fix."""
import json
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REGISTRY = 'registry+https://github.com/rust-lang/crates.io-index'


def patched(value):
    # Only stable, simple minimum/exact requirements are reviewed by this guard.
    match = re.fullmatch(r'[\^=]?(\d+)\.(\d+)\.(\d+)', value)
    return match is not None and tuple(map(int, match.groups())) >= (5, 1, 0)


def validate(metadata, root=ROOT):
    packages = metadata['packages']
    expected = (Path(root) / 'vendor/rnet-snow/Cargo.toml').resolve()
    dalek = [p for p in packages if p['name'] == 'curve25519-dalek']
    if not dalek or any(not patched(p['version']) or p['source'] != REGISTRY for p in dalek):
        raise ValueError('crypto graph must use released registry dalek >=5.1.0 only')
    if any(p['name'] == 'snow' for p in packages):
        raise ValueError('unpatched upstream Snow remains in the crypto graph')
    for name in ('rnet-snow', 'rnet-security'):
        found = [p for p in packages if p['name'] == name]
        if len(found) != 1:
            raise ValueError(f'expected exactly one {name}')
        package = found[0]
        deps = [d for d in package['dependencies'] if d['name'] == 'curve25519-dalek']
        if len(deps) != 1 or not patched(deps[0]['req']):
            raise ValueError(f'{name} must require patched dalek, not just lock it')
        if name == 'rnet-snow':
            if package['source'] is not None or Path(package['manifest_path']).resolve() != expected:
                raise ValueError('Snow must resolve to the reviewed local copy')
            if package.get('id') in metadata.get('workspace_members', []):
                raise ValueError('upstream Snow benchmark deps must stay outside the workspace')
        else:
            aliases = [d for d in package['dependencies'] if d['name'] == 'rnet-snow' and d.get('rename') == 'snow']
            if len(aliases) != 1 or not aliases[0].get('path') or Path(aliases[0]['path']).resolve() != expected.parent:
                raise ValueError('security must use a direct Snow path dependency, not a root-only patch')


def inspect(manifest, *, locked=True):
    command = ['cargo', 'metadata', '--format-version', '1', '--manifest-path', str(manifest)]
    if locked:
        command.append('--locked')
    else:
        # A consumer may rewrite the copied SDK lock, but must resolve from the prepared cache.
        command.append('--offline')
    metadata = json.loads(subprocess.check_output(command, text=True))
    validate(metadata)
    return metadata


def validate_fuzz_alignment(runtime, fuzz):
    """ASan must exercise the production cipher implementations, not newer fuzz-only ones."""
    names = {'rnet-snow', 'curve25519-dalek', 'ring', 'aes', 'aes-gcm',
             'chacha20', 'chacha20poly1305', 'sha2', 'blake2'}
    def versions(metadata):
        return {(p['name'], p['version'], p.get('source')) for p in metadata['packages']
                if p['name'] in names}
    if versions(runtime) != versions(fuzz):
        raise ValueError('fuzz and runtime crypto versions differ; align both lockfiles before qualification')


def main():
    from check_snow_source import verify
    verify(ROOT / 'vendor/rnet-snow')
    graphs = []
    for manifest in (ROOT / 'Cargo.toml', ROOT / 'fuzz/Cargo.toml'):
        graphs.append(inspect(manifest))
        print(f'Verified crypto graph: {manifest}')
    validate_fuzz_alignment(*graphs)


if __name__ == '__main__':
    main()
