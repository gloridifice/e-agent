"""Build and smoke-test the native Apple Silicon CLI and Desktop packages."""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
APP = 'e Desktop.app'
CLI = ('e', 'e-server')
CLIENTS = (*CLI, 'e-desktop')
ENGINES = ('whisper', 'sensevoice')
HELPERS = tuple(f'e-voice-{engine}' for engine in ENGINES)
NOTICES = ROOT / 'tools/macos/licenses'
MIN_VERSION = (14, 0)
MIN_OS = '.'.join(map(str, MIN_VERSION))
AUDIO = 'com.apple.security.device.audio-input'
LICENSES = (ROOT / 'LICENSE-MIT', ROOT / 'LICENSE-APACHE',
            ROOT / 'crates/e-tui/assets/licenses/KaTeX-OFL.txt',
            ROOT / 'crates/e-tui/assets/licenses/gpu-lexer-MIT.txt')


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def digest(path):
    sha = hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            sha.update(chunk)
    return sha.hexdigest()


def resources(app, version, stage):
    res = app / 'Contents/Resources'
    licenses = res / 'licenses'
    shutil.copytree(NOTICES, licenses)
    for path in LICENSES:
        shutil.copyfile(path, licenses / path.name)
    assets = ROOT / 'crates/e-desktop/assets'
    shutil.copyfile(assets / 'fonts/Inter-OFL.txt', licenses / 'Inter-OFL.txt')
    shutil.copyfile(assets / 'fonts/OFL.txt', licenses / 'JetBrainsMono-OFL.txt')
    shutil.copyfile(assets / 'agents/LICENSE-LobeHub', licenses / 'LobeHub-MIT.txt')
    icons = stage / 'e.iconset'
    icons.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale, suffix in [(1, ''), (2, '@2x')]:
            width = str(size * scale)
            run('sips', '-z', width, width, ROOT / 'readme/logo.png', '--out',
                icons / f'icon_{size}x{size}{suffix}.png', stdout=subprocess.DEVNULL)
    run('iconutil', '-c', 'icns', icons, '-o', res / 'e.icns')
    info = {
        'CFBundleIdentifier': 'io.github.gloridifice.e-desktop',
        'CFBundleName': 'e Desktop', 'CFBundleExecutable': 'e-desktop',
        'CFBundlePackageType': 'APPL', 'CFBundleIconFile': 'e.icns',
        'CFBundleShortVersionString': version, 'CFBundleVersion': version,
        'LSMinimumSystemVersion': MIN_OS, 'NSHighResolutionCapable': True,
        'NSMicrophoneUsageDescription': 'Record speech for dictation into your message using the recognizer you select.',
    }
    (app / 'Contents/Info.plist').write_bytes(plistlib.dumps(info))


def verify_signature(path, identity):
    options = []
    if identity:
        requirement = ('anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists '
                       'and certificate leaf[field.1.2.840.113635.100.6.1.13] exists '
                       f'and certificate leaf[subject.CN] = "{identity}"')
        options.append(f'-R={requirement}')
    run('codesign', '--verify', '--strict', *options, path)


def sign(path, args, entitlements=None):
    options = ['--timestamp'] if args.identity else ['--timestamp=none']
    if args.keychain:
        options.extend(['--keychain', args.keychain])
    if entitlements:
        options.extend(['--entitlements', entitlements])
    if path.suffix != '.dmg':
        options.extend(['--options', 'runtime'])
    run('codesign', '--force', '--sign', args.identity or '-', *options, path)
    verify_signature(path, args.identity)


def notarize(archive, staple, args):
    keychain = ['--keychain', args.keychain] if args.keychain else []
    result = json.loads(output('xcrun', 'notarytool', 'submit', archive, '--keychain-profile',
                               args.notary_profile, *keychain, '--wait', '--timeout', '30m', '--output-format', 'json'))
    print(f"Notary submission {result['id']}: {result['status']}", flush=True)
    require(result['status'] == 'Accepted', 'Apple did not accept the submission')
    run('xcrun', 'stapler', 'staple', staple)
    run('xcrun', 'stapler', 'validate', staple)


