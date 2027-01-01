"""Build and validate Windows release metadata. Run from the repository root."""
import hashlib
import json
import os
import re
import subprocess
import tempfile
import tomllib
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

from .build import ENGINES as SPEECH
from .build import output as run
from .build import ROOT, key_fingerprint, preview_number, publication_key, require, semver
from .signing import verify

TARGET = 'windows-x64'
ENGINES = tuple(f'e-voice-{engine}.exe' for engine in SPEECH)
CLIENT = ('e-desktop.exe', 'e.exe') + ENGINES
SERVER = ('e-server.exe', 'vcruntime140.dll')
FILES = CLIENT + SERVER


def info(data):
    return {'size': len(data), 'sha256': hashlib.sha256(data).hexdigest()}


def names(label):
    stem = f'{label}-{TARGET}'
    return {'setup': f'e-desktop-{stem}-setup.exe',
            'portable': f'e-desktop-{stem}-portable.zip',
            'client': f'UPDATER_{stem}-client.zip',
            'update': f'UPDATER_{stem}-full.zip'}


def inputs(stage, build):
    version = build.version
    # The client archive includes the CLI, which links the server library.
    # Only the server entry point is exclusive to the service.
    lock = tomllib.loads(Path('Cargo.lock').read_text('utf-8'))['package']
    workspace = tomllib.loads(Path('Cargo.toml').read_text('utf-8'))['workspace']
    workspace['package'].pop('version')
    common = {'build': 'windows-x64-msvc-release-locked-v1', 'rust': run('rustc', '-vV'),
              'cargo': run('cargo', '-V'), 'workspace': workspace,
              'flags': [os.getenv(k, '') for k in ('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'RUSTUP_TOOLCHAIN')]}
    for pkg in lock:
        if 'source' not in pkg and pkg['name'].startswith('e-') and pkg['version'] == version:
            pkg['version'] = 'workspace'
    server_deps = run('cargo', 'tree', '--locked', '-p', 'e-server', '-e', 'normal,build',
                      '--prefix', 'none', '--format', '{p}', '--no-dedupe')
    server_ids = set(re.findall(r'^([\w-]+) v(\S+)', server_deps, re.MULTILINE))
    require(('e-server', version) in server_ids, 'Missing server dependency graph')
    metadata = json.loads(run('cargo', 'metadata', '--locked', '--no-deps', '--format-version', '1'))
    server_packages = [pkg for pkg in metadata['packages']
                       if (pkg['name'], pkg['version']) in server_ids]
    server_names = {pkg['name'] for pkg in server_packages}
    server_paths = tuple(Path(pkg['manifest_path']).parent.relative_to(Path.cwd()).as_posix() + '/'
                         for pkg in server_packages) + ('.cargo/',)
    key = key_fingerprint(publication_key(build.channel)) if build.channel != 'disabled' else None
    client = dict(common, lock=lock, channel=build.channel, previewTag=build.preview_tag, updateKey=key,
                  submodule=run('git', 'rev-parse', 'HEAD:vendor/yummy-gpui'),
                  engines={name: info((stage / name).read_bytes()) for name in ENGINES})
    server = dict(common, crt=info((stage / 'vcruntime140.dll').read_bytes()),
                  lock=[p for p in lock if (p['name'], p['version']) in server_ids
                        or (p['version'] == 'workspace' and p['name'] in server_names)])
    for path in sorted(run('git', 'ls-files', '-z', 'crates', '.cargo').split('\0')):
        if not path or '/tests/' in path or '/examples/' in path or path.endswith('.md'):
            continue
        digest = info(Path(path).read_bytes())['sha256']
        if path != 'crates/e-agent/src/bin/e-server.rs':
            client[path] = digest
        if path.startswith(server_paths) or path in (
                'crates/e-agent/Cargo.toml', 'crates/e-agent/src/bin/e-server.rs'):
            server[path] = digest
    return {key: info(json.dumps(value, sort_keys=True).encode())['sha256']
            for key, value in [('client', client), ('server', server)]}


def baseline(directory, version):
    tag = run('gh', 'release', 'view', '--json', 'tagName', '--jq', '.tagName')
    require(tag.startswith('v') and semver(tag[1:]) < semver(version), 'Expected a newer stable tag')
    if expected := os.getenv('STABLE_BASELINE'):
        require(tag == expected, 'Stable baseline changed during rehearsal')
    if os.environ.get('BOOTSTRAP_TAG') == 'v' + version:
        assets = json.loads(run('gh', 'release', 'view', tag, '--json', 'assets'))['assets']
        require(not any(a['name'].startswith('latest.json') for a in assets), 'Cannot reset existing revisions')
        return None

    def download(name):
        subprocess.run(['gh', 'release', 'download', tag, '--pattern', name, '--dir', directory], check=True)

    download('latest.json')
    download('latest.json.sig')
    verify(directory / 'latest.json')
    previous = json.loads((directory / 'latest.json').read_bytes())
    require(previous['version'] == tag[1:] and previous['target'] == TARGET and previous['schemaVersion'] == 1
            and previous['channel'] == 'stable',
            'Unexpected baseline manifest')
    current = names(previous['version'])['update']
    legacy = f"e-desktop-{previous['version']}-{TARGET}-update.zip"
    archive = current if current in previous['assets'] else legacy
    require(archive in previous['assets'], 'Missing full bundle in signed baseline')
    download(archive)
    require(info((directory / archive).read_bytes()) == previous['assets'][archive], 'Corrupt previous bundle')
    if archive != current:
        (directory / archive).rename(directory / current)
    return previous


def components(stage, directory, version, fingerprints, previous):
    result = {}
    for kind, members in [('client', CLIENT), ('server', SERVER)]:
        old = previous['components'][kind] if previous else None
        if old and old['inputs'] == fingerprints[kind]:
            with ZipFile(directory / names(previous['version'])['update']) as archive:
                for name in members:
                    data = archive.read(name)
                    require(info(data) == old['files'][name], 'Corrupt reused component: ' + name)
                    (stage / name).write_bytes(data)
            result[kind] = old
        else:
            result[kind] = {'revision': old['revision'] + 1 if old else 1, 'builtVersion': version,
                            'inputs': fingerprints[kind], 'files': {n: info((stage / n).read_bytes()) for n in members}}
    return result


def manifest_path(out, build):
    return out / ('preview.json' if build.preview_tag else 'latest.json')


def ipc_version():
    return int(re.search(r'pub const PROTOCOL_VERSION: u32 = (\d+);',
                         (ROOT / 'crates/e-runtime/src/local_ipc.rs').read_text('utf-8'))[1])


def prepare(stage, out, build):
    version = build.version
    ipc = ipc_version()
    with tempfile.TemporaryDirectory() as temp:
        previous = baseline(Path(temp), version) if build.channel == 'stable' else None
        parts = components(stage, Path(temp), version, inputs(stage, build), previous)
        if build.preview_tag:
            for part in parts.values():
                part['revision'] = preview_number(build.tag)
        build.check(stage / 'e-desktop.exe', parts['client']['builtVersion'])
        if previous and ipc != previous['ipcVersion']:
            require(all(parts[k]['revision'] > previous['components'][k]['revision'] for k in parts),
                    'IPC change requires both components')
    manifest = dict(build.manifest(TARGET), ipcVersion=ipc, components=parts)
    manifest_path(out, build).write_text(json.dumps(manifest), 'utf-8')
    write_update_archives(stage, out, build)


def write_update_archives(stage, out, build, *, client_only=False):
    bundles = [('client', CLIENT)] if client_only else [('client', CLIENT), ('update', FILES)]
    for kind, files in bundles:
        with ZipFile(out / names(build.label)[kind], 'w', compression=ZIP_DEFLATED) as archive:
            for name in files:
                archive.write(stage / name, name)
            for path in sorted((stage / 'licenses').iterdir()):
                archive.write(path, 'licenses/' + path.name)


def validate(out, build, finalize=False):
    path = manifest_path(out, build)
    manifest = json.loads(path.read_bytes())
    assets = names(build.label)
    require(build.manifest(TARGET).items() <= manifest.items(), 'Invalid Windows release identity')
    for key, members in [('client', CLIENT), ('server', SERVER)]:
        part = manifest['components'][key]
        require(part['revision'] > 0 and set(part['files']) == set(members), 'Invalid component ' + key)
        if build.preview_tag:
            require(part['revision'] == preview_number(build.tag), 'Wrong Preview revision')
    records = {name: info((out / name).read_bytes()) for name in assets.values()}
    for kind, members in [('client', CLIENT), ('update', FILES), ('portable', FILES)]:
        with ZipFile(out / assets[kind]) as archive:
            expected = set(members) | {'licenses/' + n for n in ('LICENSE-MIT', 'LICENSE-APACHE', 'KaTeX-OFL.txt', 'gpu-lexer-MIT.txt', 'JetBrainsMono-OFL.txt', 'LobeHub-MIT.txt', 'Inter-OFL.txt')}
            if kind == 'portable':
                expected.add('portable.bundle')
            actual = [n.replace('\\', '/') for n in archive.namelist() if not n.endswith('/')]
            require(sorted(actual) == sorted(expected), 'Unexpected archive contents: ' + kind)
            for name in members:
                part = 'client' if name in CLIENT else 'server'
                require(info(archive.read(name)) == manifest['components'][part]['files'][name], 'File mismatch: ' + name)
    if finalize:
        manifest['assets'] = records
        path.write_bytes((json.dumps(manifest, indent=2, sort_keys=True) + '\n').encode())
    else:
        require(records == manifest['assets'], 'Artifact digest mismatch')
    return path
