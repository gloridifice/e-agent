"""Build identity and locked native builds shared by desktop packagers."""
import base64
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from contextlib import contextmanager
from dataclasses import dataclass, replace
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ENGINES = ('whisper', 'sensevoice')
CLIENTS = ('e', 'e-server', 'e-desktop')
LOCAL_PACKAGE_TIME_ENV = 'E_DESKTOP_LOCAL_PACKAGE_TIME'
PREVIEW = r'preview-([0-9]{8})\.([1-9][0-9]{0,3})'


def require(ok, message):
    if not ok:
        raise ValueError(message)


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def output(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, encoding='utf-8').strip()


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


def preview_linked(version):
    """Validate the source and distinguish a linked tag push from a manual dispatch."""
    event, ref = os.environ['GITHUB_EVENT_NAME'], os.environ['GITHUB_REF']
    linked = event == 'push' and ref == f'refs/tags/v{version}'
    require(os.getenv('GITHUB_ACTIONS') == 'true' and os.getenv('GITHUB_REF_PROTECTED') == 'true' and
            (linked or (event == 'workflow_dispatch' and ref == 'refs/heads/master')),
            'Preview requires dispatch from protected master or a protected stable workspace tag push')
    return linked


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
    local_package_time: str | None = None

    @classmethod
    def select(cls, mode, variant=None):
        version = workspace_version()
        if mode == 'local':
            return cls(version, variant or 'release', mode)
        require(not variant and os.getenv('GITHUB_ACTIONS') == 'true', 'Publication requires GitHub Actions, no local variant')
        if mode == 'manual':
            return cls(version, 'release', mode)
        tag = os.environ['RELEASE_TAG']
        if mode in ('candidate', 'stable'):
            event, ref = os.environ['GITHUB_EVENT_NAME'], os.environ['GITHUB_REF']
            expected = f'refs/heads/release/{version}' if mode == 'candidate' else 'refs/tags/' + tag
            require(event == 'push' and tag == 'v' + version and ref == expected, f'Expected {mode} workspace ref push')
            return cls(version, 'release', mode, tag)
        require(mode == 'preview', 'Unknown publication mode')
        preview_linked(version)
        preview_number(tag)
        return cls(version, 'preview', mode, tag)

    @property
    def channel(self):
        if self.mode == 'candidate':
            return 'stable'
        return self.mode if self.tag and self.mode != 'rehearsal' else 'disabled'

    @property
    def preview_tag(self):
        return self.tag if self.mode in ('preview', 'rehearsal') else None

    @property
    def label(self):
        if self.preview_tag:
            return self.preview_tag
        return self.version if self.variant == 'release' else f'{self.version}-{self.variant}'

    def for_desktop_package(self):
        if self.mode == 'local' and self.variant in ('preview', 'release') and self.local_package_time is None:
            return replace(self, local_package_time=datetime.now().strftime('%y.%m%d.%H%M'))
        return self

    @property
    def desktop_label(self):
        return f'{self.label}-{self.local_package_time}' if self.local_package_time else self.label

    @property
    def folder(self):
        return self.variant if self.mode == 'local' else 'ci-' + self.mode

    def manifest(self, target):
        tag = self.tag or 'v' + self.version
        channel = {'rehearsal': 'preview', 'candidate': 'stable'}.get(self.mode, self.mode)
        return {'schemaVersion': 1, 'version': self.version, 'target': target, 'channel': channel,
                'tag': tag, 'notes': f'https://github.com/{os.environ["GITHUB_REPOSITORY"]}/releases/tag/{tag}'}

    def check(self, exe, built_version=None, *, rehearsal_key=None):
        version = built_version or self.version
        windows = exe.suffix.lower() == '.exe'
        capabilities = [] if self.variant == 'release' else ['device-entry']
        if windows and self.variant == 'preview':
            capabilities.append('local-update')
        trust, fingerprint = None, None
        if self.mode == 'rehearsal':
            require(windows and rehearsal_key, 'Rehearsal requires a Windows build and an explicit test anchor')
            capabilities.append('update-rehearsal')
            trust, fingerprint = 'rehearsal', key_fingerprint(rehearsal_key)
        elif (windows or sys.platform == 'linux') and self.channel != 'disabled':
            trust, fingerprint = self.channel, key_fingerprint(publication_key(self.channel))
        expected = {'version': version, 'variant': self.variant, 'channel': self.channel,
                    'capabilities': capabilities, 'previewTag': self.preview_tag,
                    'updateTrust': trust, 'updateKeySha256': fingerprint}
        if self.local_package_time:
            expected['localPackageTime'] = self.local_package_time
        actual = json.loads(subprocess.check_output([exe.resolve(), '--build-info'], timeout=15))
        require(actual == expected, f'Expected Desktop {self.variant} {version} {expected}, got {actual!r}')


def publication_key(channel):
    name = 'UPDATE_PUBLIC_KEY' if channel == 'stable' else 'PREVIEW_UPDATE_PUBLIC_KEY'
    key = os.getenv(name)
    require(key, f'Missing {name} for the published Desktop client')
    return key


def key_fingerprint(encoded):
    prefix = bytes.fromhex('302a300506032b6570032100')
    der = base64.b64decode(encoded, validate=True)
    require(der.startswith(prefix) and len(der) == len(prefix) + 32, 'Expected Ed25519 SPKI')
    return hashlib.sha256(der[len(prefix):]).hexdigest()


def target_directory(build):
    meta = json.loads(output('cargo', 'metadata', '--locked', '--format-version', '1', '--no-deps'))
    members = [pkg for pkg in meta['packages'] if pkg['id'] in meta['workspace_members']]
    require({pkg['version'] for pkg in members} == {build.version}, 'Expected one workspace version')
    for pkg in members:
        require(pkg['publish'] == [], f"{pkg['name']} must disable Cargo publishing (publish = false)")
    return Path(meta['target_directory']) / 'packages'


def helper_pins(directory, suffix=''):
    return {f'E_{engine.upper()}_SHA256': digest(directory / f'e-voice-{engine}{suffix}') for engine in ENGINES}


def build_clients(binaries, pins, build, cargo_target):
    env = dict(os.environ, **pins, E_DESKTOP_UPDATE_CHANNEL=build.channel)
    env.pop(LOCAL_PACKAGE_TIME_ENV, None)
    for key in ('E_DESKTOP_PREVIEW_TAG', 'E_DESKTOP_PUBLIC_KEY', 'E_DESKTOP_REHEARSAL_PUBLIC_KEY', 'E_DESKTOP_REHEARSAL_TAG'):
        env.pop(key, None)
    if sys.platform in ('win32', 'linux') and build.channel != 'disabled':
        env['E_DESKTOP_PUBLIC_KEY'] = publication_key(build.channel)
        key_fingerprint(env['E_DESKTOP_PUBLIC_KEY'])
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
    if build.local_package_time:
        env = dict(env, **{LOCAL_PACKAGE_TIME_ENV: build.local_package_time})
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
