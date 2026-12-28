"""Shared by the package repositories. Requires Python 3.11+ and gh, not a build tree."""
import hashlib
import json
import re
import subprocess
from pathlib import Path

REPO = 'gloridifice/e-agent'
HOME = f'https://github.com/{REPO}'
VERSION = r'(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)'


def api(path, accept='application/vnd.github+json'):
    return subprocess.check_output(['gh', 'api', '-H', 'Accept: ' + accept, f'repos/{REPO}/{path}'])


class Stable:
    def __init__(self, release):
        tag = release['tag_name']
        if release['draft'] or release['prerelease'] or not re.fullmatch('v' + VERSION, tag):
            raise ValueError(f'Not a stable release: {tag}')
        self.version = tag[1:]
        self.assets = {asset['name']: asset for asset in release['assets']}
        if len(self.assets) != len(release['assets']):
            raise ValueError('Duplicate asset name')
        sums = self.assets['SHA256SUMS']
        data = api(f"releases/assets/{int(sums['id'])}", 'application/octet-stream')
        if sums['digest'] != 'sha256:' + hashlib.sha256(data).hexdigest():
            raise ValueError('SHA256SUMS digest mismatch')
        self.hashes = {}
        for line in data.decode('ascii').splitlines():
            match = re.fullmatch(r'([a-f0-9]{64})  ([A-Za-z0-9_.-]+)', line)
            if not match or match[2] in self.hashes:
                raise ValueError('Invalid or duplicate SHA256SUMS entry')
            self.hashes[match[2]] = match[1]

    @classmethod
    def latest(cls):
        return cls(json.loads(api('releases/latest')))

    def asset(self, name):
        asset = self.assets[name]
        url = f'{HOME}/releases/download/v{self.version}/{name}'
        digest = self.hashes[name]
        if (asset['browser_download_url'] != url or asset['digest'] != 'sha256:' + digest
                or asset['size'] <= 0 or asset['state'] != 'uploaded'):
            raise ValueError(f'Invalid release asset: {name}')
        return url, digest

    def write(self, path, text):
        path = Path(path)
        if path.exists():
            old = path.read_text(encoding='utf-8')
            current = re.search(r'(?:"version": |\bversion )"(' + VERSION + ')"', old)
            if not current or tuple(map(int, current[1].split('.'))) > tuple(map(int, self.version.split('.'))):
                raise ValueError(f'Unknown version or downgrade: {path}')
            if current[1] == self.version:
                if re.findall('[0-9a-f]{64}', old) != re.findall('[0-9a-f]{64}', text):
                    raise ValueError(f'Digest changed for {path} at {self.version}')
                if old == text:
                    return
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding='utf-8', newline='\n')
