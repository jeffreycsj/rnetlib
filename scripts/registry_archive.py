"""Attach completed package evidence to its existing Release; never create or replace one."""
from pathlib import Path
import tempfile
import zipfile

from archive_io import read_json, regular_file
from evidence_source import sha256
from github_archive_origin import resolve_tag
from registry_packages import validate_version

REPOSITORY = 'jeffreycsj/rnetlib'
PREFIX = '/repos/'+REPOSITORY


def release_for_receipt(api, receipt):
    """Check tag/source before registry writes and again before attaching evidence."""
    validate_version(receipt['version'])
    tag = 'v'+receipt['version']
    if resolve_tag(api,PREFIX,tag) != receipt['source']['revision']:
        raise ValueError('Release tag differs from SDK source')
    release = api.get(PREFIX+'/releases/tags/'+tag)
    if release.get('tag_name') != tag or release.get('draft') is not False:
        raise ValueError('package evidence requires an existing published candidate Release')
    return release


def archive_publication(api, directory, evidence, receipt, binding):
    """Only complete, byte-bound publication evidence can become a Release attachment."""
    evidence, directory = Path(evidence), Path(directory)
    report = read_json(evidence/'publication.json')
    expected = {'nuget':receipt['nuget']['sha256'],'oci':receipt['oci']['digest']}
    if (report.get('status') != 'complete' or report.get('binding') != binding
            or report.get('verified') != expected or report.get('sdk_source') != receipt['source']
            or report.get('receipt_sha256') != sha256(regular_file(directory/'packages.json'))
            or report.get('consumption_log_sha256') != sha256(regular_file(evidence/'consumption.log'))):
        raise ValueError('package evidence is incomplete or differs from published bytes')
    release = release_for_receipt(api, receipt)
    # Fixed entry timestamps/order make an archive retry byte-identical. Qualification
    # history remains separate; this bundle proves distribution, not a soak or audit.
    with tempfile.TemporaryDirectory(prefix='rnet-package-evidence-') as temporary:
        payload = Path(temporary)/'evidence.zip'
        files = {'packages.json':directory/'packages.json',
                 'publication.json':evidence/'publication.json','consumption.log':evidence/'consumption.log'}
        with zipfile.ZipFile(payload,'w') as archive:
            for name,path in sorted(files.items()):
                entry=zipfile.ZipInfo(name,date_time=(1980,1,1,0,0,0));entry.compress_type=zipfile.ZIP_DEFLATED
                archive.writestr(entry,regular_file(path).read_bytes())
        digest=sha256(payload)
        named=payload.with_name('packages-'+receipt['version']+'-'+digest+'.zip');payload.rename(named)
        def existing():
            matches=[a for a in api.pages(PREFIX+f"/releases/{release['id']}/assets") if a.get('name')==named.name]
            if len(matches)>1: raise ValueError('duplicate evidence attachment')
            if not matches: return False
            asset=matches[0]
            if asset.get('state')!='uploaded' or asset.get('size')!=named.stat().st_size or asset.get('digest')!='sha256:'+digest:
                raise ValueError('conflicting evidence attachment; refusing replacement')
            return True
        if not existing(): api.upload(REPOSITORY,release['id'],named)
        if not existing(): raise ValueError('uploaded evidence attachment was not confirmed')
        return named.name
