"""Exercise real SDK archives before invoking registry packaging tools."""
import hashlib
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import registry_packages as packages

COMMIT = 'a' * 40


class RegistryPackageTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='rnet packages ')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.sdk = self.root / 'original/linux-x86_64'
        self.sdk.mkdir(parents=True)
        elf = bytearray(64)
        elf[:6] = b'\x7fELF\x02\x01'
        elf[16:20] = b'\x03\x00\x3e\x00'
        for name, data in {'lib/librnet.so': bytes(elf), 'lib/RNet.dll': b'MZ-managed',
                           'lib/RNet.xml': b'<doc/>', 'LICENSE': b'MIT',
                           'licenses/snow/LICENSE-MIT': b'copyright'}.items():
            p = self.sdk / name; p.parent.mkdir(parents=True, exist_ok=True); p.write_bytes(data)
        self.source = dict(revision=COMMIT, dirty=False, input_sha256='b'*64, cargo_lock_sha256='c'*64)
        self.info()

    def info(self):
        (self.sdk / 'BUILD-INFO.json').write_text(json.dumps({'schema': 1, 'source': self.source}))

    def archive(self):
        files = sorted(p for p in self.sdk.rglob('*') if p.is_file() and p.name != 'SHA256SUMS')
        (self.sdk / 'SHA256SUMS').write_text(''.join(
            hashlib.sha256(p.read_bytes()).hexdigest() + '  ' + p.relative_to(self.sdk).as_posix() + '\n'
            for p in files))
        archive = self.root / 'sdk.tar.gz'
        with tarfile.open(archive, 'w:gz', format=tarfile.USTAR_FORMAT) as stream:
            stream.add(self.sdk, arcname='linux-x86_64')
        return archive, hashlib.sha256(archive.read_bytes()).hexdigest()

    def unpack(self):
        archive, digest = self.archive()
        return packages.unpack_sdk(archive, digest, COMMIT, self.root / 'unpacked')

    def test_valid_archive_retains_original_binary_and_source(self):
        sdk, source = self.unpack()
        self.assertEqual(source, self.source)
        self.assertEqual((sdk/'lib/librnet.so').read_bytes(), (self.sdk/'lib/librnet.so').read_bytes())

    def test_wrong_digest_is_rejected_before_extraction(self):
        archive, _ = self.archive()
        with self.assertRaises(ValueError):
            packages.unpack_sdk(archive, '0'*64, COMMIT, self.root/'unpacked')
        self.assertFalse((self.root/'unpacked').exists())

    def test_dirty_wrong_commit_and_malformed_source_rejected(self):
        for change in ({'dirty': True}, {'revision': 'd'*40}, {'dirty': 0}, {'input_sha256': 'bad'}):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as output:
                saved = dict(self.source); self.source.update(change); self.info()
                archive, digest = self.archive()
                with self.assertRaises(ValueError):
                    packages.unpack_sdk(archive, digest, COMMIT, Path(output)/'sdk')
                self.source = saved

    def test_missing_native_or_managed_library_and_wrong_machine_rejected(self):
        for name in ('lib/librnet.so', 'lib/RNet.dll', 'lib/RNet.xml'):
            original = (self.sdk/name).read_bytes(); (self.sdk/name).unlink()
            with self.subTest(name=name), tempfile.TemporaryDirectory() as output:
                archive, digest = self.archive()
                with self.assertRaises(ValueError):
                    packages.unpack_sdk(archive, digest, COMMIT, Path(output)/'sdk')
            (self.sdk/name).write_bytes(original)
        (self.sdk/'lib/librnet.so').write_bytes(b'not an ELF shared library')
        with self.assertRaises(ValueError): self.unpack()

    def test_links_are_rejected(self):
        (self.sdk/'outside').symlink_to('/etc/passwd')
        with self.assertRaises(ValueError): self.unpack()

    def test_versions_cannot_escape_paths_or_use_floating_tags(self):
        for version in ('../x', 'latest', '1.0', '01.0.0', '1.2.3+local', '1.0.0;bad', '', '1.0.0-01', '1.0.0-rc.01'):
            with self.subTest(version=version), self.assertRaises(ValueError):
                packages.validate_version(version)
        packages.validate_version('0.1.0-rc.1')

    def test_nuget_staging_contains_managed_native_and_all_license_notices(self):
        sdk, _ = self.unpack()
        stage = self.root/'stage'
        packages.stage_nuget(sdk, stage, '0.1.0-rc.1', COMMIT, 'd'*64)
        self.assertEqual((stage/'payload/runtimes/linux-x64/native/librnet.so').read_bytes(),
                         (self.sdk/'lib/librnet.so').read_bytes())
        self.assertTrue((stage/'payload/lib/net8.0/RNet.dll').is_file())
        self.assertTrue((stage/'payload/lib/net8.0/RNet.xml').is_file())
        self.assertTrue((stage/'payload/licenses/snow/LICENSE-MIT').is_file())
        with self.assertRaises(FileExistsError):
            packages.stage_nuget(sdk, stage, '0.1.0-rc.1', COMMIT, 'd'*64)

    def test_nuspec_maps_each_license_and_reference_to_its_exact_filename(self):
        import xml.etree.ElementTree as ET
        sdk, _ = self.unpack(); stage = self.root/'stage'
        packages.stage_nuget(sdk, stage, '0.1.0-rc.1', COMMIT, 'd'*64)
        packages.write_nuspec(stage, '0.1.0-rc.1', COMMIT)
        xml = ET.parse(stage/'RNet.Game.nuspec')
        ns = {'n': 'http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd'}
        files = xml.findall('n:files/n:file', ns)
        targets = [f.attrib['target'] for f in files]
        self.assertEqual(len(targets), len(set(targets)))
        for f in files:
            self.assertEqual(f.attrib['target'], f.attrib['src'].removeprefix('payload/'))
        self.assertIsNone(xml.find('n:metadata/n:references', ns))

    def test_unlisted_payload_is_rejected_even_with_matching_archive_digest(self):
        archive, _ = self.archive()
        (self.sdk/'unlisted').write_text('unexpected')
        with tarfile.open(archive, 'w:gz', format=tarfile.USTAR_FORMAT) as stream:
            stream.add(self.sdk, arcname='linux-x86_64')
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        with self.assertRaises(ValueError):
            packages.unpack_sdk(archive, digest, COMMIT, self.root/'unpacked')

    def test_existing_output_is_not_overwritten_or_passed_to_tools(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        import build_registry_packages as builder
        output = self.root/'existing'; output.mkdir(); (output/'keep').write_text('original')
        args = SimpleNamespace(version='0.1.0-rc.1', output=output)
        with patch.object(builder.subprocess, 'check_output') as tool:
            with self.assertRaises(FileExistsError): builder.build(args)
        tool.assert_not_called()
        self.assertEqual((output/'keep').read_text(), 'original')

class PackagerSourceTests(unittest.TestCase):
    def test_dirty_wrapper_is_rejected_unless_explicit_development(self):
        source = dict(revision=COMMIT, dirty=True, input_sha256='b'*64, cargo_lock_sha256='c'*64)
        with self.assertRaisesRegex(ValueError, 'dirty'):
            packages.validate_packager_source(source, allow_dirty=False)
        self.assertFalse(packages.validate_packager_source(source, allow_dirty=True))
        source['dirty'] = False
        self.assertTrue(packages.validate_packager_source(source, allow_dirty=False))
        del source['dirty']
        with self.assertRaises(ValueError):
            packages.validate_packager_source(source, allow_dirty=True)
