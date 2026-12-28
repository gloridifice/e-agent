"""Build a signed, copyable Windows x64 update rehearsal without publishing anything."""
import argparse
import base64
import json
import os
import shutil
import sys
import tempfile
from datetime import UTC, datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from distribution import release, signing, voice, windows
from distribution.build import (LOCAL_PACKAGE_TIME_ENV, ROOT, Build, digest, exclusive, helper_pins, preview_number,
                                require, run, workspace_version)
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

START = r'''@echo off
setlocal
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start.ps1"
if errorlevel 1 pause
'''
START_PS = r'''$ErrorActionPreference = 'Stop'
$env:EAGENT_CONFIG_DIR = $null
$app = Join-Path $PSScriptRoot 'app'
$workspace = Join-Path $PSScriptRoot 'workspace'
$feed = Join-Path $PSScriptRoot 'feed'
# Initialize storage using the bundled CLI so the portable roots get the correct ACLs.
& (Join-Path $app 'e.exe') history list | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Could not initialize private portable storage.' }
foreach ($name in @('config.toml', 'desktop-v1.json')) {
    $dest = Join-Path $app ('data\config\' + $name)
    if (-not (Test-Path -LiteralPath $dest)) {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot ('seed\' + $name)) -Destination $dest
    }
}
Start-Process -FilePath (Join-Path $app 'e-desktop.exe') -WorkingDirectory $workspace -ArgumentList ('--update-dir "' + $feed + '"')
'''
RESET_CMD = r'''@echo off
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0Reset.ps1"
if errorlevel 1 pause
'''
RESET = r'''$ErrorActionPreference = 'Stop'
$app = Join-Path $PSScriptRoot 'app'
$exe = Join-Path $app 'e-desktop.exe'
$seed = Join-Path $PSScriptRoot 'seed\e-desktop.exe'
$guard = $null
$tmp = Join-Path $app ('.reset-' + [Guid]::NewGuid().ToString('N'))
try {
    $guard = [IO.File]::Open((Join-Path $app '.e-desktop-update.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
    if ((Get-FileHash -LiteralPath $seed -Algorithm SHA256).Hash.ToLowerInvariant() -ne '@DIGEST@') {
        throw 'Generation A seed is damaged. Use a fresh copy of the rehearsal.'
    }
    [IO.File]::Copy($seed, $tmp)
    [IO.File]::Replace($tmp, $exe, ($tmp + '.backup'))
    Remove-Item -LiteralPath ($tmp + '.backup')
    Write-Output 'Generation A restored. Private settings and history were kept.'
} catch {
    Write-Error ('Reset failed. Close all rehearsal Desktop windows before retrying. ' + $_)
} finally {
    if ($guard) { $guard.Dispose() }
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp }
}
'''


def make_feed(app, directory, build, key, public, full):
    directory.mkdir(parents=True)
    inputs = {kind: release.info(json.dumps({n: digest(app / n) for n in members}, sort_keys=True).encode())['sha256']
              for kind, members in [('client', release.CLIENT), ('server', release.SERVER)]}
    parts = release.components(app, directory, build.version, inputs, None)
    for part in parts.values():
        part['revision'] = preview_number(build.tag)
    release.write_update_archives(app, directory, build, client_only=not full)
    names = release.names(build.label)
    bundles = [directory / names[kind] for kind in (('client', 'update') if full else ('client',))]
    manifest = dict(build.manifest(release.TARGET), ipcVersion=release.ipc_version(), components=parts,
                    assets={bundle.name: {'size': bundle.stat().st_size, 'sha256': digest(bundle)} for bundle in bundles})
    file = release.manifest_path(directory, build)
    file.write_bytes((json.dumps(manifest, indent=2, sort_keys=True) + '\n').encode('utf-8'))
    file.with_suffix('.json.sig').write_bytes(key.sign(file.read_bytes()))
    signing.verify(file, public)
    return file, bundles


