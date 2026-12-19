"""Destructive Setup checks restricted to a fresh hosted Windows runner."""
import os
import subprocess
import winreg
from pathlib import Path
from zipfile import ZipFile

from .build import digest, require, run
from .release import FILES


def history(exe, root):
    require(not subprocess.check_output([exe, 'history', 'list']) and not root.exists(), 'Expected empty history')
    root.touch(exist_ok=False)
    try:
        blocked = subprocess.run([exe, 'history', 'list'], check=False, capture_output=True)
        require(blocked.returncode == 1 and b'unsafe history storage path' in blocked.stderr + blocked.stdout,
                f'{exe} did not reject blocked storage {root}')
    finally:
        root.unlink()


def user_path():
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, 'Environment') as key:
        try:
            return winreg.QueryValueEx(key, 'Path')[0]
        except FileNotFoundError:
            return ''


def installed(product):
    key = rf'Software\Microsoft\Windows\CurrentVersion\Uninstall\{product}_is1'
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key):
            return True
    except FileNotFoundError:
        return False


def smoke(out, names, profile, product):
    require(os.getenv('GITHUB_ACTIONS') == 'true' and os.getenv('RUNNER_ENVIRONMENT') == 'github-hosted',
            'Setup smoke requires a disposable GitHub-hosted runner')
    temp = Path(os.environ['RUNNER_TEMP'])
    portable, app = temp / '便携 package', temp / 'installed 应用'
    local = Path(os.environ['LOCALAPPDATA'])
    config, prod, dev = Path(os.environ['APPDATA']) / 'e', local / 'e-agent', local / 'e-agent-dev'
    require(not installed(product) and not any(p.exists() for p in (config, prod, dev, app, portable)), 'Expected clean runner')
    with ZipFile(out / names['portable']) as archive:
        archive.extractall(portable)
    (config / 'themes').mkdir(parents=True)
    original, seed = config / 'themes/example.toml', dev / 'config/themes/example.toml'
    original.write_text('# original')
    (config / 'desktop-v1.json').write_text('{}')
    history(profile / 'e.exe', dev / 'state')
    require(not prod.exists() and not (dev / 'config/desktop-v1.json').exists() and seed.read_text() == '# original',
            'Unexpected development seed')
    seed.write_text('# local')
    run(profile / 'e.exe', 'history', 'list')
    require(seed.read_text() == '# local' and original.read_text() == '# original', 'Configuration isolation failed')
    history(portable / 'e.exe', prod)
    require(not (portable / 'data').exists(), 'Default ZIP created private data')
    (portable / 'portable.flag').touch()
    history(portable / 'e.exe', portable / 'data/state')
    require(not prod.exists(), 'Flagged ZIP touched production storage')
    before = user_path()
    options = ['/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART']
    try:
        for _ in range(2):
            run(out / names['setup'], *options, '/TASKS=addpath', f'/DIR={app}')
            require(installed(product) and user_path().casefold().split(';').count(str(app).casefold()) == 1,
                    'Incorrect Setup registration')
            for name in FILES:
                require(digest(app / name) == digest(portable / name), 'Setup mismatch: ' + name)
        history(app / 'e.exe', prod)
        require(not (app / 'data').exists(), 'Setup created private data')
        run(app / 'e-server.exe', '--help')
        (app / 'user.txt').write_text('preserve')
    finally:
        if (app / 'unins000.exe').exists():
            run(app / 'unins000.exe', *options)
    require(not installed(product) and (app / 'user.txt').is_file() and user_path() == before, 'Uninstall failed')
