"""Keep the cryptographic fork within the exact reviewed manifest/source changes."""
import importlib.util
from pathlib import Path
import shutil
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class SnowSourceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location('snow_source', ROOT / 'scripts/check_snow_source.py')
        cls.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.module)

    def test_checked_in_sources_match_release_inventory(self):
        self.module.verify(ROOT / 'vendor/rnet-snow')

    def test_source_manifest_identity_license_and_inventory_changes_are_rejected(self):
        changes = ['src/resolvers/default.rs', 'src/lib.rs', 'build.rs', 'Cargo.toml', 'Cargo.toml.upstream',
                   'upstream-manifest.json', 'upstream.Cargo.lock', 'DALEK-LICENSE', 'src/unreviewed.rs']
        for relative in changes:
            with self.subTest(path=relative), tempfile.TemporaryDirectory() as directory:
                fork = Path(directory) / 'snow'; shutil.copytree(ROOT / 'vendor/rnet-snow', fork)
                path = fork / relative
                path.write_bytes((path.read_bytes() if path.exists() else b'') + b'\n// unreviewed change\n')
                with self.assertRaises(ValueError): self.module.verify(fork)

    def test_missing_and_symlinked_sources_are_rejected(self):
        for symlink in (False, True):
            with self.subTest(symlink=symlink), tempfile.TemporaryDirectory() as directory:
                fork = Path(directory) / 'snow'; shutil.copytree(ROOT / 'vendor/rnet-snow', fork)
                source = fork / 'src/lib.rs'; original = source.read_bytes(); source.unlink()
                if symlink:
                    external = Path(directory) / 'external.rs'; external.write_bytes(original); source.symlink_to(external)
                with self.assertRaises(ValueError): self.module.verify(fork)

    def test_removing_the_contributory_dh_check_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            fork = Path(directory) / 'snow'
            shutil.copytree(ROOT / 'vendor/rnet-snow', fork)
            source = fork / 'src/resolvers/default.rs'
            source.write_text(source.read_text().replace('return Err(Error::Dh);', 'return Ok(());'))
            with self.assertRaises(ValueError): self.module.verify(fork)