def check_binary(path):
    require(output('lipo', '-archs', path) == 'arm64' and 'EXECUTE' in output('otool', '-hv', path).split(),
            f'Expected arm64 executable: {path}')
    build = output('xcrun', 'vtool', '-show-build', path)
    minimum = re.search(r'minos (\d+)\.(\d+)', build)
    require('platform MACOS' in build and minimum and tuple(map(int, minimum.groups())) <= MIN_VERSION,
            f'Not compatible with macOS {MIN_OS}: {path}')
    for line in output('otool', '-L', path).splitlines()[1:]:
        require(line.strip().startswith(('/System/Library/', '/usr/lib/')), f'Non-system dependency in {path}: {line}')


def check_executable(path, identity):
    check_binary(path)
    verify_signature(path, identity)
    if path.name.startswith('e-voice-'):
        process = subprocess.run([path], stdin=subprocess.DEVNULL, capture_output=True, timeout=15)
        require(process.returncode == 1 and b'Missing model' in process.stderr, f'Helper startup failed: {path}')
    else:
        run(path, '--help', timeout=15, stdout=subprocess.DEVNULL)


def helper_pins(directory):
    return {f'E_{engine.upper()}_SHA256': digest(directory / f'e-voice-{engine}') for engine in ENGINES}


def check_pins(binaries, pins):
    require(helper_pins(binaries) == pins, 'Signed voice helper digests changed')
    with (binaries / 'e-desktop').open('rb') as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
        for key, pin in pins.items():
            require(image.find(pin.encode()) != -1, f'Missing or stale pin: {key}')


def smoke(stage, tarball, dmg, pins, identity):
    cli = stage / 'extracted'
    cli.mkdir()
    run('tar', '-xzf', tarball, '-C', cli)
    for name in CLI:
        check_executable(cli / name, identity)
    verify_signature(dmg, identity)
    run('hdiutil', 'verify', dmg)
    mount = stage / 'mounted'
    run('hdiutil', 'attach', '-readonly', '-nobrowse', '-mountpoint', mount, dmg)
    try:
        app = mount / APP
        verify_signature(app, identity)
        run('codesign', '--verify', '--deep', '--strict', '--verbose=2', app)
        licenses = app / 'Contents/Resources/licenses'
        require((licenses / 'whisper.cpp-MIT.txt').is_file(), 'Missing whisper.cpp MIT notice')
        for notice in NOTICES.rglob('*'):
            if notice.is_file():
                require(digest(notice) == digest(licenses / notice.relative_to(NOTICES)), f'Incorrect notice: {notice}')
        info = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
        entitlements = plistlib.loads(subprocess.check_output(['codesign', '-d', '--entitlements', '-', '--xml', app]))
        require(info.get('NSMicrophoneUsageDescription') and entitlements.get(AUDIO) is True,
                'Missing microphone usage description or audio input entitlement')
        require(info['LSMinimumSystemVersion'] == MIN_OS, 'Incorrect macOS deployment target')
        binaries = app / 'Contents/MacOS'
        require(info['CFBundleExecutable'] == 'e-desktop', 'Unexpected Desktop executable')
        check_pins(binaries, pins)
        for name in CLI:
            require(digest(binaries / name) == digest(cli / name), f'CLI and Desktop disagree on {name}')
        for name in (*CLIENTS, *HELPERS):
            check_executable(binaries / name, identity)
        if identity:
            run('spctl', '--assess', '--type', 'execute', '--verbose=2', app)
            run('spctl', '--assess', '--type', 'open', '--context', 'context:primary-signature', '--verbose=2', dmg)
    finally:
        run('hdiutil', 'detach', mount)
    print('Verified extracted CLI and mounted Desktop, signed siblings, helper pins, notices and microphone metadata.')


