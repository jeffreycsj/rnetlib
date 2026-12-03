"""Validate an immutable SDK before wrapping its bytes for package registries.

This checks provenance and contents, not hosted origin or test qualification.
Inputs and output scratch must be caller-owned and free from concurrent writers.
"""
from pathlib import Path
import re
import shutil
import subprocess

from archive_io import extract_tar, inventory, read_json, regular_file
from evidence_source import sha256
from package_evidence import verify

ROOT = Path(__file__).resolve().parents[1]
SDK_NAME = 'linux-x86_64.tar.gz'
PACKAGE_ID = 'RNet.Game'
REPOSITORY = 'https://github.com/jeffreycsj/rnetlib'
ORAS_VERSION = '1.4.0'


def validate_oras_tool(executable):
    """Packaging and publishing must consume the same reviewed ORAS CLI contract."""
    tool = subprocess.check_output([executable, 'version'], text=True, timeout=10)
    if not re.search(rf'^Version:\s+{re.escape(ORAS_VERSION)}$', tool, re.MULTILINE):
        raise ValueError(f'ORAS {ORAS_VERSION} is required')


def validate_packager_source(source, *, allow_dirty=False):
    """Development opt-in never promotes unknown provenance to publishable source."""
    if not isinstance(source, dict) or type(source.get('dirty')) is not bool:
        raise ValueError('packager source requires an explicit clean/dirty state')
    for name, length in (('revision', 40), ('input_sha256', 64), ('cargo_lock_sha256', 64)):
        if not isinstance(source.get(name), str) or not re.fullmatch(r'[0-9a-f]{'+str(length)+'}', source[name]):
            raise ValueError('incomplete packager source identity: '+name)
    if source['dirty'] and not allow_dirty:
        raise ValueError('dirty packager source; commit first or explicitly use --allow-dirty-development for local validation only')
    return not source['dirty']


def validate_version(version):
    """Accept an immutable SemVer subset shared by NuGet versions and OCI tags."""
    number = r'(?:0|[1-9][0-9]*)'
    if not re.fullmatch(rf'{number}\.{number}\.{number}(?:-[a-z0-9]+(?:[.-][a-z0-9]+)*)?', version):
        raise ValueError('an explicit package version is required; no paths or floating tags')
    prerelease = version.partition('-')[2]
    if any(part.isdigit() and len(part) > 1 and part.startswith('0') for part in prerelease.split('.')):
        raise ValueError('numeric prerelease identifiers must not contain leading zeros')
    if len(version) > 64:
        raise ValueError('package version too long')


def unpack_sdk(archive, expected_sha, commit, destination):
    """Reject wrong/dirty SDKs before packaging; extraction never executes SDK data."""
    if not re.fullmatch(r'[0-9a-f]{64}', expected_sha) or not re.fullmatch(r'[0-9a-f]{40}', commit):
        raise ValueError('full expected archive hash and commit are required')
    archive = regular_file(archive)
    if sha256(archive) != expected_sha:
        raise ValueError('SDK archive does not match independent expected SHA256')
    extract_tar(archive, destination)
    destination = Path(destination)
    if {p.name for p in destination.iterdir()} != {'linux-x86_64'}:
        raise ValueError('expected a single Linux x86_64 SDK root')
    sdk = destination / 'linux-x86_64'
    inventory(sdk)
    info = read_json(sdk / 'BUILD-INFO.json')
    source = info.get('source')
    if (not isinstance(source, dict) or source.get('revision') != commit
            or source.get('dirty') is not False
            or any(not isinstance(source.get(k), str) or not re.fullmatch(r'[0-9a-f]{64}', source[k])
                   for k in ('input_sha256', 'cargo_lock_sha256'))):
        raise ValueError('SDK must have a complete clean source identity matching the expected commit')
    verify(sdk, source)
    for name in ('lib/librnet.so', 'lib/RNet.dll', 'lib/RNet.xml', 'LICENSE'):
        if not (sdk / name).is_file() or (sdk / name).stat().st_size == 0:
            raise ValueError(f'missing SDK package payload: {name}')
    with (sdk / 'lib/librnet.so').open('rb') as stream:
        header = stream.read(64)
    if len(header) != 64 or header[:6] != b'\x7fELF\x02\x01' or header[16:20] != b'\x03\x00\x3e\x00':
        raise ValueError('native payload must be an ELF64 little-endian x86_64 shared library')
    return sdk, source


