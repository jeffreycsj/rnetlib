#!/usr/bin/env python3
"""Verify a manifest-only Snow fork; updating pins requires upstream patch review."""
import hashlib
import json
from pathlib import Path

ARCHIVE = '599b506ccc4aff8cf7844bc42cf783009a434c1e26c964432560fb6d6ad02d82'
INVENTORY = 'f98199145b4a58ed380947dda097f193dba2135b8b5212a343f5d7cae23dd9fc'


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify(directory):
    directory = Path(directory)
    try:
        paths = list(directory.rglob('*'))
        if directory.is_symlink() or any(p.is_symlink() for p in paths):
            raise ValueError('Snow provenance must not follow symlinks')
        inventory = directory / 'upstream-manifest.json'
        if digest(inventory) != INVENTORY:
            raise ValueError('Snow upstream inventory changed without pin review')
        data = json.loads(inventory.read_text())
        if data['archive_sha256'] != ARCHIVE:
            raise ValueError('unexpected Snow release archive')
        permitted = set(data['files']) | {'Cargo.toml', 'UPSTREAM.md', 'upstream.Cargo.lock',
                                          'upstream-manifest.json', 'DALEK-LICENSE'}
        actual = {p.relative_to(directory).as_posix() for p in paths if p.is_file()}
        if actual != permitted:
            raise ValueError('Snow file inventory differs from the reviewed import')
        for relative, expected in data['files'].items():
            if digest(directory / relative) != expected:
                raise ValueError(f'Snow upstream file changed: {relative}')
        original = (directory / 'Cargo.toml.upstream').read_text()
        patched = original.replace('[package]\n', '[package]\npublish = false\n', 1)
        patched = patched.replace('name = "snow"', 'name = "rnet-snow"', 1)
        patched = patched.replace('version = "0.10.0"', 'version = "0.1.0"', 1)
        patched = patched.replace('[dependencies.curve25519-dalek]\nversion = "4.1.3"',
                                  '[dependencies.curve25519-dalek]\nversion = "5.1.0"')
        if (directory / 'Cargo.toml').read_text() != patched:
            raise ValueError('Snow manifest exceeds the approved identity/dependency patch')
        sentinel = ('# Advisory sentinel for the upstream identity, not a build graph.\nversion = 3\n\n'
                    '[[package]]\nname = "snow"\nversion = "0.10.0"\n'
                    'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
                    f'checksum = "{ARCHIVE}"\n')
        if (directory / 'upstream.Cargo.lock').read_text() != sentinel:
            raise ValueError('Snow advisory sentinel lost its upstream identity')
        if digest(directory / 'DALEK-LICENSE') != data['dalek_license_sha256']:
            raise ValueError('patched dalek license notice changed')
    except (OSError, KeyError, json.JSONDecodeError) as error:
        raise ValueError(f'incomplete Snow provenance: {error}') from error


if __name__ == '__main__':
    verify(Path(__file__).resolve().parents[1] / 'vendor/rnet-snow')
    print('Verified Snow sources and manifest-only patch')