def build_clients(binaries, pins, debug):
    print('Building Desktop with signed helper digests:', pins, flush=True)
    flags = [] if debug else ['--release']
    build = subprocess.check_output([
        'cargo', 'build', '--locked', *flags, '--message-format=json-render-diagnostics',
        '-p', 'e-agent', '--bin', 'e', '--bin', 'e-server', '-p', 'e-desktop', '--bin', 'e-desktop',
    ], env={**os.environ, **pins})
    artifacts = {m['target']['name']: m['executable'] for m in map(json.loads, build.splitlines())
                 if m['reason'] == 'compiler-artifact' and m['executable']}
    for name in CLIENTS:
        shutil.copy(artifacts[name], binaries / name)


def packages(directory, version):
    return (directory / f'e-v{version}-aarch64-apple-darwin.tar.gz',
            directory / f'e-desktop-{version}-macos-arm64.dmg')


def package(args, version, stage, out, binaries, pins):
    volume = stage / 'volume'
    app = volume / APP
    (app / 'Contents').mkdir(parents=True)
    binaries = binaries.rename(app / 'Contents/MacOS')
    (volume / 'Applications').symlink_to('/Applications')
    resources(app, version, stage)
    check_pins(binaries, pins)
    for name in CLI:
        sign(binaries / name, args)
    entitlements = stage / 'entitlements.plist'
    entitlements.write_bytes(plistlib.dumps({AUDIO: True}))
    sign(app, args, entitlements)
    check_pins(binaries, pins)
    if args.identity:
        archive = stage / 'app.zip'
        run('ditto', '-c', '-k', '--keepParent', app, archive)
        notarize(archive, app, args)
    cli = stage / 'cli'
    cli.mkdir()
    for name in CLI:
        shutil.copy(binaries / name, cli / name)
    for path in (ROOT / 'crates/e-agent/README.md', *LICENSES):
        shutil.copyfile(path, cli / path.name)
    tarball, dmg = packages(stage, version)
    run('tar', '-czf', tarball, '-C', cli, '.', env={**os.environ, 'COPYFILE_DISABLE': '1'})
    run('hdiutil', 'create', '-volname', 'e Desktop', '-fs', 'HFS+', '-format', 'UDZO', '-srcfolder', volume, dmg)
    sign(dmg, args)
    if args.identity:
        notarize(dmg, dmg, args)
    else:
        smoke(stage, tarball, dmg, pins, None)
    if not args.identity and (out / APP).exists():
        shutil.rmtree(out / APP)
    for path in (app, tarball, dmg):
        path.replace(out / path.name)
        print(out / path.name)


def unpack(archive, binaries, names):
    # Build artifacts are untrusted. Never restore tar paths, links, modes or extended attributes.
    require(archive.is_file() and not archive.is_symlink(), f'Expected a regular file: {archive}')
    remaining = set(names)
    with tarfile.open(archive, 'r:') as tar:
        for member in tar:
            require(member.name in remaining and member.isfile() and 0 < member.size <= 1024**3,
                    f'Invalid binary archive: {archive}')
            remaining.remove(member.name)
            path = binaries / member.name
            with tar.extractfile(member) as src, path.open('xb') as dst:
                shutil.copyfileobj(src, dst)
            path.chmod(0o755)
            check_binary(path)
    require(not remaining, f'Missing binaries in {archive}: {remaining}')


def pack(archive, binaries, names):
    run('tar', '-cf', archive, '-C', binaries, *names, env={**os.environ, 'COPYFILE_DISABLE': '1'})


def release(args, stage, binaries):
    import tomllib

    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
    require(re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+', version) and args.release_tag == f'v{version}',
            'Workspace/tag mismatch')
    out = args.artifacts_dir
    signed = out / 'signed-helpers.tar'
    if args.phase == 'sign-helpers':
        unpack(out / 'unsigned/helpers.tar', binaries, HELPERS)
        for name in HELPERS:
            sign(binaries / name, args)
        pack(signed, binaries, HELPERS)
        return

    unpack(signed, binaries, HELPERS)
    for name in HELPERS:
        verify_signature(binaries / name, args.identity)
    pins = helper_pins(binaries)
    if args.phase == 'build-clients':
        build_clients(binaries, pins, False)
        check_pins(binaries, pins)
        pack(out / 'clients.tar', binaries, CLIENTS)
    elif args.phase == 'sign-package':
        unpack(out / 'unsigned/clients.tar', binaries, CLIENTS)
        package(args, version, stage, out, binaries, pins)
    elif args.phase == 'smoke':
        smoke(stage, *packages(out, version), pins, args.identity)


