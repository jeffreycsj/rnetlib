"""No network access: challenge provenance, redirects, and evidence retry boundaries."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
from urllib.request import Request

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from evidence_source import sha256
from publish_registry_packages import verify_inputs
from registry_archive import archive_publication
from registry_remote import SafeRedirect, GitHubRegistries
from registry_packages import SDK_NAME, REPOSITORY, ORAS_VERSION, validate_oras_tool
from registry_workflow import command


class BoundaryTests(unittest.TestCase):
    def test_redirect_strips_credentials_and_rejects_arbitrary_hosts(self):
        request = Request('https://nuget.pkg.github.com/download', headers={
            'Authorization': 'secret', 'X-NuGet-ApiKey': 'secret'})
        redirect = SafeRedirect()
        safe = redirect.redirect_request(request, None, 302, '', {},
                                         'https://objects.githubusercontent.com/signed')
        self.assertNotIn('Authorization', dict(safe.header_items()))
        self.assertNotIn('secret', str(safe.header_items()))
        for url in ('http://objects.githubusercontent.com/a', 'https://evil.example/a',
                    'https://user:pass@objects.githubusercontent.com/a',
                    'https://objects.githubusercontent.com:444/a',
                    'https://objects.githubusercontent.com/a#fragment'):
            with self.subTest(url=url), self.assertRaises(ValueError):
                redirect.redirect_request(request, None, 302, '', {}, url)

    def test_workflow_rejects_unvalidated_identifiers_and_unknown_operations(self):
        env = dict(VERSION='0.2.0', SDK_COMMIT='a'*40, SDK_SHA256='b'*64)
        self.assertIn('0.2.0', command('build', env))
        for key in env:
            with self.subTest(key=key), self.assertRaises(ValueError):
                command('build', dict(env, **{key:'../bad'}))
        with self.assertRaises(ValueError): command('shell', {})
        with self.assertRaises(ValueError):
            command('publish', dict(RECEIPT_SHA='b'*64, APPROVED_BINDING='bad'))

    def test_oras_version_is_pinned_in_consumption_as_well_as_build(self):
        with patch('registry_packages.subprocess.check_output', return_value='Version: 1.4.0\n'):
            validate_oras_tool('oras')
        with patch('registry_packages.subprocess.check_output', return_value='Version: 1.5.0\n'):
            with self.assertRaises(ValueError): validate_oras_tool('oras')

    def test_credentials_cannot_inject_configuration_entries(self):
        for token in ('', 'x\nsecret', 'x;Username=other'):
            with self.assertRaises(ValueError):
                GitHubRegistries('.', {}, token=token, username='user', dotnet='dotnet', oras='oras')


class ProvenanceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(); self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)/'packages'; self.directory.mkdir()
        self.evidence = Path(self.temp.name)/'evidence'; self.evidence.mkdir()
        self.source = dict(revision='a'*40, dirty=False, input_sha256='b'*64, cargo_lock_sha256='c'*64)
        version = '0.2.0'
        nuget = 'RNet.Game.'+version+'.nupkg'
        for name in (SDK_NAME, nuget, 'oci-manifest.json'):
            (self.directory/name).write_bytes(name.encode())
        self.receipt = dict(version=version, repository=REPOSITORY, publishable_wrapper=True,
                            source=self.source.copy(), packager_source=self.source.copy(),
                            sdk_sha256=sha256(self.directory/SDK_NAME),
                            nuget=dict(file=nuget, sha256=sha256(self.directory/nuget)),
                            oci=dict(digest='sha256:'+sha256(self.directory/'oci-manifest.json'),
                                     reference='ghcr.io/jeffreycsj/rnetlib-sdk:'+version, oras_version=ORAS_VERSION))
        self.write_receipt()
        (self.evidence/'consumption.log').write_text('passed local consumers')
        self.report = dict(status='complete', binding='d'*64, sdk_source=self.source,
                           verified={key:self.receipt[key][field] for key,field in [('nuget','sha256'),('oci','digest')]},
                           receipt_sha256=sha256(self.directory/'packages.json'),
                           consumption_log_sha256=sha256(self.evidence/'consumption.log'))
        self.write_report()

    def write_receipt(self):
        (self.directory/'packages.json').write_text(json.dumps(self.receipt))

    def write_report(self):
        (self.evidence/'publication.json').write_text(json.dumps(self.report))

    def test_exact_clean_inputs_bind_every_file_and_reject_changed_source(self):
        with patch('publish_registry_packages.source_snapshot', return_value=self.source):
            receipt, original = verify_inputs(self.directory, sha256(self.directory/'packages.json'))
            self.assertEqual(receipt, self.receipt)
            (self.directory/'extra').write_text('unapproved')
            self.assertNotEqual(original, verify_inputs(self.directory, sha256(self.directory/'packages.json'))[1])
        with patch('publish_registry_packages.source_snapshot', return_value=dict(self.source, dirty=True)):
            with self.assertRaises(ValueError): verify_inputs(self.directory, sha256(self.directory/'packages.json'))
        self.receipt['packager_source']['dirty'] = True; self.write_receipt()
        with self.assertRaises(ValueError): verify_inputs(self.directory, sha256(self.directory/'packages.json'))

    def test_wrong_receipt_or_payload_fails_before_any_tool(self):
        with self.assertRaises(ValueError): verify_inputs(self.directory, '0'*64)
        (self.directory/SDK_NAME).write_bytes(b'tampered')
        with patch('publish_registry_packages.source_snapshot', return_value=self.source):
            with self.assertRaises(ValueError): verify_inputs(self.directory, sha256(self.directory/'packages.json'))

    def test_release_attachment_retry_is_byte_identical_and_never_replaces(self):
        api = ArchiveAPI(self.source['revision'])
        name = archive_publication(api, self.directory, self.evidence, self.receipt, 'd'*64)
        self.assertEqual(name, archive_publication(api, self.directory, self.evidence, self.receipt, 'd'*64))
        self.assertEqual(api.uploads, 1)
        api.assets[0]['digest'] = 'sha256:'+'0'*64
        with self.assertRaises(ValueError):
            archive_publication(api, self.directory, self.evidence, self.receipt, 'd'*64)
        self.assertEqual(api.uploads, 1)

    def test_incomplete_evidence_wrong_tag_and_changed_log_cannot_be_archived(self):
        api = ArchiveAPI('f'*40)
        with self.assertRaises(ValueError):
            archive_publication(api, self.directory, self.evidence, self.receipt, 'd'*64)
        api.commit = self.source['revision']
        self.report['status'] = 'incomplete'; self.write_report()
        with self.assertRaises(ValueError):
            archive_publication(api, self.directory, self.evidence, self.receipt, 'd'*64)
        self.report['status'] = 'complete'; self.write_report()
        (self.evidence/'consumption.log').write_text('changed')
        with self.assertRaises(ValueError):
            archive_publication(api, self.directory, self.evidence, self.receipt, 'd'*64)
        self.assertEqual(api.uploads, 0)


class ArchiveAPI:
    def __init__(self, commit): self.commit = commit; self.assets = []; self.uploads = 0
    def get(self, route):
        if '/git/ref/tags/' in route: return {'object':{'type':'commit','sha':self.commit}}
        return {'tag_name':'v0.2.0','draft':False,'id':1}
    def pages(self, route): return self.assets
    def upload(self, repository, release, payload):
        self.uploads += 1
        self.assets.append(dict(name=payload.name,state='uploaded',size=payload.stat().st_size,digest='sha256:'+sha256(payload)))
