"""Immutable version publication; a retry reconciles remote bytes, never overwrites them.

The owner must serialize publishers: OCI tags offer no portable atomic compare-and-swap.
Digest references are immutable; a version tag must not be changed by another writer.
"""
import copy


def publication_plan(registry, expected):
    """Read both registries before any write; authorization/IO errors are not absence."""
    result = {}
    for kind, digest in expected.items():
        actual = registry.digest(kind)
        if actual is not None and actual != digest:
            raise ValueError(kind + ' version conflicts with approved bytes; refusing overwrite')
        result[kind] = 'missing' if actual is None else 'identical'
    return result


def publish_packages(registry, expected, checkpoint):
    """After approval, publish missing formats and verify remote bytes individually.

    checkpoint receives serializable progress even after ambiguous failures. Never
    delete a completed format or retry a write blindly; rerun with the same bytes.
    """
    progress = {'status': 'incomplete', 'verified': {}}
    try:
        publication_plan(registry, expected)
        for kind, digest in expected.items():
            # Re-read just before the write, including versions absent in the plan.
            actual = registry.digest(kind)
            if actual is not None and actual != digest:
                raise ValueError(kind + ' changed since preflight; refusing overwrite')
            if actual is None:
                registry.upload(kind)
            if registry.digest(kind) != digest:
                raise ValueError(kind + ' remote read-back does not match approved bytes')
            progress['verified'][kind] = digest
            checkpoint(copy.deepcopy(progress))
        progress['status'] = 'complete'
        checkpoint(copy.deepcopy(progress))
        return progress
    except Exception:
        checkpoint(copy.deepcopy(progress))
        raise