def stage_nuget(sdk, stage, version, commit, sdk_sha):
    """Use a new staging tree. Preserve assembly, native library and license bytes."""
    validate_version(version)
    sdk, stage = Path(sdk), Path(stage)
    stage.mkdir(parents=True, exist_ok=False)
    # Managed assembly is AnyCPU/net8.0; native selection is RID-specific.
    # .NET 8 consumers use PackageReference, not packages.config.
    files = {'lib/RNet.dll': ['lib/net8.0/RNet.dll'],
             'lib/RNet.xml': ['lib/net8.0/RNet.xml'],
             'lib/librnet.so': ['runtimes/linux-x64/native/librnet.so'],
             'LICENSE': ['LICENSE'], 'BUILD-INFO.json': ['provenance/BUILD-INFO.json'],
             'SHA256SUMS': ['provenance/SDK-SHA256SUMS']}
    for path in (sdk / 'licenses').rglob('*'):
        if path.is_file():
            name = path.relative_to(sdk).as_posix(); files[name] = [name]
    for name, destinations in files.items():
        for relative in destinations:
            output = stage / 'payload' / relative
            output.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(sdk / name, output)
    for name in ('RNet.Game.csproj', 'NuGet.Config'):
        shutil.copyfile(ROOT / 'packaging/nuget' / name, stage / name)
    targets = stage / 'payload/buildTransitive/RNet.Game.targets'
    targets.parent.mkdir(parents=True)
    shutil.copyfile(ROOT / 'packaging/nuget/RNet.Game.targets', targets)
    (stage / 'payload/README.md').write_text(
        f'# {PACKAGE_ID} {version}\n\n.NET 8 / Linux x64 (glibc) only. '
        'Use PackageReference; native assets are copied automatically on build/publish.\n\n'
        f'Original SDK commit: `{commit}`. Original archive SHA256: `{sdk_sha}`.\n\n'
        'Production candidate; target soak and independent security audit remain outstanding. '
        'Windows, macOS, Unity/IL2CPP, ARM64 and musl are not qualified. '
        'See native-requirements.json for required shared libraries and symbol versions; '
        'a matching RID alone does not prove compatibility with an older Linux distribution.\n\n'
        'Callers must continuously poll with positive capacity. Resume tickets are single-runtime, '
        'one-use only; process restart requires application login.\n')


def write_nuspec(stage, version, commit):
    """Describe existing assets explicitly; do not infer references from a dummy build."""
    import xml.etree.ElementTree as ET
    stage = Path(stage)
    package = ET.Element('package', xmlns='http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd')
    metadata = ET.SubElement(package, 'metadata')
    for key,value in {'id': PACKAGE_ID, 'version': version, 'authors': 'RNet contributors',
                      'description': 'Game networking SDK for .NET 8 on Linux x64/glibc. Production candidate.',
                      'projectUrl': REPOSITORY, 'readme': 'README.md', 'tags': 'game tcp udp kcp linux-x64'}.items():
        ET.SubElement(metadata, key).text = value
    ET.SubElement(metadata, 'license', type='expression').text = 'MIT'
    ET.SubElement(metadata, 'repository', type='git', url=REPOSITORY, commit=commit)
    dependencies = ET.SubElement(metadata, 'dependencies')
    ET.SubElement(dependencies, 'group', targetFramework='net8.0')
    files = ET.SubElement(package, 'files')
    for path in sorted((stage/'payload').rglob('*')):
        if path.is_file():
            relative = path.relative_to(stage/'payload')
            ET.SubElement(files, 'file', src=path.relative_to(stage).as_posix(),
                          target=relative.as_posix())
    ET.ElementTree(package).write(stage/'RNet.Game.nuspec', encoding='utf-8', xml_declaration=True)
