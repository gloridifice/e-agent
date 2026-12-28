"""Build and smoke-test the native Apple Silicon CLI and Desktop packages."""
import json
import mmap
import os
import platform
import plistlib
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

from . import voice
from .build import (
    CLIENTS,
    ENGINES,
    ROOT,
    build_clients,
    copy_native_licenses,
    digest,
    exclusive,
    helper_pins,
    output,
    require,
    run,
    target_directory,
)
from .cli import archive_name

CLI = ('e', 'e-server')
HELPERS = tuple(f'e-voice-{engine}' for engine in ENGINES)
NOTICES = ROOT / 'tools/macos/licenses'
MIN_VERSION = (14, 0)
MIN_OS = '.'.join(map(str, MIN_VERSION))
AUDIO = 'com.apple.security.device.audio-input'
LICENSES = (ROOT / 'LICENSE-MIT', ROOT / 'LICENSE-APACHE',
            ROOT / 'crates/e-tui/assets/licenses/KaTeX-OFL.txt',
            ROOT / 'crates/e-tui/assets/licenses/gpu-lexer-MIT.txt')


def app_name(build):
    return 'e Desktop Preview.app' if build.variant == 'preview' else 'e Desktop.app'


def resources(app, build, stage):
    res = app / 'Contents/Resources'
    licenses = res / 'licenses'
    shutil.copytree(NOTICES, licenses)
    for path in LICENSES:
        shutil.copyfile(path, licenses / path.name)
    copy_native_licenses(licenses)
    icons = stage / 'e.iconset'
    icons.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale, suffix in [(1, ''), (2, '@2x')]:
            width = str(size * scale)
            run('sips', '-z', width, width, ROOT / 'tools/macos/icon.png', '--out',
                icons / f'icon_{size}x{size}{suffix}.png', stdout=subprocess.DEVNULL)
    run('iconutil', '-c', 'icns', icons, '-o', res / 'e.icns')
    info = {
        'CFBundleIdentifier': 'io.github.gloridifice.e-desktop' + ('.preview' if build.variant == 'preview' else ''),
        'CFBundleName': app.stem, 'CFBundleExecutable': 'e-desktop',
        'CFBundlePackageType': 'APPL', 'CFBundleIconFile': 'e.icns',
        'CFBundleShortVersionString': build.version, 'CFBundleVersion': build.version,
        'LSMinimumSystemVersion': MIN_OS, 'NSHighResolutionCapable': True,
        'NSMicrophoneUsageDescription': 'Record speech for dictation into your message using the recognizer you select.',
        'NSSpeechRecognitionUsageDescription': 'Transcribe speech into your draft. Audio may go to Apple only if you allow online recognition in Voice Input.',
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
        process = subprocess.run([path], check=False, stdin=subprocess.DEVNULL, capture_output=True, timeout=15)
        require(process.returncode == 1 and b'Missing model' in process.stderr, f'Helper startup failed: {path}')
    else:
        run(path, '--help', timeout=15, stdout=subprocess.DEVNULL)


def check_pins(binaries, pins):
    require(helper_pins(binaries) == pins, 'Signed voice helper digests changed')
    with (binaries / 'e-desktop').open('rb') as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
        for key, pin in pins.items():
            require(image.find(pin.encode()) != -1, f'Missing or stale pin: {key}')


def smoke(stage, tarball, dmg, pins, identity, build):
    from . import finder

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
        app = mount / app_name(build)
        finder.verify(mount, app)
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
        require(info.get('NSSpeechRecognitionUsageDescription'), 'Missing speech recognition usage description')
        require(info['LSMinimumSystemVersion'] == MIN_OS, 'Incorrect macOS deployment target')
        binaries = app / 'Contents/MacOS'
        require(info['CFBundleExecutable'] == 'e-desktop', 'Unexpected Desktop executable')
        check_pins(binaries, pins)
        for name in CLI:
            require(digest(binaries / name) == digest(cli / name), f'CLI and Desktop disagree on {name}')
        for name in (*CLIENTS, *HELPERS):
            check_executable(binaries / name, identity)
        require(info['CFBundleShortVersionString'] == build.version, 'Incorrect application version')
        build.check(binaries / 'e-desktop')
        if identity:
            run('spctl', '--assess', '--type', 'execute', '--verbose=2', app)
            run('spctl', '--assess', '--type', 'open', '--context', 'context:primary-signature', '--verbose=2', dmg)
    finally:
        run('hdiutil', 'detach', mount)
    print('Verified extracted CLI and mounted Desktop, signed siblings, helper pins, notices and microphone metadata.')


def dmg_name(build):
    return f'e-desktop-{build.desktop_label}-macos-arm64.dmg'


def packages(directory, build):
    return directory / archive_name(build, 'macos-arm64'), directory / dmg_name(build)


def package(args, build, stage, out, binaries, pins):
    from . import finder

    volume = stage / 'volume'
    app = volume / app_name(build)
    (app / 'Contents').mkdir(parents=True)
    binaries = binaries.rename(app / 'Contents/MacOS')
    (volume / 'Applications').symlink_to('/Applications')
    resources(app, build, stage)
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
    tarball, dmg = packages(stage, build)
    run('tar', '-czf', tarball, '-C', cli, '.', env={**os.environ, 'COPYFILE_DISABLE': '1'})
    finder.create(stage, volume, app, dmg)
    sign(dmg, args)
    if args.identity:
        notarize(dmg, dmg, args)
    else:
        smoke(stage, tarball, dmg, pins, None, build)
    if not args.identity and (out / app.name).exists():
        shutil.rmtree(out / app.name)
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


def release(args, stage, binaries, build):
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
        build_clients(binaries, pins, build, target_directory(build) / 'cargo')
        check_pins(binaries, pins)
        pack(out / 'clients.tar', binaries, CLIENTS)
    elif args.phase == 'sign-package':
        unpack(out / 'unsigned/clients.tar', binaries, CLIENTS)
        package(args, build, stage, out, binaries, pins)
    elif args.phase == 'smoke':
        smoke(stage, *packages(out, build), pins, args.identity, build)


def main(args, build):
    require(int(platform.mac_ver()[0].split('.')[0]) >= MIN_VERSION[0], f'Requires macOS {MIN_OS} or newer')
    if build.variant != 'debug':
        os.environ['MACOSX_DEPLOYMENT_TARGET'] = MIN_OS
    mode = os.environ.get('MACOS_SIGNING_MODE', 'adhoc')
    require(mode in ('adhoc', 'developer-id'), 'Invalid macOS signing mode')
    if mode == 'developer-id':
        require(build.tag and args.artifacts_dir and args.phase != 'package', 'Use isolated Developer ID release phases')
        if args.phase == 'helpers':
            voice.engines(args.artifacts_dir)
            pack(ROOT / 'helpers.tar', args.artifacts_dir, HELPERS)
            return
        require(re.fullmatch(r'Developer ID Application: [^"\\\x00-\x1f]+ \([A-Z0-9]{10}\)', args.identity or ''),
                'Expected Developer ID Application identity with Team ID')
        require(bool(args.keychain) == (args.phase in ('sign-helpers', 'sign-package')), 'Incorrect signing keychain usage')
        require(bool(args.notary_profile) == (args.phase == 'sign-package'), 'Incorrect notary profile usage')
        with tempfile.TemporaryDirectory(dir=args.artifacts_dir) as tmp:
            stage = Path(tmp)
            binaries = stage / 'binaries'
            binaries.mkdir()
            release(args, stage, binaries, build)
        return
    require(args.phase == 'package' and not any((args.identity, args.keychain, args.notary_profile)),
            'Ad hoc builds cannot use signing credentials')
    target = target_directory(build)
    out = target / 'macos-arm64' / build.folder
    out.mkdir(parents=True, exist_ok=True)
    with exclusive(target / 'macos.lock'), tempfile.TemporaryDirectory(dir=out) as tmp:
        build = build.for_desktop_package()
        stage = Path(tmp)
        binaries = stage / 'binaries'
        binaries.mkdir()
        if args.helpers_dir:
            for name in HELPERS:
                shutil.copy(args.helpers_dir / name, binaries / name)
        else:
            voice.engines(binaries)
        for name in HELPERS:
            sign(binaries / name, args)
        pins = helper_pins(binaries)
        build_clients(binaries, pins, build, target / 'cargo')
        package(args, build, stage, out, binaries, pins)
