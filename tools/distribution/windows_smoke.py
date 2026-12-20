"""Destructive Setup checks restricted to a fresh hosted Windows runner."""
import json
import os
import re
import sqlite3
import subprocess
import tempfile
import time
import winreg
from contextlib import closing
from pathlib import Path
from zipfile import ZipFile

from . import release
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


def start_and_read_schema(app, state, minimum=1):
    database = state / 'history.sqlite3'
    with subprocess.Popen([app / 'e-server.exe', '--state-dir', state]) as process:
        try:
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline and process.poll() is None:
                if database.exists():
                    with closing(sqlite3.connect(database, timeout=1)) as db:
                        version = db.execute('PRAGMA user_version').fetchone()[0]
                        if version >= minimum:
                            return version
                time.sleep(0.1)
            raise ValueError('Installed e-server did not open history')
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=10)


def upgrade_from_previous(app, state, options, build):
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        previous = release.baseline(folder, build.version)
        require(previous, 'Upgrade rehearsal needs a signed Stable baseline')
        version = previous['version']
        name = release.names(version)['setup']
        run('gh', 'release', 'download', 'v' + version, '--pattern', name, '--dir', folder)
        setup = folder / name
        require({'size': setup.stat().st_size, 'sha256': digest(setup)} == previous['assets'][name],
                'Previous Setup does not match its signed manifest')
        run(setup, *options, '/TASKS=addpath', f'/DIR={app}')
    schema = start_and_read_schema(app, state)
    history, before = seed_upgrade_history(app / 'e.exe', state)
    return schema, [app / 'e.exe', *history], before


def seed_upgrade_history(exe, state):
    chat, binding, record, run_id = ('1' * 32, '2' * 32, '3' * 32, '4' * 32)
    marker = 'History preserved across the Stable upgrade'
    with closing(sqlite3.connect(state / 'history.sqlite3')) as db, db:
        db.execute('PRAGMA foreign_keys = ON')
        db.execute('INSERT INTO conversations (id, workspace, title, saved) VALUES (?, ?, ?, 1)',
                   (chat, str(state.parent), 'Upgrade rehearsal'))
        db.execute('INSERT INTO bindings (conversation, id, agent_instance, compatibility) VALUES (?, ?, ?, ?)',
                   (chat, binding, 'pi', 'branch-history'))
        db.execute('INSERT INTO runs (conversation, binding, id) VALUES (?, ?, ?)', (chat, binding, run_id))
        db.execute('INSERT INTO records (conversation, id, binding, run, body) VALUES (?, ?, ?, ?, ?)',
                   (chat, record, binding, run_id, json.dumps({'kind': 'user', 'text': marker})))
    history = ['--state-dir', state, 'history', 'read', chat]
    before = read_history([exe, *history])
    require(any(row['content'].get('text') == marker for row in before),
            'Previous release did not read the test history')
    return history, before


def read_history(command):
    return [json.loads(line) for line in subprocess.check_output(command, timeout=15).splitlines()]


def smoke(out, names, profile, product, build):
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
        upgrade = build.mode == 'manual' and os.getenv('GITHUB_REF', '').startswith('refs/heads/release/')
        state = temp / 'upgrade-state'
        if upgrade:
            schema, command, previous_history = upgrade_from_previous(app, state, options, build)
        for _ in range(1 if upgrade else 2):
            run(out / names['setup'], *options, '/TASKS=addpath', f'/DIR={app}')
            require(installed(product) and user_path().casefold().split(';').count(str(app).casefold()) == 1,
                    'Incorrect Setup registration')
            for name in FILES:
                require(digest(app / name) == digest(portable / name), 'Setup mismatch: ' + name)
        if upgrade:
            expected = int(re.search(r'const SCHEMA_VERSION: i64 = (\d+);',
                                     Path('crates/e-agent-store/src/storage/db.rs').read_text('utf-8'))[1])
            require(start_and_read_schema(app, state, expected) >= schema, 'History schema regressed')
            require(read_history(command) == previous_history, 'Setup upgrade changed existing history')
            require(original.read_text() == '# original', 'Setup upgrade changed existing configuration')
            print('Upgraded previous Stable Setup and verified saved history, config and PATH')
        history(app / 'e.exe', prod)
        require(not (app / 'data').exists(), 'Setup created private data')
        run(app / 'e-server.exe', '--help')
        (app / 'user.txt').write_text('preserve')
    finally:
        if (app / 'unins000.exe').exists():
            run(app / 'unins000.exe', *options)
    require(not installed(product) and (app / 'user.txt').is_file() and user_path() == before, 'Uninstall failed')
