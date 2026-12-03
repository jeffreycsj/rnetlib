"""Reject vulnerable, substituted or root-only crypto dependency fixes."""
import copy
import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]


class CryptoDependencyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location('crypto', ROOT / 'scripts/check_crypto_dependencies.py')
        cls.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.module)

    def metadata(self):
        return {'packages': [
            {'name': 'curve25519-dalek', 'version': '5.1.0', 'source': 'registry+https://github.com/rust-lang/crates.io-index', 'dependencies': []},
            {'name': 'rnet-snow', 'version': '0.1.0', 'source': None,
             'manifest_path': str(ROOT / 'vendor/rnet-snow/Cargo.toml'),
             'dependencies': [{'name': 'curve25519-dalek', 'req': '^5.1.0'}]},
            {'name': 'rnet-security', 'version': '0.1.0', 'source': None,
             'dependencies': [{'name': 'curve25519-dalek', 'req': '^5.1.0'},
                              {'name': 'rnet-snow', 'rename': 'snow', 'path': str(ROOT / 'vendor/rnet-snow'), 'req': '^0.1.0'}]},
        ]}

    def test_patched_direct_dependency_is_accepted(self):
        self.module.validate(self.metadata(), ROOT)

    def test_old_or_prerelease_dalek_is_rejected_even_beside_fixed_version(self):
        for version in ('4.1.3', '5.0.0', '5.1.0-rc.1'):
            with self.subTest(version=version):
                data = self.metadata()
                old = copy.deepcopy(data['packages'][0]); old['version'] = version
                data['packages'].append(old)
                with self.assertRaises(ValueError): self.module.validate(data, ROOT)

    def test_missing_or_substituted_crypto_packages_fail_closed(self):
        for name in ('curve25519-dalek', 'rnet-snow', 'rnet-security'):
            data = self.metadata(); data['packages'] = [p for p in data['packages'] if p['name'] != name]
            with self.subTest(missing=name), self.assertRaises(ValueError): self.module.validate(data, ROOT)
        for field, value in [('source', 'registry+https://github.com/rust-lang/crates.io-index'),
                             ('manifest_path', '/tmp/unreviewed-snow/Cargo.toml')]:
            data = self.metadata(); data['packages'][1][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError): self.module.validate(data, ROOT)
        data = self.metadata(); data['packages'].append({'name': 'snow', 'version': '0.10.0'})
        with self.assertRaises(ValueError): self.module.validate(data, ROOT)

    def test_lockfile_upgrade_alone_or_root_patch_is_insufficient(self):
        for owner in (1, 2):
            data = self.metadata(); data['packages'][owner]['dependencies'][0]['req'] = '^4.1.3'
            with self.subTest(owner=owner), self.assertRaises(ValueError): self.module.validate(data, ROOT)
        data = self.metadata(); del data['packages'][2]['dependencies'][1]['path']
        with self.assertRaises(ValueError): self.module.validate(data, ROOT)

    def test_fuzz_must_use_the_same_crypto_versions_as_runtime(self):
        main = {'packages': [{'name': 'sha2', 'version': '0.11.0', 'source': 'registry'}]}
        fuzz = {'packages': [{'name': 'sha2', 'version': '0.11.3', 'source': 'registry'}]}
        with self.assertRaises(ValueError): self.module.validate_fuzz_alignment(main, fuzz)
        self.module.validate_fuzz_alignment(main, main)
        with self.assertRaises(ValueError): self.module.validate_fuzz_alignment(main, {'packages': []})
