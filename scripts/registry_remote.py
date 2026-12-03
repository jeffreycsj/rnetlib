"""Fixed GitHub registry endpoints, bounded reads and secret-free command arguments."""
import base64
import hashlib
import http.client
import json
import os
from pathlib import Path
import subprocess
import tempfile
import urllib.error
import urllib.parse
import urllib.request

from github_archive_http import download_host

OWNER = 'jeffreycsj'
IMAGE = OWNER + '/rnetlib-sdk'

class SafeRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, message, headers, url):
        target = urllib.parse.urlsplit(url)
        if (target.scheme != 'https' or target.username is not None or target.password is not None
                or target.port not in (None, 443) or target.fragment):
            raise ValueError('registry download redirected to non-HTTPS destination')
        redirected = super().redirect_request(request, fp, code, message, headers, url)
        if target.netloc != urllib.parse.urlsplit(request.full_url).netloc:
            download_host(url)
            # NuGet may redirect to signed object storage. Never forward GitHub credentials.
            for name, _ in redirected.header_items():
                if name.lower() in ('authorization', 'x-nuget-apikey'):
                    redirected.remove_header(name)
        return redirected


def read_remote(url, headers, limit, *, missing=False, decode=False):
    request = urllib.request.Request(url, headers=headers)
    try:
        response = urllib.request.build_opener(SafeRedirect()).open(request, timeout=30)
    except urllib.error.HTTPError as error:
        if missing and error.code == 404: return None
        raise RuntimeError('registry read failed: HTTP '+str(error.code)) from None
    except (urllib.error.URLError, http.client.HTTPException, TimeoutError):
        raise RuntimeError('registry read failed: network error') from None
    with response:
        total = 0; digest = hashlib.sha256(); chunks = []
        while block := response.read(min(1024*1024, limit+1-total)):
            total += len(block)
            if total > limit: raise ValueError('registry response exceeds expected bound')
            digest.update(block)
            if decode: chunks.append(block)
        return json.loads(b''.join(chunks)) if decode else digest.hexdigest()


class GitHubRegistries:
    def __init__(self, directory, receipt, *, token, username, dotnet, oras):
        if not token or not username or any(c in username+token for c in ';\r\n'):
            raise ValueError('GH_TOKEN and GitHub username are required')
        self.directory, self.receipt = Path(directory), receipt
        self.token, self.username, self.dotnet, self.oras = token, username, dotnet, oras
        self.version = receipt['version']
        self.basic = 'Basic '+base64.b64encode((username+':'+token).encode()).decode()

    def digest(self, kind):
        if kind == 'nuget':
            path = self.directory / self.receipt['nuget']['file']
            url = f'https://nuget.pkg.github.com/{OWNER}/download/rnet.game/{self.version}/rnet.game.{self.version}.nupkg'
            return read_remote(url, {'Authorization':self.basic}, path.stat().st_size, missing=True)
        if kind != 'oci': raise ValueError('unknown registry kind')
        query = urllib.parse.urlencode({'service':'ghcr.io','scope':'repository:'+IMAGE+':pull'})
        auth = read_remote('https://ghcr.io/token?'+query, {'Authorization':self.basic}, 65536, decode=True)
        token = auth.get('token') or auth.get('access_token')
        if not isinstance(token,str) or not token: raise ValueError('registry did not return a read token')
        digest = read_remote(f'https://ghcr.io/v2/{IMAGE}/manifests/{self.version}',
            {'Authorization':'Bearer '+token,'Accept':'application/vnd.oci.image.manifest.v1+json'}, 4*1024*1024, missing=True)
        return None if digest is None else 'sha256:'+digest

    def upload(self, kind):
        # No secret is put in argv or recorded in output. Tool errors are reported
        # by status only; do not dump registry/config replies containing credentials.
        with tempfile.TemporaryDirectory(prefix='rnet-registry-auth-') as temporary:
            scratch = Path(temporary)
            env = dict(os.environ)
            for key in list(env):
                if 'TOKEN' in key or key.startswith('NuGetPackageSourceCredentials_'): env.pop(key)
            if kind == 'nuget':
                (scratch/'NuGet.Config').write_text('<configuration><packageSources><clear/>'
                    '<add key="github" value="https://nuget.pkg.github.com/'+OWNER+'/index.json"/>'
                    '</packageSources></configuration>')
                env['NuGetPackageSourceCredentials_github'] = f'Username={self.username};Password={self.token};ValidAuthenticationTypes=Basic'
                command = [self.dotnet,'nuget','push',str(self.directory/self.receipt['nuget']['file']),
                    '--source','github','--no-symbols','--timeout','120','--force-english-output']
                self._run(command, scratch, env)
            elif kind == 'oci':
                auth = str(scratch/'registry.json')
                self._run([self.oras,'login','--registry-config',auth,'ghcr.io','--username',self.username,'--password-stdin'], scratch, env, self.token+'\n')
                self._run([self.oras,'copy','--registry-config',auth,'--from-oci-layout',
                    str(self.directory/'oci')+'@'+self.receipt['oci']['digest'],self.receipt['oci']['reference']], scratch, env)
            else: raise ValueError('unknown registry kind')

    @staticmethod
    def _run(command, directory, env, stdin=None):
        try:
            result = subprocess.run(command, cwd=directory, env=env, input=stdin,
                text=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=180)
        except subprocess.TimeoutExpired:
            raise RuntimeError('registry tool timed out; remote result is ambiguous, reconcile before retry') from None
        if result.returncode:
            raise RuntimeError('registry tool failed with status '+str(result.returncode)+'; reconcile before retry')
