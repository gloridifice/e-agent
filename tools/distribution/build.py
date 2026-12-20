"""Build identity and locked native builds shared by both desktop packagers."""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from contextlib import contextmanager
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ENGINES = ('whisper', 'sensevoice')
CLIENTS = ('e', 'e-server', 'e-desktop')
PREVIEW = r'preview-([0-9]{8})\.([1-9][0-9]{0,3})'


def require(ok, message):
    if not ok:
        raise ValueError(message)


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def output(*args):
    return subprocess.check_output(args, encoding='utf-8').strip()


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def semver(version):
    require(re.fullmatch(r'(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}', version), 'Expected stable version')
    return tuple(map(int, version.split('.')))


def copy_native_licenses(licenses):
    assets = ROOT / 'crates/e-native-ui/assets'
    shutil.copyfile(assets / 'fonts/Inter-OFL.txt', licenses / 'Inter-OFL.txt')
    shutil.copyfile(assets / 'fonts/OFL.txt', licenses / 'JetBrainsMono-OFL.txt')
    shutil.copyfile(assets / 'agents/LICENSE-LobeHub', licenses / 'LobeHub-MIT.txt')


def workspace_version():
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text('utf-8'))['workspace']['package']['version']
    semver(version)
    return version


def preview_number(tag):
    match = re.fullmatch(PREVIEW, tag)
    require(match, 'Invalid Preview tag')
    date, number = match.groups()
    datetime.strptime(date, '%Y%m%d')
    return int(date) * 10000 + int(number)


@dataclass(frozen=True)
class Build:
    version: str
    variant: str
    mode: str
    tag: str = ''

    @classmethod
    def select(cls, mode, variant=None):
        version = workspace_version()
        if mode == 'local':
            return cls(version, variant or 'release', mode)
        require(not variant and os.getenv('GITHUB_ACTIONS') == 'true', 'Publication requires GitHub Actions, no local variant')
        if mode == 'manual':
            return cls(version, 'release', mode)
        tag = os.environ['RELEASE_TAG']
        event, ref = os.environ['GITHUB_EVENT_NAME'], os.environ['GITHUB_REF']
        if mode == 'stable':
            require(event == 'push' and tag == 'v' + version and ref == 'refs/tags/' + tag, 'Expected stable workspace tag push')
            return cls(version, 'release', mode, tag)
        require(mode == 'preview' and event == 'workflow_dispatch' and ref == 'refs/heads/dev/main',
                'Preview publication requires manual dispatch from dev/main')
        preview_number(tag)
        return cls(version, 'preview', mode, tag)

    @property
    def channel(self):
        return self.mode if self.tag else 'disabled'

    @property
    def preview_tag(self):
        return self.tag if self.mode == 'preview' else None

    @property
    def label(self):
        if self.preview_tag:
            return self.preview_tag
        return self.version if self.variant == 'release' else f'{self.version}-{self.variant}'

    @property
    def folder(self):
        return self.variant if self.mode == 'local' else 'ci-' + self.mode

    def manifest(self, target):
        tag = self.tag or 'v' + self.version
        return {'schemaVersion': 1, 'version': self.version, 'target': target, 'channel': self.mode,
                'tag': tag, 'notes': f'https://github.com/{os.environ["GITHUB_REPOSITORY"]}/releases/tag/{tag}'}

    def check(self, exe, built_version=None):
        version = built_version or self.version
        expected = {'version': version, 'variant': self.variant, 'channel': self.channel,
                    'capabilities': [] if self.variant == 'release' else ['device-entry'], 'previewTag': self.preview_tag}
        actual = json.loads(subprocess.check_output([exe.resolve(), '--build-info'], timeout=15))
        require(actual == expected, f'Expected Desktop {self.variant} {version} {expected}, got {actual!r}')


def target_directory(build):
    meta = json.loads(output('cargo', 'metadata', '--locked', '--format-version', '1', '--no-deps'))
    versions = {pkg['version'] for pkg in meta['packages'] if pkg['id'] in meta['workspace_members']}
    require(versions == {build.version}, 'Expected one workspace version')
    return Path(meta['target_directory']) / 'packages'


def helper_pins(directory, suffix=''):
    return {f'E_{engine.upper()}_SHA256': digest(directory / f'e-voice-{engine}{suffix}') for engine in ENGINES}


def build_clients(binaries, pins, build, cargo_target):
    env = dict(os.environ, **pins, E_DESKTOP_UPDATE_CHANNEL=build.channel)
    env.pop('E_DESKTOP_PREVIEW_TAG', None)
    if build.preview_tag:
        env['E_DESKTOP_PREVIEW_TAG'] = build.preview_tag
    flags = ['cargo', 'build', '--locked', '--target-dir', cargo_target]
    if build.variant != 'debug':
        flags.append('--release')
    if build.variant != 'release':
        flags += ['--features', 'e-agent/lan']
    run(*flags, '-p', 'e-agent', '--bin', 'e-server', env=env)
    if build.variant == 'preview':
        flags += ['--features', 'e-desktop/preview']
    run(*flags, '-p', 'e-agent', '--bin', 'e', '-p', 'e-desktop', '--bin', 'e-desktop', env=env)
    profile = cargo_target / ('debug' if build.variant == 'debug' else 'release')
    for name in CLIENTS:
        shutil.copy(profile / (name + ('.exe' if sys.platform == 'win32' else '')), binaries)
    return profile


@contextmanager
def exclusive(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open('a+b') as lock:
        lock.seek(0)
        if sys.platform == 'win32':
            import msvcrt
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