def prepare_launchers(demo, tags, full, fail_probe):
    app, seed = demo / 'app', demo / 'seed'
    (app / 'portable.bundle').write_text('Windows desktop update rehearsal\n', 'ascii')
    (app / 'portable.flag').touch()
    (seed / 'config.toml').write_text(
        '[agents]\ndisabled = ["pi", "codex", "dsh", "antigravity", "claude", "cursor"]\n', 'utf-8')
    saved = dict(layout={'root': {'Dock': {'id': 1, 'tabs': [0], 'active': 0, 'folded': None}},
                         'focused': 1, 'maximized': None}, tabs={}, preview={}, aliases={},
                 projects=[], collapsed=[], reduced=False, language='zh-CN')
    (seed / 'desktop-v1.json').write_text(json.dumps(saved), 'utf-8')
    (demo / 'workspace').mkdir(exist_ok=True)
    (demo / 'Start.cmd').write_text(START, 'ascii', newline='\r\n')
    (demo / 'Start.ps1').write_text(START_PS, 'ascii', newline='\r\n')
    if not full:
        (demo / 'Reset.cmd').write_text(RESET_CMD, 'ascii', newline='\r\n')
        (demo / 'Reset.ps1').write_text(RESET.replace('@DIGEST@', digest(seed / 'e-desktop.exe')), 'ascii', newline='\r\n')
    confirmation = 'The confirmation should say that the local service will restart.\n' if full else ''
    result = (f'Desktop should reopen at {tags[0]} and report rollback after service startup fails.\n'
              if fail_probe else f'The new Desktop should show {tags[1]}, with no update button.\n')
    repeat = ('Copy this folder before the first run if you want to rehearse again.\n'
              if full else 'Close Desktop and use Reset.cmd to restore the original executable without changing data.\n')
    (demo / 'Instructions.txt').write_text(
        f'Double-click Start.cmd. Look for Update rehearsal and {tags[0]} in the title bar.\n'
        'Click the circular download arrow after Help. When it turns green, click it again.\n'
        'Choose Restart and update, or choose whether to reopen any open conversations.\n'
        f'{confirmation}{result}{repeat}'
        'Uses only the local feed. No agent accounts are configured. Personal data stays outside the demo.\n', 'utf-8')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, required=True, help='New output directory outside the checkout')
    parser.add_argument('--target-dir', type=Path, required=True, help='Disposable Cargo target directory outside the checkout and demo')
    parser.add_argument('--helpers', type=Path, help='Reuse speech helpers from a trusted Windows x64 package')
    parser.add_argument('--full', action='store_true', help='Rehearse replacing Desktop, CLI and service together')
    parser.add_argument('--fail-probe', action='store_true', help='With --full, sign an unlaunchable candidate service and expect rollback')
    parser.add_argument('--day', default=datetime.now(UTC).strftime('%Y%m%d'), help='UTC date for the two Preview tags')
    args = parser.parse_args()
    if args.fail_probe and not args.full:
        parser.error('--fail-probe requires --full')
    require(sys.platform == 'win32', 'Windows x64 only')
    os.chdir(ROOT)
    out, target = args.out.resolve(), args.target_dir.resolve()
    helpers = args.helpers and args.helpers.resolve()
    require(not any(p.is_relative_to(ROOT) or ROOT.is_relative_to(p) for p in (out, target)), 'Use separate paths outside the checkout')
    require(not (out.is_relative_to(target) or target.is_relative_to(out)), 'Cargo outputs and demo must be separate')
    require(not out.exists(), 'Refusing to overwrite an existing rehearsal')
    require(not target.exists() or (target / '.e-update-rehearsal-build').is_file(),
            'Use a fresh or previously initialized rehearsal Cargo target directory')
    target.mkdir(parents=True, exist_ok=True)
    (target / '.e-update-rehearsal-build').touch()
    builds = [Build(workspace_version(), 'preview', 'rehearsal', f'preview-{args.day}.{n}') for n in (1, 2)]
    for build in builds:
        preview_number(build.tag)
    key = Ed25519PrivateKey.generate()
    public = base64.b64encode(key.public_key().public_bytes(Encoding.DER, PublicFormat.SubjectPublicKeyInfo)).decode('ascii')
    vs = windows.toolchain()
    env = dict(os.environ, E_DESKTOP_UPDATE_CHANNEL='disabled', E_DESKTOP_REHEARSAL_PUBLIC_KEY=public,
               GITHUB_REPOSITORY='offline/update-rehearsal')
    for name in ('E_DESKTOP_PUBLIC_KEY', 'E_DESKTOP_PREVIEW_TAG', LOCAL_PACKAGE_TIME_ENV, 'EAGENT_CONFIG_DIR'):
        env.pop(name, None)
    out.parent.mkdir(parents=True, exist_ok=True)
    with exclusive(target / '.e-update-rehearsal.lock'), tempfile.TemporaryDirectory(prefix='e-rehearsal-', dir=out.parent) as tmp:
        demo = Path(tmp) / 'delivery'
        app = demo / 'app'
        app.mkdir(parents=True)
        if helpers is None:
            voice.engines(app)
        else:
            for name in release.ENGINES:
                shutil.copyfile(helpers / name, app / name)
        env.update(helper_pins(app, '.exe'))
        cargo = ['cargo', 'build', '--locked', '--release', '--target-dir', target]
        run(*cargo, '-p', 'e-agent', '--features', 'e-agent/lan', '--bin', 'e', '--bin', 'e-server', env=env)
        profile = target / 'release'
        for name in ('e.exe', 'e-server.exe'):
            shutil.copyfile(profile / name, app / name)
        seed = demo / 'seed'
        seed.mkdir()
        for n, build in enumerate(builds):
            run(*cargo, '-p', 'e-desktop', '--features', 'update-rehearsal', '--bin', 'e-desktop',
                env=dict(env, E_DESKTOP_REHEARSAL_TAG=build.tag))
            shutil.copyfile(profile / 'e-desktop.exe', app / 'e-desktop.exe')
            if n == 0:
                windows.stage_runtime(app, vs, None)
                shutil.copyfile(app / 'e-desktop.exe', seed / 'e-desktop.exe')
            elif args.full:
                # A trailing PE overlay changes the signed bytes without changing the running CLI or service.
                for name in ('e.exe', 'e-server.exe'):
                    with (app / name).open('ab') as binary:
                        binary.write(f'Offline update rehearsal {build.tag}'.encode('ascii'))
                if args.fail_probe:
                    (app / 'e-server.exe').write_bytes(b'Unlaunchable rehearsal candidate')
            build.check(app / 'e-desktop.exe', rehearsal_key=public)
            # Only the candidate archive is needed in the selected feed. The signed A
            # manifest remains resolvable by tag, just like the published baseline.
            os.environ['GITHUB_REPOSITORY'] = env['GITHUB_REPOSITORY']
            directory = demo / 'feed' / 'releases' / build.tag if n == 0 else Path(tmp) / 'candidate'
            file, bundles = make_feed(app, directory, build, key, public, args.full)
            if n == 0:
                for bundle in bundles:
                    bundle.unlink()
            else:
                for item in (file, file.with_suffix('.json.sig'), *bundles):
                    item.rename(demo / 'feed' / item.name)
        shutil.copyfile(seed / 'e-desktop.exe', app / 'e-desktop.exe')
        if args.full:
            for name in ('e.exe', 'e-server.exe'):
                shutil.copyfile(profile / name, app / name)
        prepare_launchers(demo, [build.tag for build in builds], args.full, args.fail_probe)
        demo.rename(out)
    print(f'Signed Windows x64 demo: {out / "Start.cmd"}')


if __name__ == '__main__':
    main()