def main():
    parser = argparse.ArgumentParser(description=__doc__ + ' Local builds use ad hoc signatures.')
    parser.add_argument('phase', nargs='?', default='local',
                        choices=['local', 'sign-helpers', 'build-clients', 'sign-package', 'smoke'])
    parser.add_argument('--artifacts-dir', type=Path, help='Release phase archive directory')
    parser.add_argument('--debug', action='store_true', help='Reuse the native Cargo debug profile for local packaging')
    parser.add_argument('--helpers-dir', type=Path, help='Copy trusted prebuilt voice helpers instead of building them')
    parser.add_argument('--identity', help='Exact Developer ID Application certificate common name, including Team ID')
    parser.add_argument('--notary-profile', help='Existing notarytool profile for sign-package')
    parser.add_argument('--keychain', type=Path, help='Dedicated keychain for signing phases only')
    parser.add_argument('--release-tag', help='Require this exact stable vX.Y.Z tag for all release phases')
    args = parser.parse_args()
    if args.phase == 'local':
        distribution = (args.identity, args.notary_profile, args.keychain, args.release_tag, args.artifacts_dir)
        if any(v is not None for v in distribution):
            parser.error('Local builds are ad hoc only; use isolated release phases for distribution')
    else:
        if args.debug or args.helpers_dir or not args.artifacts_dir or not args.release_tag:
            parser.error('Release phases require --release-tag and --artifacts-dir, without local build options')
        if not re.fullmatch(r'Developer ID Application: [^"\\\x00-\x1f]+ \([A-Z0-9]{10}\)', args.identity or ''):
            parser.error('Release phases require an exact --identity including Team ID')
        if bool(args.keychain) != (args.phase in ('sign-helpers', 'sign-package')):
            parser.error('--keychain is required and permitted only for signing')
        if bool(args.notary_profile) != (args.phase == 'sign-package'):
            parser.error('--notary-profile is required and permitted only for sign-package')
        args.artifacts_dir = args.artifacts_dir.resolve(strict=True)
    if args.helpers_dir:
        args.helpers_dir = args.helpers_dir.resolve(strict=True)
    if args.keychain:
        args.keychain = args.keychain.resolve(strict=True)
    require(platform.system() == 'Darwin' and platform.machine() == 'arm64' and
            int(platform.mac_ver()[0].split('.')[0]) >= MIN_VERSION[0], f'Run on Apple Silicon with macOS {MIN_OS} or newer')
    os.chdir(ROOT)
    if not args.debug:
        os.environ['MACOSX_DEPLOYMENT_TARGET'] = MIN_OS
    if args.phase != 'local':
        with tempfile.TemporaryDirectory(dir=args.artifacts_dir) as tmp:
            stage = Path(tmp)
            binaries = stage / 'binaries'
            binaries.mkdir()
            release(args, stage, binaries)
        return
    meta = json.loads(output('cargo', 'metadata', '--locked', '--format-version', '1', '--no-deps'))
    target = Path(meta['target_directory'])
    versions = {pkg['version'] for pkg in meta['packages'] if pkg['id'] in meta['workspace_members']}
    require(len(versions) == 1, 'Expected one workspace version')
    version = versions.pop()
    require(re.fullmatch(r'\d+\.\d+\.\d+', version), 'Expected a stable workspace version')
    out = target / 'macos-pack' / ('debug' if args.debug else 'release')
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        stage = Path(tmp)
        binaries = stage / 'binaries'
        binaries.mkdir()
        if args.helpers_dir:
            for name in HELPERS:
                shutil.copy(args.helpers_dir / name, binaries / name)
        else:
            run('bash', 'tools/voice/build-macos.sh', binaries)
        for name in HELPERS:
            sign(binaries / name, args)
        pins = helper_pins(binaries)
        build_clients(binaries, pins, args.debug)
        package(args, version, stage, out, binaries, pins)


if __name__ == '__main__':
    main()
