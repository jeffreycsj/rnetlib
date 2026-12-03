"""Publication state machine uses a controlled registry, never real credentials."""
import sys
from pathlib import Path
import unittest
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from registry_publication import publish_packages, publication_plan

class Registry:
    def __init__(self): self.remote = {}; self.writes = []; self.fail = None
    def digest(self, kind): return self.remote.get(kind)
    def upload(self, kind):
        self.writes.append(kind)
        self.remote[kind] = EXPECTED[kind]
        if self.fail == kind: raise RuntimeError('ambiguous upload completion')

EXPECTED = {'nuget': 'a'*64, 'oci': 'sha256:'+'b'*64}

class PublicationTests(unittest.TestCase):
    def test_conflict_in_either_registry_prevents_all_writes(self):
        for kind in EXPECTED:
            remote = Registry(); remote.remote[kind] = 'different'
            with self.assertRaises(ValueError): publish_packages(remote, EXPECTED, lambda _: None)
            self.assertEqual(remote.writes, [])

    def test_exact_existing_versions_are_not_reuploaded(self):
        remote = Registry(); remote.remote.update(EXPECTED)
        progress = []
        result = publish_packages(remote, EXPECTED, progress.append)
        self.assertEqual(remote.writes, [])
        self.assertEqual(result['status'], 'complete')
        self.assertEqual(result['verified'], EXPECTED)

    def test_partial_upload_preserves_verified_progress_and_retry_reconciles_remote(self):
        remote = Registry(); remote.fail = 'oci'; progress = []
        with self.assertRaises(RuntimeError): publish_packages(remote, EXPECTED, progress.append)
        self.assertEqual(progress[-1]['status'], 'incomplete')
        self.assertEqual(progress[-1]['verified'], {'nuget': EXPECTED['nuget']})
        remote.fail = None
        result = publish_packages(remote, EXPECTED, progress.append)
        self.assertEqual(remote.writes, ['nuget','oci'])
        self.assertEqual(result['verified'], EXPECTED)

    def test_mismatch_after_upload_is_not_reported_success(self):
        remote = Registry()
        remote.upload = lambda kind: remote.remote.update({kind:'wrong'})
        progress=[]
        with self.assertRaises(ValueError): publish_packages(remote, EXPECTED, progress.append)
        self.assertEqual(progress[-1]['status'], 'incomplete')

    def test_plan_is_read_only_and_auth_errors_are_not_missing_versions(self):
        remote=Registry()
        self.assertEqual(publication_plan(remote,EXPECTED), {'nuget':'missing','oci':'missing'})
        self.assertEqual(remote.writes, [])
        remote.digest=lambda _: (_ for _ in ()).throw(PermissionError('denied'))
        with self.assertRaises(PermissionError): publish_packages(remote,EXPECTED,lambda _:None)
        self.assertEqual(remote.writes, [])

    def test_race_before_upload_is_rechecked(self):
        remote=Registry(); calls=0
        def digest(kind):
            nonlocal calls
            calls+=1
            return 'different' if calls>2 else None
        remote.digest=digest
        with self.assertRaises(ValueError): publish_packages(remote,EXPECTED,lambda _:None)
        self.assertEqual(remote.writes, [])
