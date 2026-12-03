#!/usr/bin/env python3
"""Verify the exact reviewed Snow manifest and contributory-DH source patch."""
import hashlib
import json
from pathlib import Path

ARCHIVE = 'dd7f01aca7063954ab1efe91709da064b8f069ca38324e163472b29c6a2ea445'
INVENTORY = 'c1ce7d2bda74a1f8f003d5304b88c7c1dba1514ee0223d814edb8ae3ac24b595'

# Reviewed delta: reject all-zero X25519 shared secrets before copying them out.
# Keep the immutable upstream inventory so the original source remains auditable.
PATCHED_SOURCES = {"src/resolvers/default.rs": "13cfad3e40cd8cde421b43761cae055ac8af1d58e6ad641decaa347c57ff24ca"}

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
            if digest(directory / relative) != PATCHED_SOURCES.get(relative, expected):
                raise ValueError(f'Snow upstream file changed: {relative}')
        original = (directory / 'Cargo.toml.upstream').read_text()
        patched = original.replace('[package]\n', '[package]\npublish = false\n', 1)
        patched = patched.replace('name = "snow"', 'name = "rnet-snow"', 1)
        patched = patched.replace('version = "0.10.2"', 'version = "0.1.0"', 1)
        patched = patched.replace('[dependencies.curve25519-dalek]\nversion = "5.1"',
                                  '[dependencies.curve25519-dalek]\nversion = "5.1.0"')
        if (directory / 'Cargo.toml').read_text() != patched:
            raise ValueError('Snow manifest exceeds the approved identity/dependency patch')
        sentinel = ('# Advisory sentinel for the upstream identity, not a build graph.\nversion = 3\n\n'
                    '[[package]]\nname = "snow"\nversion = "0.10.2"\n'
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
    print('Verified Snow source pins, manifest edits and contributory-DH patch')
