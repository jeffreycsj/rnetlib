#!/usr/bin/env python3
"""Read-only package publication plan, or explicitly approved publish of the same bytes.

No version overwrite, release creation, package deletion or visibility change. Local
consumption is rerun before the plan/approval binding; use an approved clean checkout.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

from archive_io import inventory, no_symlinks, read_json, regular_file
from evidence_source import sha256, source_snapshot
from registry_packages import ROOT, REPOSITORY, SDK_NAME, ORAS_VERSION, validate_version, validate_packager_source
from registry_publication import publication_plan, publish_packages
from registry_remote import GitHubRegistries


def verify_inputs(directory, expected_receipt):
    """Verify immutable local files and both clean source identities before tool execution."""
    directory = no_symlinks(directory).resolve()
    inventory(directory)
    if sha256(regular_file(directory/'packages.json')) != expected_receipt:
        raise ValueError('package receipt differs from independent approved SHA256')
    receipt = read_json(directory/'packages.json')
    version = receipt['version']; validate_version(version)
    if receipt.get('repository') != REPOSITORY or receipt.get('publishable_wrapper') is not True:
        raise ValueError('receipt is not a publishable wrapper from this repository')
    validate_packager_source(receipt['source'])
    validate_packager_source(receipt['packager_source'])
    if source_snapshot(ROOT) != receipt['packager_source']:
        raise ValueError('publisher must run from the exact clean packager source')
    nuget = f'RNet.Game.{version}.nupkg'
    if (receipt['nuget']['file'] != nuget or sha256(regular_file(directory/nuget)) != receipt['nuget']['sha256']
            or sha256(regular_file(directory/SDK_NAME)) != receipt['sdk_sha256']
            or 'sha256:'+sha256(regular_file(directory/'oci-manifest.json')) != receipt['oci']['digest']
            or receipt['oci']['reference'] != 'ghcr.io/jeffreycsj/rnetlib-sdk:'+version
            or receipt['oci']['oras_version'] != ORAS_VERSION):
        raise ValueError('package bytes or destination differ from approved receipt')
    records = {name:sha256(regular_file(directory/name)) for name in sorted(inventory(directory))}
    binding = hashlib.sha256(json.dumps(records,sort_keys=True,separators=(',',':')).encode()).hexdigest()
    return receipt, binding


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--packages',type=Path,required=True)
    parser.add_argument('--receipt-sha256',required=True)
    parser.add_argument('--evidence',type=Path,required=True,help='New local evidence directory, retained after partial failure')
    parser.add_argument('--publish',action='store_true')
    parser.add_argument('--archive-release',action='store_true',help='After publication, attach immutable distribution evidence to the existing matching Release')
    parser.add_argument('--approved-binding',default='')
    parser.add_argument('--username',default=os.environ.get('GITHUB_ACTOR',''))
    parser.add_argument('--dotnet',default=os.environ.get('DOTNET','dotnet'))
    parser.add_argument('--oras',default=os.environ.get('ORAS','oras'))
    args=parser.parse_args()
    if args.archive_release and not args.publish: raise ValueError('--archive-release requires --publish')
    receipt,binding=verify_inputs(args.packages,args.receipt_sha256)
    if args.publish and args.approved_binding != binding:
        raise ValueError('publishing requires the exact binding from the reviewed read-only plan')
    evidence=no_symlinks(args.evidence); evidence.mkdir(parents=True,exist_ok=False)
    # Run trusted approved SDK consumers without giving them registry write credentials.
    env=dict(os.environ)
    for key in list(env):
        if 'TOKEN' in key or key.startswith('NuGetPackageSourceCredentials_'): env.pop(key)
    command=['python3','-B',str(ROOT/'scripts/check_registry_packages.py'),'--packages',str(args.packages.resolve()),
        '--sha256',receipt['sdk_sha256'],'--commit',receipt['source']['revision'],'--dotnet',args.dotnet,'--oras',args.oras]
    with (evidence/'consumption.log').open('w') as log:
        subprocess.run(command,env=env,stdout=log,stderr=subprocess.STDOUT,check=True,timeout=1800)
    if verify_inputs(args.packages,args.receipt_sha256) != (receipt,binding):
        raise ValueError('package inputs changed during consumption')
    from github_archive_http import GitHub
    from registry_archive import archive_publication, release_for_receipt
    api = GitHub(allow_write=args.archive_release)
    release_for_receipt(api, receipt)
    remote=GitHubRegistries(args.packages.resolve(),receipt,token=os.environ.get('GH_TOKEN',''),username=args.username,dotnet=args.dotnet,oras=args.oras)
    expected={'nuget':receipt['nuget']['sha256'],'oci':receipt['oci']['digest']}
    common={'schema':1,'version':receipt['version'],'binding':binding,'receipt_sha256':args.receipt_sha256,
        'sdk_source':receipt['source'],'packager_source':receipt['packager_source'],
        'consumption_log_sha256':sha256(evidence/'consumption.log'),
        'scope':'Registry byte publication and local consumption; not production qualification.'}
    def checkpoint(progress):
        output=evidence/'publication.json'
        scratch=evidence/'publication.tmp'
        scratch.write_text(json.dumps(dict(common,**progress),sort_keys=True,indent=2)+'\n')
        scratch.replace(output)
    if args.publish:
        publish_packages(remote,expected,checkpoint)
        if args.archive_release:
            archive_publication(api,args.packages,evidence,receipt,binding)
    else:
        checkpoint({'status':'planned','registries':publication_plan(remote,expected)})
    print(json.dumps({'binding':binding,'evidence':str(evidence),'published':args.publish}))


if __name__=='__main__':
    try: main()
    except (OSError,ValueError,KeyError,RuntimeError,subprocess.SubprocessError) as error:
        raise SystemExit('Package publication stopped: '+str(error)) from None
