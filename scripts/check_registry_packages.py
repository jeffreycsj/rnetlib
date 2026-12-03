#!/usr/bin/env python3
"""Consume actual NuGet/OCI artifacts in fresh directories; never publish packages."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET
import zipfile

from archive_io import inventory, read_json
from build_registry_packages import run
from evidence_source import sha256
from registry_packages import SDK_NAME, unpack_sdk, validate_version, validate_oras_tool


def check(args):
    validate_oras_tool(args.oras)
    directory = Path(args.packages).resolve()
    receipt = read_json(directory/'packages.json')
    version = receipt['version']; validate_version(version)
    if receipt['sdk_sha256'] != args.sha256 or receipt['source']['revision'] != args.commit:
        raise ValueError('package receipt does not match independent expected SDK identity')
    nupkg = directory / f'RNet.Game.{version}.nupkg'
    if receipt['nuget']['file'] != nupkg.name or sha256(nupkg) != receipt['nuget']['sha256']:
        raise ValueError('NuGet archive does not match receipt')
    digest = 'sha256:'+sha256(directory/'oci-manifest.json')
    if digest != receipt['oci']['digest']:
        raise ValueError('OCI manifest does not match receipt')
    env = dict(os.environ, GOTOOLCHAIN='local', CGO_ENABLED='1')
    # A private SDK install still needs its runtime root when launching the generated AppHost.
    # This is runtime discovery, not an opt-out from AppHost or native library selection.
    dotnet = shutil.which(str(args.dotnet))
    if dotnet:
        env['DOTNET_ROOT'] = str(Path(dotnet).resolve().parent)
    for name in ('LD_LIBRARY_PATH', 'LD_PRELOAD', 'GOROOT'):
        env.pop(name, None)
    with tempfile.TemporaryDirectory(prefix='rnet-registry-consumer-') as temporary:
        work = Path(temporary)
        # Pull by immutable digest, exercising ORAS itself rather than copying the layer file.
        run([args.oras, 'pull', '--oci-layout', str(directory/'oci')+'@'+digest,
             '--output', work/'pulled'], env=env)
        if inventory(work/'pulled') != {SDK_NAME, SDK_NAME+'.sha256'}:
            raise ValueError('unexpected OCI artifact payload')
        if (work/'pulled'/ (SDK_NAME+'.sha256')).read_text() != args.sha256+'  '+SDK_NAME+'\n':
            raise ValueError('OCI checksum file mismatch')
        sdk, _ = unpack_sdk(work/'pulled'/SDK_NAME, args.sha256, args.commit, work/'sdk')
        with zipfile.ZipFile(nupkg) as archive:
            names = archive.namelist()
            if len(names) != len(set(names)):
                raise ValueError('duplicate NuGet entry')
            for target, original in [('lib/net8.0/RNet.dll', 'lib/RNet.dll'),
                                     ('lib/net8.0/RNet.xml', 'lib/RNet.xml'),
                                     ('runtimes/linux-x64/native/librnet.so', 'lib/librnet.so')]:
                if archive.read(target) != (sdk/original).read_bytes():
                    raise ValueError('NuGet payload differs from original SDK')
        project = work/'consumer'; project.mkdir()
        for source in (sdk/'csharp/RNet.Quickstart').glob('*.cs'):
            shutil.copyfile(source, project/source.name)
        (project/'consumer.csproj').write_text(f'''<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net8.0</TargetFramework>
    <Nullable>enable</Nullable><ImplicitUsings>enable</ImplicitUsings>
    <TreatWarningsAsErrors>true</TreatWarningsAsErrors></PropertyGroup>
  <ItemGroup><PackageReference Include="RNet.Game" Version="{version}" /></ItemGroup>
</Project>''')
        config = ET.Element('configuration'); sources = ET.SubElement(config,'packageSources')
        ET.SubElement(sources,'clear'); ET.SubElement(sources,'add',key='local',value=str(directory))
        ET.ElementTree(config).write(project/'NuGet.Config',encoding='utf-8',xml_declaration=True)
        env['NUGET_PACKAGES'] = str(work/'fresh-nuget-cache')
        run([args.dotnet, 'build', project/'consumer.csproj', '-c', 'Release',
             '--configfile', project/'NuGet.Config', '-p:NuGetAudit=false'], env=env, cwd=project)
        for transport in ('tcp','udp','kcp'):
            run([args.dotnet, project/'bin/Release/net8.0/consumer.dll', transport, '--one-slot'], env=env, cwd=work)
        run([args.dotnet, 'publish', project/'consumer.csproj', '-c', 'Release', '-r', 'linux-x64',
             '--self-contained', 'false', '-p:NuGetAudit=false',
             '--configfile', project/'NuGet.Config', '-o', work/'published'], env=env, cwd=project)
        if sha256(work/'published/librnet.so') != sha256(sdk/'lib/librnet.so'):
            raise ValueError('publish did not select the expected native library')
        for transport in ('tcp','udp','kcp'):
            run([work/'published/consumer', transport, '--one-slot'], env=env, cwd=work)
        # A project may list several deployment targets while selecting the supported
        # portable RID for this invocation. Do not reject the plural project property.
        # Reuse the actual Linux restore above; this avoids requiring unsupported apphost packs.
        project_file = project/'consumer.csproj'
        project_file.write_text(project_file.read_text().replace('</PropertyGroup>',
            '<RuntimeIdentifiers>linux-x64;win-x64</RuntimeIdentifiers></PropertyGroup>'))
        run([args.dotnet, 'build', project_file, '-c', 'Release', '-r', 'linux-x64',
             '--no-restore'], env=env, cwd=project)
        run([args.dotnet, 'publish', project/'consumer.csproj', '-c', 'Release', '-r', 'linux-x64',
             '--no-restore', '--self-contained', 'false',
             '-o', work/'multi-published'], env=env, cwd=project)
        if sha256(work/'multi-published/librnet.so') != sha256(sdk/'lib/librnet.so'):
            raise ValueError('multi-RID publish did not select the expected native library')
        run([work/'multi-published/consumer', 'tcp', '--one-slot'], env=env, cwd=work)
        for rid in ('win-x64','linux-arm64','linux-musl-x64','ubuntu.22.04-x64','rhel.9-x64'):
            result = subprocess.run([args.dotnet,'msbuild',str(project/'consumer.csproj'),
                                     '-t:RNetValidatePlatform','-p:RuntimeIdentifier='+rid],
                                    env=env,cwd=project,text=True,capture_output=True)
            if result.returncode == 0 or 'RNet.Game supports linux-x64' not in result.stdout+result.stderr:
                raise ValueError('unsupported platform was not explicitly rejected: '+rid)
        run([os.environ.get('CC','cc'), '-std=c11','-Wall','-Wextra','-Werror','-I'+str(sdk/'include'),
             sdk/'examples/c/game_echo.c',sdk/'lib/librnet.a','-lpthread','-ldl','-lm','-o',work/'c-echo'],env=env)
        run([os.environ.get('CXX','c++'),'-std=c++11','-Wall','-Wextra','-Werror',
             '-I'+str(sdk/'include'),'-I'+str(sdk/'cpp'),sdk/'examples/cpp/game_quickstart.cpp',
             sdk/'lib/librnet.a','-lpthread','-ldl','-lm','-o',work/'cpp-echo'],env=env)
        run(['go','build','-a','-p','1','-buildvcs=false','-o',work/'go-echo','./examples/go/game_quickstart'],cwd=sdk,env=env)
        for transport in ('tcp','udp','kcp'):
            run([work/'c-echo',transport],env=env,cwd=work)
            run([work/'cpp-echo',transport,'--one-slot'],env=env,cwd=work)
            run([work/'go-echo',transport,'--one-slot'],env=env,cwd=work)
    print('PASS: NuGet build/publish with automatic native loading, unsupported RID rejection, and OCI C/C++/Go TCP/UDP/KCP consumption.')


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--packages',type=Path,required=True)
    parser.add_argument('--sha256',required=True)
    parser.add_argument('--commit',required=True)
    parser.add_argument('--dotnet',default=os.environ.get('DOTNET','dotnet'))
    parser.add_argument('--oras',default=os.environ.get('ORAS','oras'))
    args=parser.parse_args()
    try: check(args)
    except (OSError,ValueError,KeyError,subprocess.SubprocessError) as error:
        raise SystemExit(f'Package consumption failed: {error}') from None


if __name__=='__main__': main()
