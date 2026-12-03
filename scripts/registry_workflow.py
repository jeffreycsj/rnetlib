#!/usr/bin/env python3
"""Fixed resource-supervised registry gates for the manually approved workflow."""
import os
from pathlib import Path
import re
import sys

from evidence_source import sha256
from registry_packages import ROOT, validate_version
from release_evidence import run_command


def command(operation, env):
    """Build argv only from validated identifiers; credentials stay in the environment."""
    if operation == 'build':
        version = env['VERSION']
        validate_version(version)
        for key, width in [('SDK_COMMIT', 40), ('SDK_SHA256', 64)]:
            if not re.fullmatch('[0-9a-f]{'+str(width)+'}', env[key]):
                raise ValueError('invalid '+key)
        return [sys.executable, '-B', 'scripts/build_registry_packages.py',
                '--sdk', 'target/registry-sdk/linux-x86_64.tar.gz', '--version', version,
                '--commit', env['SDK_COMMIT'], '--sha256', env['SDK_SHA256'],
                '--output', 'target/registry-candidate']
    if operation not in ('plan', 'publish'):
        raise ValueError('expected build, plan or publish')
    receipt = (env['RECEIPT_SHA'] if operation == 'publish' else
               sha256(ROOT/'target/registry-candidate/packages.json'))
    if not re.fullmatch('[0-9a-f]{64}', receipt):
        raise ValueError('invalid receipt SHA256')
    result = [sys.executable, '-B', 'scripts/publish_registry_packages.py',
              '--packages', 'target/registry-candidate', '--receipt-sha256', receipt,
              '--evidence', 'target/registry-'+('plan' if operation == 'plan' else 'publication')]
    if operation == 'publish':
        binding = env['APPROVED_BINDING']
        if not re.fullmatch('[0-9a-f]{64}', binding):
            raise ValueError('invalid approved binding')
        result += ['--publish', '--archive-release', '--approved-binding', binding]
    return result


if __name__ == '__main__':
    if len(sys.argv) != 2:
        raise SystemExit('usage: registry_workflow.py build|plan|publish')
    operation = sys.argv[1]
    argv = command(operation, os.environ)
    raise SystemExit(run_command(ROOT, Path('target/registry-supervision')/operation,
                                 'registry-'+operation, argv, require_clean=True, timeout=1800))
