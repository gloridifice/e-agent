"""Package e Desktop on the native Windows x64, GNU/Linux x64 or macOS arm64 host."""
import argparse
import os
import platform
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from distribution.build import ROOT, Build, require


def warm(build):
    import tempfile
    from distribution import voice
    from distribution.build import build_clients, helper_pins, target_directory

    if sys.platform == 'win32':
        from distribution.windows import toolchain
        toolchain()
    elif sys.platform == 'darwin':
        from distribution.macos import MIN_OS
        os.environ['MACOSX_DEPLOYMENT_TARGET'] = MIN_OS
    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp)
        voice.engines(stage)
        pins = helper_pins(stage, '.exe' if sys.platform == 'win32' else '')
        build_clients(stage, pins, build, target_directory(build) / 'cargo')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('phase', nargs='?', default='package', choices=[
        'package', 'helpers', 'sign-helpers', 'build-clients', 'sign-package', 'smoke',
        'preview-tag', 'check-source', 'check', 'sign', 'verify', 'publish', 'cli',
        'warm', 'seal', 'preflight', 'promote'])
    parser.add_argument('--target', help='Stable standalone CLI target')
    parser.add_argument('--mode', choices=['local', 'manual', 'candidate', 'stable', 'preview'], default='local')
    parser.add_argument('--variant', choices=['release', 'preview', 'debug'], help='Local only (default release)')
    parser.add_argument('--compiler', type=Path, help='Local Windows Inno Setup compiler')
    parser.add_argument('--crt-dir', type=Path, help='Local Windows x64 CRT directory')
    parser.add_argument('--portable-only', action='store_true', help='Skip local Windows Setup')
    parser.add_argument('--helpers-dir', type=Path, help='Local macOS prebuilt voice helpers')
    parser.add_argument('--artifacts-dir', type=Path, help='CI transfer directory')
    parser.add_argument('--identity', help='Developer ID Application identity for certified CI phases')
    parser.add_argument('--keychain', type=Path)
    parser.add_argument('--notary-profile')
    args = parser.parse_args()
    for name in ('compiler', 'crt_dir', 'helpers_dir', 'artifacts_dir', 'keychain'):
        if path := getattr(args, name):
            setattr(args, name, path.resolve())
    os.chdir(ROOT)
    windows = platform.system() == 'Windows' and platform.machine().lower() in ('amd64', 'x86_64')
    mac = platform.system() == 'Darwin' and platform.machine() == 'arm64'
    if args.compiler or args.crt_dir or args.portable_only:
        require(windows and args.mode == 'local', 'Windows overrides are local only')
    if args.helpers_dir:
        require(mac and args.mode == 'local', 'Helper overrides are local macOS only')
    if args.phase == 'preview-tag':
        from distribution.publish import preview_tag
        preview_tag()
        return
    if args.phase == 'preflight':
        from distribution.promotion import preflight
        preflight()
        return
    build = Build.select(args.mode, args.variant)
    if args.phase == 'warm':
        require(build.mode == 'manual', 'Warm builds require manual mode')
        warm(build)
    elif args.phase in ('seal', 'promote'):
        from distribution.promotion import transfer
        require(args.artifacts_dir, 'Missing artifacts directory')
        transfer(args.phase, args.artifacts_dir, build)
    elif args.phase == 'check-source':
        require(build.mode in ('stable', 'preview'), 'Published release source required')
    elif args.phase == 'check':
        from distribution.build import target_directory
        target_directory(build)
    elif args.phase == 'cli':
        from distribution import cli
        cli.package(build, args.target)
    elif args.phase in ('sign', 'verify', 'publish'):
        from distribution.publish import distribution
        require(build.mode in ('stable', 'preview') and args.artifacts_dir, 'Release tag and artifacts required')
        distribution(args.phase, args.artifacts_dir, build)
    elif mac:
        from distribution import macos
        macos.main(args, build)
    elif windows:
        require(args.phase == 'package' and not any((args.keychain, args.identity, args.notary_profile)),
                'Unsupported Windows signing or phase')
        from distribution import windows as native
        native.package(args, build)
    elif sys.platform == 'linux' and platform.machine() == 'x86_64':
        require(args.phase == 'package' and not any((args.keychain, args.identity, args.notary_profile)),
                'Unsupported Linux signing or phase')
        from distribution import linux
        linux.package(build)
    else:
        parser.error('Use Windows x64, GNU/Linux x64 or Apple Silicon macOS for desktop builds')


if __name__ == '__main__':
    try:
        main()
    except ValueError as error:
        raise SystemExit(str(error)) from error
