"""Build and validate Windows release metadata. Run from the repository root."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
from zipfile import ZipFile, ZIP_DEFLATED

TARGET = 'windows-x64'
ENGINES = ('e-voice-whisper.exe', 'e-voice-sensevoice.exe')
CLIENT = ('e-desktop.exe', 'e.exe') + ENGINES
SERVER = ('e-server.exe', 'vcruntime140.dll')
FILES = CLIENT + SERVER
SIGN = Path(__file__).with_name('sign.mjs')


def require(condition, message):
    if not condition:
        raise ValueError(message)


def run(*args):
    return subprocess.check_output(args, encoding='utf-8').strip()


def info(data):
    return {'size': len(data), 'sha256': hashlib.sha256(data).hexdigest()}


def semver(version):
    require(re.fullmatch(r'(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}', version), 'Expected stable version')
    return tuple(map(int, version.split('.')))


def check_build(stage, variant, version):
    expected = {'preview': ['device-entry'], 'release': []}
    require(variant in expected, 'Unknown packaging variant')
    semver(version)
    exe = stage / 'e-desktop.exe'
    try:
        build = json.loads(subprocess.check_output([exe.resolve(), '--build-info'], encoding='utf-8', timeout=15))
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        raise ValueError(f'Cannot read Desktop build identity from {exe}: {error}') from error
    require(isinstance(build, dict) and build.get('version') == version and build.get('variant') == variant
            and build.get('capabilities') == expected[variant],
            f'Expected Desktop {variant} {version} with capabilities {expected[variant]}, got {build!r}')


def names(version):
    semver(version)
    stem = f'e-desktop-{version}-{TARGET}-'
    return {k: stem + k + ('.exe' if k == 'setup' else '.zip') for k in ('client', 'update', 'portable', 'setup')}


def inputs(stage, version):
    # The TUI and Desktop both link the server library. Only the server entry point
    # is exclusive to the service; changing a shared library invalidates both.
    lock = tomllib.loads(Path('Cargo.lock').read_text('utf-8'))['package']
    workspace = tomllib.loads(Path('Cargo.toml').read_text('utf-8'))['workspace']
    workspace['package'].pop('version')
    for dep in workspace['dependencies'].values():
        if isinstance(dep, dict) and 'path' in dep and dep.get('version') == '=' + version:
            dep.pop('version')
    common = {'build': 'windows-x64-msvc-release-locked-v1', 'rust': run('rustc', '-vV'),
              'cargo': run('cargo', '-V'), 'workspace': workspace,
              'flags': [os.getenv(k, '') for k in ('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'RUSTUP_TOOLCHAIN')]}
    for pkg in lock:
        if 'source' not in pkg and pkg['name'].startswith('e-') and pkg['version'] == version:
            pkg['version'] = 'workspace'
    server_deps = run('cargo', 'tree', '--locked', '-p', 'e-server', '-e', 'normal,build',
                      '--prefix', 'none', '--format', '{p}', '--no-dedupe')
    server_ids = set(re.findall(r'^([\w-]+) v(\S+)', server_deps, re.M))
    require(('e-server', version) in server_ids, 'Missing server dependency graph')
    client = dict(common, lock=lock, submodule=run('git', 'rev-parse', 'HEAD:vendor/yummy-gpui'),
                  engines={name: info((stage / name).read_bytes()) for name in ENGINES})
    server = dict(common, crt=info((stage / 'vcruntime140.dll').read_bytes()),
                  lock=[p for p in lock if (p['name'], p['version']) in server_ids or p['name'] in ('e-runtime', 'e-server')])
    for path in sorted(run('git', 'ls-files', '-z', 'crates', '.cargo').split('\0')):
        if not path or '/tests/' in path or '/examples/' in path or path.endswith('.md'):
            continue
        digest = info(Path(path).read_bytes())['sha256']
        if path != 'crates/e-agent/src/bin/e-server.rs':
            client[path] = digest
        if path.startswith(('crates/e-server/', 'crates/e-runtime/', '.cargo/')) or path in (
                'crates/e-agent/Cargo.toml', 'crates/e-agent/src/bin/e-server.rs'):
            server[path] = digest
    return {key: info(json.dumps(value, sort_keys=True).encode())['sha256']
            for key, value in [('client', client), ('server', server)]}


def baseline(directory, version):
    tag = run('gh', 'release', 'view', '--json', 'tagName', '--jq', '.tagName')
    require(tag.startswith('v') and semver(tag[1:]) < semver(version), 'Expected a newer stable tag')
    if os.environ.get('BOOTSTRAP_TAG') == 'v' + version:
        assets = json.loads(run('gh', 'release', 'view', tag, '--json', 'assets'))['assets']
        require(not any(a['name'].startswith('latest.json') for a in assets), 'Cannot reset existing revisions')
        return None

    def download(name):
        subprocess.run(['gh', 'release', 'download', tag, '--pattern', name, '--dir', directory], check=True)

    download('latest.json')
    download('latest.json.sig')
    subprocess.run(['node', SIGN, 'verify', directory], check=True)
    previous = json.loads((directory / 'latest.json').read_bytes())
    require(previous['version'] == tag[1:] and previous['target'] == TARGET and previous['schemaVersion'] == 1,
            'Unexpected baseline manifest')
    archive = names(previous['version'])['update']
    download(archive)
    require(info((directory / archive).read_bytes()) == previous['assets'][archive], 'Corrupt previous bundle')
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


def prepare(stage, out, version, mode):
    require(mode in ('manual', 'stable'), 'Unknown packaging mode')
    semver(version)
    if mode == 'stable':
        require(os.environ['RELEASE_TAG'] == 'v' + version, 'Workspace/tag mismatch')
    ipc = int(re.search(r'pub const PROTOCOL_VERSION: u32 = (\d+);',
                        Path('crates/e-runtime/src/local_ipc.rs').read_text('utf-8'))[1])
    with tempfile.TemporaryDirectory() as temp:
        previous = baseline(Path(temp), version) if mode == 'stable' else None
        parts = components(stage, Path(temp), version, inputs(stage, version), previous)
        check_build(stage, 'release', parts['client']['builtVersion'])
        if previous and ipc != previous['ipcVersion']:
            require(all(parts[k]['revision'] > previous['components'][k]['revision'] for k in parts),
                    'IPC change requires both components')
    manifest = {'schemaVersion': 1, 'version': version, 'target': TARGET, 'ipcVersion': ipc,
                'components': parts, 'channel': mode, 'notes': f'https://github.com/{os.environ["GITHUB_REPOSITORY"]}/releases/tag/v{version}'}
    (out / 'latest.json').write_text(json.dumps(manifest), 'utf-8')
    for kind, files in [('client', CLIENT), ('update', FILES)]:
        with ZipFile(out / names(version)[kind], 'w', compression=ZIP_DEFLATED) as archive:
            for name in files:
                archive.write(stage / name, name)
            for path in sorted((stage / 'licenses').iterdir()):
                archive.write(path, 'licenses/' + path.name)


def validate(out, finalize=False):
    path = out / 'latest.json'
    manifest = json.loads(path.read_bytes())
    version = manifest['version']
    assets = names(version)
    require(manifest['schemaVersion'] == 1 and manifest['target'] == TARGET, 'Invalid manifest')
    if os.getenv('RELEASE_TAG'):
        require('v' + version == os.environ['RELEASE_TAG'] and manifest['channel'] == 'stable', 'Not a stable build')
    for key, members in [('client', CLIENT), ('server', SERVER)]:
        part = manifest['components'][key]
        require(part['revision'] > 0 and set(part['files']) == set(members), 'Invalid component ' + key)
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


if __name__ == '__main__':
    command, folder, *args = sys.argv[1:]
    if command == 'prepare':
        prepare(Path(folder), Path(args[0]), *args[1:])
    elif command == 'check-build':
        check_build(Path(folder), *args)
    else:
        require(command in ('finalize', 'verify'), 'Unknown command')
        validate(Path(folder), command == 'finalize')
