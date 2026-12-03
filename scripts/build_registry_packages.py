#!/usr/bin/env python3
"""Wrap an explicitly identified Release SDK; never publish or rebuild its binaries."""
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from archive_io import no_symlinks, regular_file
from evidence_source import sha256, source_snapshot
from registry_packages import (ORAS_VERSION, REPOSITORY, ROOT, SDK_NAME,
                               stage_nuget, unpack_sdk, validate_version, validate_packager_source, validate_oras_tool, write_nuspec)


def run(command, **kwargs):
    subprocess.run(list(map(str, command)), check=True, **kwargs)


def build(args):
    validate_version(args.version)
    output = no_symlinks(args.output)
    if output.exists():
        raise FileExistsError('output already exists; refusing to replace versioned artifacts')
    packager = source_snapshot(ROOT)
    publishable_wrapper = validate_packager_source(packager, allow_dirty=args.allow_dirty_development)
    validate_oras_tool(args.oras)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='registry-stage-', dir=output.parent) as directory:
        work = Path(directory)
        # Snapshot caller-owned input once so all subsequent formats use identical bytes.
        archive = work / SDK_NAME
        shutil.copyfile(regular_file(args.sdk), archive)
        sdk, source = unpack_sdk(archive, args.sha256, args.commit, work / 'sdk')
        stage_nuget(sdk, work / 'nuget', args.version, args.commit, args.sha256)
        native = sdk / 'lib/librnet.so'
        dynamic = subprocess.check_output(['readelf', '-d', str(native)], text=True)
        versions = subprocess.check_output(['readelf', '--version-info', str(native)], text=True)
        requirements = {'platform': 'linux-x64', 'libc': 'glibc',
                        'needed': sorted(set(re.findall(r'\(NEEDED\).*?\[(.*?)\]', dynamic))),
                        'symbol_versions': sorted(set(re.findall(r'Name: ((?:GLIBC|GCC)_[0-9.]+)', versions)))}
        if not requirements['needed'] or not requirements['symbol_versions']:
            raise ValueError('could not establish native shared-library requirements')
        (work / 'nuget/payload/native-requirements.json').write_text(json.dumps(requirements, indent=2)+'\n')
        write_nuspec(work/'nuget', args.version, args.commit)
        ready = work / 'ready'; ready.mkdir()
        run([args.dotnet, 'pack', work / 'nuget/RNet.Game.csproj', '-c', 'Release',
             '--configfile', work / 'nuget/NuGet.Config', '-o', ready,
             '-p:PackageVersion='+args.version, '-p:RepositoryCommit='+args.commit,
             '-p:NuGetAudit=false'], cwd=work)
        nupkg = ready / f'RNet.Game.{args.version}.nupkg'
        if not nupkg.is_file():
            raise ValueError('NuGet pack did not produce the expected version')
        shutil.copyfile(archive, ready / SDK_NAME)
        (ready / (SDK_NAME+'.sha256')).write_text(args.sha256+'  '+SDK_NAME+'\n')
        # SOURCE_DATE_EPOCH convention: use the source commit time, not a new wall-clock
        # timestamp on each retry. This is a reproducible payload wrapper, not a run log.
        epoch = int(subprocess.check_output(['git', '-C', str(ROOT), 'show', '-s', '--format=%ct', args.commit]))
        created = datetime.fromtimestamp(epoch, timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
        annotations = {'org.opencontainers.image.source': REPOSITORY,
                       'org.opencontainers.image.revision': args.commit,
                       'org.opencontainers.image.version': args.version,
                       'org.opencontainers.image.created': created,
                       'org.opencontainers.image.licenses': 'MIT',
                       'org.opencontainers.image.description': 'RNet Linux x86_64 SDK artifact (not a runnable container); production candidate.'}
        command = [args.oras, 'push', '--oci-layout', str(ready/'oci')+':'+args.version,
                   '--artifact-type', 'application/vnd.rnet.sdk.v1', '--export-manifest', ready/'oci-manifest.json']
        for key,value in annotations.items(): command.extend(['--annotation', key+'='+value])
        command.extend([SDK_NAME+':application/gzip', SDK_NAME+'.sha256:text/plain'])
        run(command, cwd=ready)
        manifest_digest = 'sha256:'+sha256(ready/'oci-manifest.json')
        receipt = {'schema': 1, 'version': args.version, 'repository': REPOSITORY,
                   'source': source, 'sdk_sha256': args.sha256, 'native_requirements': requirements,
                   'nuget': {'file': nupkg.name, 'sha256': sha256(nupkg)},
                   'oci': {'reference': 'ghcr.io/jeffreycsj/rnetlib-sdk:'+args.version,
                           'digest': manifest_digest, 'oras_version': ORAS_VERSION},
                   'packager_source': packager, 'publishable_wrapper': publishable_wrapper,
                   'scope': 'local wrapping only; installation and publication are separate checks'}
        (ready/'packages.json').write_text(json.dumps(receipt, sort_keys=True, indent=2)+'\n')
        if packager != source_snapshot(ROOT):
            raise ValueError('packager source changed during build')
        ready.rename(output)
    print(json.dumps(receipt, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--allow-dirty-development', action='store_true', help='Local validation only; receipt explicitly disallows publication')
    parser.add_argument('--sdk', type=Path, required=True)
    parser.add_argument('--sha256', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--version', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--dotnet', default=os.environ.get('DOTNET','dotnet'))
    parser.add_argument('--oras', default=os.environ.get('ORAS','oras'))
    args = parser.parse_args()
    try: build(args)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(f'Package preparation failed: {error}') from None


if __name__ == '__main__': main()
