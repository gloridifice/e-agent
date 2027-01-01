"""Mirror public GitHub refs and original release assets. Requires gh and gitee."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

REPO = 'gloridifice/e-agent'
MIRROR = f'https://gitee.com/{REPO}'


def output(*args):
    return subprocess.check_output(args, encoding='utf-8').strip()


def push(ref):
    subprocess.run(['git', 'fetch', '--no-tags', f'https://github.com/{REPO}.git', ref], check=True)
    sha = output('git', 'rev-parse', 'FETCH_HEAD')
    subprocess.run(['git', '-c', 'credential.helper=', '-c', 'credential.https://gitee.com.helper=!gitee auth git-credential',
                    'push', MIRROR + '.git', f'{sha}:{ref}'], check=True)
    return output('git', 'rev-parse', f'{sha}^{{commit}}')


def mirror_assets(tag, commit, release):
    url = f'https://gitee.com/api/v5/repos/{REPO}/releases/tags/{tag}'
    try:
        with urllib.request.urlopen(url, timeout=30) as response:
            current = json.load(response)
    except urllib.error.HTTPError as error:
        if error.code != 404:
            raise
        error.close()
        current = None
    if current is None:
        current = json.loads(output('gitee', 'release', 'create', '--repo', REPO, '--tag', tag, '--target', commit,
                                    '--name', release['name'] or tag, '--notes', release['body'],
                                    *(['--prerelease'] if release['isPrerelease'] else []), '--json'))
    if (current['tag_name'] != tag or current['prerelease'] != release['isPrerelease']
            or not isinstance(current['id'], int) or current['id'] <= 0):
        raise ValueError('Gitee release identity mismatch')
    return current['id'], {asset['name'] for asset in current['assets'] or []}


def upload(tag, release_id, path):
    token = os.getenv('GITEE_TOKEN')
    if not token:
        subprocess.run(['gitee', 'release', 'upload', '--repo', REPO, tag, path], check=True)
        return
    # gitee-cli-rs 0.2.3 limits the entire multipart request to 30 seconds.
    url = f'https://gitee.com/api/v5/repos/{REPO}/releases/{release_id}/attach_files'
    response = subprocess.run(['curl', '-q', '--silent', '--show-error', '--fail', '--connect-timeout', '20',
                               '--max-time', '480', '--header', '@-', '--form', f'file=@{path.name}',
                               '--output', os.devnull, '--write-out', '%{http_code}', url],
                              cwd=path.parent, input=f'Authorization: token {token}\n'.encode(),
                              stdout=subprocess.PIPE, check=True)
    if not response.stdout.startswith(b'2'):
        raise ValueError(f'Unexpected upload status: {response.stdout!r}')


def verify(stream, asset):
    digest = hashlib.sha256()
    left = asset['size']
    while chunk := stream.read(min(1024 * 1024, left + 1)):
        left -= len(chunk)
        if left < 0:
            break
        digest.update(chunk)
    if left or 'sha256:' + digest.hexdigest() != asset['digest']:
        raise ValueError(f"Size or digest mismatch: {asset['name']}; refusing to replace an attachment")


def verify_public(tag, asset):
    url = f"{MIRROR}/releases/download/{tag}/{asset['name']}"
    for attempt in range(4):
        try:
            with urllib.request.urlopen(url, timeout=60) as response:
                verify(response, asset)
            return
        except urllib.error.HTTPError as error:
            if error.code not in (404, 429, 502, 503, 504) or attempt == 3:
                raise
            error.close()
            time.sleep(2 ** attempt)


def sync(tag):
    if not re.fullmatch(r'v\d+\.\d+\.\d+|preview-\d{8}\.\d+', tag):
        raise ValueError('Expected a Stable or Preview tag')
    release = json.loads(output('gh', 'release', 'view', tag, '--repo', REPO, '--json',
                                'name,body,isDraft,isPrerelease,tagName,assets'))
    if release['isDraft'] or release['tagName'] != tag or release['isPrerelease'] != tag.startswith('preview-'):
        raise ValueError('Expected a published release on the correct channel')
    assets = {a['name']: a for a in release['assets']}
    if 'SHA256SUMS' not in assets or len(assets) != len(release['assets']):
        raise ValueError('Incomplete GitHub release')
    for name, asset in assets.items():
        if not (re.fullmatch(r'[a-zA-Z0-9_][a-zA-Z0-9_.+-]*', name) and asset['size'] > 0
                and re.fullmatch('sha256:[0-9a-f]{64}', asset['digest'] or '')):
            raise ValueError(f'Invalid release asset: {name}')
    release_id, existing = mirror_assets(tag, push('refs/tags/' + tag), release)
    # Discovery requires the checksum attachment. Publish it only after round-trip verification.
    for name in sorted(assets, key=lambda n: n == 'SHA256SUMS'):
        if name not in existing:
            with tempfile.TemporaryDirectory() as folder:
                subprocess.run(['gh', 'release', 'download', tag, '--repo', REPO, '--dir', folder,
                                '--pattern', name], check=True)
                path = Path(folder) / name
                with path.open('rb') as file:
                    verify(file, assets[name])
                upload(tag, release_id, path)
        verify_public(tag, assets[name])
        print('Verified', name, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tag', help='Published tag to mirror; omit to sync master only')
    args = parser.parse_args()
    if args.tag:
        sync(args.tag)
    else:
        push('refs/heads/master')
