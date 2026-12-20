#!/usr/bin/env python3
"""Package the arm64 iOS visitor. Install only on an explicit simulator."""
import argparse
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
NAME = 'e-mobile'
BUNDLE = 'dev.eagent.mobile'


def run(*args):
    subprocess.run(args, check=True, cwd=ROOT)


def package(release, physical):
    os.environ['IPHONEOS_DEPLOYMENT_TARGET'] = '17.0'
    os.environ.pop('SDKROOT', None)
    target = 'aarch64-apple-ios' if physical else 'aarch64-apple-ios-sim'
    profile = 'release' if release else 'debug'
    meta = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--no-deps', '--locked', '--format-version=1'], cwd=ROOT))
    version = next(p['version'] for p in meta['packages'] if p['name'] == NAME)
    output = Path(meta['target_directory']) / target / profile
    output.mkdir(parents=True, exist_ok=True)
    flags = []
    if not physical:
        # CoreSimulator reads simulated entitlements from the main Mach-O, not the ad-hoc signature.
        entitlements = output / 'e-mobile.simulated.plist'
        entitlements.write_bytes(plistlib.dumps({'application-identifier': 'SIMULATOR.' + BUNDLE}))
        for arg in ('-sectcreate', '__TEXT', '__entitlements', str(entitlements)):
            flags.extend(['-C', 'link-arg=' + arg])
    run('cargo', 'rustc', '--locked', '-p', NAME, '--bin', NAME, '--target', target,
        *(['--release'] if release else []), '--', *flags)
    app = output / 'e-mobile.app'
    if app.exists():
        shutil.rmtree(app)
    app.mkdir()
    shutil.copy2(output / NAME, app / NAME)
    orientations = ['UIInterfaceOrientation' + suffix for suffix in
                    ('Portrait', 'LandscapeLeft', 'LandscapeRight')]
    info = dict(CFBundleIdentifier=BUNDLE, CFBundleName='e Mobile', CFBundleExecutable=NAME,
                CFBundlePackageType='APPL', CFBundleShortVersionString=version,
                CFBundleVersion='1', MinimumOSVersion='17.0', UIDeviceFamily=[1, 2],
                CFBundleSupportedPlatforms=['iPhoneOS' if physical else 'iPhoneSimulator'],
                NSLocalNetworkUsageDescription='Connect to your chosen e host on this network.',
                UILaunchScreen={}, CFBundleIconFile='AppIcon.png',
                UISupportedInterfaceOrientations=orientations,
                UIApplicationSceneManifest=dict(UIApplicationSupportsMultipleScenes=False,
                    UISceneConfigurations=dict(UIWindowSceneSessionRoleApplication=[dict(
                        UISceneConfigurationName='Default Configuration',
                        UISceneDelegateClassName='GPUIIosSceneDelegate')])))
    info['UISupportedInterfaceOrientations~ipad'] = orientations + ['UIInterfaceOrientationPortraitUpsideDown']
    (app / 'Info.plist').write_bytes(plistlib.dumps(info))
    run('sips', '-z', '180', '180', ROOT / 'tools/macos/icon.png', '--out', app / 'AppIcon.png')
    licenses = app / 'licenses'
    licenses.mkdir()
    assets = ROOT / 'crates/e-native-ui/assets'
    for path in [ROOT / 'LICENSE-MIT', ROOT / 'LICENSE-APACHE',
                 ROOT / 'crates/e-agent/assets/LICENSE-LUCIDE',
                 ROOT / 'crates/e-tui/assets/licenses/KaTeX-OFL.txt',
                 *assets.glob('agents/LICENSE*'), *assets.glob('fonts/*.txt')]:
        shutil.copy2(path, licenses / path.name)
    if not physical:
        run('codesign', '--force', '--sign', '-', app)
        run('codesign', '--verify', '--strict', app)
    print(app)
    return app


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--release', action='store_true')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--device', metavar='SIMULATOR_UDID', help='Install and launch on a booted simulator')
    mode.add_argument('--unsigned', action='store_true', help='Build for hardware without provisioning')
    args = parser.parse_args()
    app = package(args.release, args.unsigned)
    if args.device:
        from uuid import UUID
        udid = str(UUID(args.device)).upper()
        run('xcrun', 'simctl', 'install', udid, app)
        run('xcrun', 'simctl', 'launch', '--terminate-running-process', udid, BUNDLE)


if __name__ == '__main__':
    main()
