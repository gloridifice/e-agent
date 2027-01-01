import base64
import hashlib
import io
import json
import os
import re
import shutil
import stat
import subprocess
import tempfile
import unittest
from contextlib import chdir, redirect_stdout
from datetime import datetime
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import (
    Encoding,
    NoEncryption,
    PrivateFormat,
    PublicFormat,
)

from . import linux, macos, promotion, publish, release, signing
from .build import Build, key_fingerprint, preview_number, workspace_version


def test_anchor():
    return base64.b64encode(Ed25519PrivateKey.generate().public_key().public_bytes(
        Encoding.DER, PublicFormat.SubjectPublicKeyInfo)).decode('ascii')


def reported_size(file, size):
    # Exercise the real manifest and digest paths without allocating large test archives.
    original = Path.stat

    def read_stat(path, **kwargs):
        info = original(path, **kwargs)
        if path != file:
            return info
        fields = list(info)
        fields[stat.ST_SIZE] = size
        return os.stat_result(fields)

    return patch.object(Path, 'stat', read_stat)


class ReleaseContract(unittest.TestCase):
    def test_local_desktop_artifacts_share_one_stamp_without_changing_release_labels(self):
        tag = 'preview-20261228.1'
        for mode, variant, release_tag, label, stamp in (
            ('local', 'preview', '', '0.5.0-preview', '26.1228.1235'),
            ('local', 'release', '', '0.5.0', '26.1228.1235'),
            ('local', 'debug', '', '0.5.0-debug', None),
            ('manual', 'release', '', '0.5.0', None),
            ('stable', 'release', 'v0.5.0', '0.5.0', None),
            ('preview', 'preview', tag, tag, None),
            ('rehearsal', 'preview', tag, tag, None),
        ):
            with self.subTest(mode=mode, variant=variant), patch(f'{Build.__module__}.datetime', wraps=datetime) as clock:
                clock.now.side_effect = [datetime(2026, 12, 28, 12, 35), datetime(2026, 12, 28, 12, 36)]
                build = Build('0.5.0', variant, mode, release_tag).for_desktop_package()
                names = release.names(build.desktop_label)
                tarball, dmg = macos.packages(Path('.'), build)
                desktop = label + ('-26.1228.1235' if stamp else '')
                self.assertEqual(names['setup'], f'e-desktop-{desktop}-windows-x64-setup.exe')
                self.assertEqual(names['portable'], f'e-desktop-{desktop}-windows-x64-portable.zip')
                self.assertEqual(dmg.name, f'e-desktop-{desktop}-macos-arm64.dmg')
                self.assertEqual(tarball.name, f'TUIONLY_e-tui-{label}-macos-arm64.tar.gz')
                self.assertEqual(build.local_package_time, stamp)
                self.assertEqual(build.label, label)
                self.assertEqual(clock.now.call_count, int(stamp is not None))

    def test_server_fingerprint_tracks_native_source_but_not_non_server_source(self):
        version = workspace_version()
        build = Build(version, 'release', 'stable', 'v' + version)
        adapter = 'crates/adapters/e-adapter-cursor/src/session.rs'
        frontend = 'crates/e-tui/src/app.rs'
        roots = {
            'e-server': 'crates/e-server',
            'e-adapter-cursor': 'crates/adapters/e-adapter-cursor',
            'e-tui': 'crates/e-tui',
        }
        revisions = {adapter: b'old adapter', frontend: b'old frontend'}
        read_bytes = Path.read_bytes

        def run(*args):
            match args[:2]:
                case ('cargo', 'tree'):
                    return f'e-server v{version}\ne-adapter-cursor v{version}\n'
                case ('cargo', 'metadata'):
                    return json.dumps({'packages': [
                        {'name': pkg, 'version': version,
                         'manifest_path': str(Path.cwd() / root / 'Cargo.toml')}
                        for pkg, root in roots.items()
                    ]})
                case ('git', 'ls-files'):
                    return '\0'.join(revisions)
                case _:
                    return 'fixture build input'

        def bytes_for(path):
            key = path.as_posix()
            return revisions[key] if key in revisions else read_bytes(path)

        with (tempfile.TemporaryDirectory() as temp, patch.object(release, 'run', side_effect=run),
              patch.object(Path, 'read_bytes', bytes_for), patch.dict(os.environ, UPDATE_PUBLIC_KEY=test_anchor())):
            stage = Path(temp)
            for name in release.ENGINES + ('vcruntime140.dll',):
                (stage / name).write_bytes(b'unchanged binary input')
            before = release.inputs(stage, build)
            revisions[frontend] = b'new frontend'
            frontend_only = release.inputs(stage, build)
            self.assertEqual(before['server'], frontend_only['server'])
            self.assertNotEqual(before['client'], frontend_only['client'])
            with patch.dict(os.environ, UPDATE_PUBLIC_KEY=test_anchor()):
                rotated = release.inputs(stage, build)
                self.assertEqual(frontend_only['server'], rotated['server'])
                self.assertNotEqual(frontend_only['client'], rotated['client'])
            revisions[adapter] = b'new adapter'
            self.assertNotEqual(frontend_only['server'], release.inputs(stage, build)['server'])

    def test_revision_and_byte_reuse_across_skipped_releases(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            previous = None
            for number, (client, server) in enumerate([(1, 1), (2, 1), (2, 2), (3, 3)], 1):
                version = f'1.0.{number}'
                for name in release.FILES:
                    (root / name).write_bytes(bytes([number]))
                parts = release.components(root, root, version, {'client': str(client), 'server': str(server)}, previous)
                self.assertEqual((parts['client']['revision'], parts['server']['revision']), (client, server))
                with ZipFile(root / release.names(version)['update'], 'w') as archive:
                    for name in release.FILES:
                        origin = (1, 2, 2, 4) if name in release.CLIENT else (1, 1, 3, 4)
                        self.assertEqual((root / name).read_bytes(), bytes([origin[number - 1]]))
                        archive.write(root / name, name)
                previous = {'version': version, 'components': parts}
            previous['components']['server']['files']['e-server.exe']['sha256'] = '0' * 64
            with self.assertRaisesRegex(ValueError, 'Corrupt reused component'):
                release.components(root, root, '1.0.5', {'client': '4', 'server': '3'}, previous)

    def test_stable_reuses_signed_full_bundle_across_rename(self):
        for name in ('e-desktop-0.3.0-windows-x64-update.zip', 'UPDATER_0.3.0-windows-x64-full.zip'):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                cache = root / 'cache'
                cache.mkdir()
                with ZipFile(root / name, 'w') as archive:
                    for member in release.FILES:
                        archive.writestr(member, b'previous')
                parts = {kind: {'inputs': 'same', 'files': {n: release.info(b'previous') for n in members}}
                         for kind, members in [('client', release.CLIENT), ('server', release.SERVER)]}
                manifest = root / 'latest.json'
                manifest.write_text(json.dumps({
                    'version': '0.3.0', 'target': 'windows-x64', 'channel': 'stable', 'schemaVersion': 1,
                    'components': parts, 'assets': {name: release.info((root / name).read_bytes())},
                }))
                signing.sign([manifest], test=True)

                def download(args, source=root, **kwargs):
                    shutil.copy(source / args[args.index('--pattern') + 1], args[args.index('--dir') + 1])

                with (patch.dict(os.environ, UPDATE_PUBLIC_KEY=(root / 'test-public-key.txt').read_text()),
                      patch.object(release, 'run', return_value='v0.3.0'),
                      patch.object(release.subprocess, 'run', side_effect=download)):
                    previous = release.baseline(cache, '0.3.1')
                release.components(root, cache, '0.3.1', {'client': 'same', 'server': 'same'}, previous)
                self.assertEqual((root / 'e-server.exe').read_bytes(), b'previous')

    def test_prepare_checks_reused_client_with_its_original_version(self):
        # The service advances without changing the client build inputs.
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            stage = root / 'stage'
            out = root / 'out'
            (stage / 'licenses').mkdir(parents=True)
            out.mkdir()
            for name in release.FILES:
                (stage / name).write_bytes(b'new build')
            tag, prior = '1.2.4', '1.2.3'
            build = Build(tag, 'release', 'stable', 'v' + tag)
            old = {'revision': 1, 'builtVersion': prior, 'inputs': 'unchanged'}
            ipc = int(Path('crates/e-runtime/src/local_ipc.rs').read_text('utf-8')
                      .split('pub const PROTOCOL_VERSION: u32 = ')[1].split(';')[0])
            previous = {'version': prior, 'ipcVersion': ipc,
                        'components': {'client': old, 'server': {'revision': 1, 'inputs': 'old'}}}

            def baseline(destination, _version):
                with ZipFile(destination / release.names(prior)['update'], 'w') as archive:
                    for name in release.CLIENT:
                        archive.writestr(name, reused)
                old['files'] = {name: release.info(reused.encode()) for name in release.CLIENT}
                return previous

            def inspect(args, **_kwargs):
                exe, flag = args
                self.assertEqual(flag, '--build-info')
                self.assertTrue(exe.samefile(stage / 'e-desktop.exe'))
                return exe.read_text('utf-8')

            key = test_anchor()
            anchor = {'updateTrust': 'stable', 'updateKeySha256': key_fingerprint(key)}
            with (patch.object(release, 'baseline', side_effect=baseline),
                  patch.object(release, 'inputs', return_value={'client': 'unchanged', 'server': 'new'}),
                  patch.object(release.subprocess, 'check_output', side_effect=inspect),
                  patch.dict(os.environ, RELEASE_TAG='v' + tag, GITHUB_REPOSITORY='test/repository', UPDATE_PUBLIC_KEY=key)):
                for version, variant, capabilities, channel in [(prior, 'preview', ['device-entry'], 'stable'),
                                                                (prior, 'release', ['device-entry'], 'stable'),
                                                                (tag, 'release', [], 'stable'),
                                                                (prior, 'release', [], 'disabled'),
                                                                (prior, 'release', ['update-rehearsal'], 'stable')]:
                    with self.subTest(version=version, variant=variant, capabilities=capabilities):
                        reused = json.dumps({'version': version, 'variant': variant, 'capabilities': capabilities,
                                                 'channel': channel, 'previewTag': None, **anchor})
                        with self.assertRaisesRegex(ValueError, f'Expected Desktop release {prior}'):
                            release.prepare(stage, out, build)
                        self.assertEqual(list(out.iterdir()), [])
                reused = json.dumps({'version': prior, 'variant': 'release', 'capabilities': [], 'channel': 'stable', 'previewTag': None, **anchor})
                release.prepare(stage, out, build)
                manifest = json.loads((out / 'latest.json').read_text('utf-8'))
                self.assertEqual(manifest['version'], tag)
                self.assertEqual(manifest['components']['client']['builtVersion'], prior)
                self.assertTrue((out / 'UPDATER_1.2.4-windows-x64-client.zip').is_file())
                with ZipFile(out / 'UPDATER_1.2.4-windows-x64-full.zip') as archive:
                    self.assertEqual(archive.read('e-desktop.exe'), reused.encode())

    def test_detached_signature_authenticates_exact_bytes(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            manifest = root / 'latest.json'
            manifest.write_bytes(json.dumps({'version': '2.3.0'}).encode())
            signing.sign([manifest], test=True)
            with patch.dict(os.environ, UPDATE_PUBLIC_KEY=(root / 'test-public-key.txt').read_text()):
                signing.verify(manifest)
                manifest.write_bytes(manifest.read_bytes() + b'\n')
                with self.assertRaises(InvalidSignature):
                    signing.verify(manifest)

    def test_publication_requires_matching_event_and_ref(self):
        version = workspace_version()
        tag = 'preview-20261219.1'
        stable = f'refs/tags/v{version}'
        master = 'refs/heads/master'
        for event, ref, protected, allowed in (
            ('workflow_dispatch', master, 'true', True),
            ('push', stable, 'true', True),
            ('push', master, 'true', False),
            ('workflow_dispatch', stable, 'true', False),
            ('workflow_dispatch', 'refs/heads/dev/main', 'true', False),
            ('workflow_dispatch', 'refs/heads/Master', 'true', False),
            ('workflow_dispatch', master, 'false', True),
            ('workflow_dispatch', 'refs/heads/release/0.5.4', 'false', False),
            ('push', stable, 'false', False),
            ('push', 'refs/tags/v99.0.0', 'true', False),
            ('push', stable + '-rc.1', 'true', False),
            ('push', f'refs/tags/{tag}', 'true', False),
        ):
            with (self.subTest(event=event, ref=ref, protected=protected),
                  patch.dict(os.environ, GITHUB_ACTIONS='true', RELEASE_TAG=tag, GITHUB_EVENT_NAME=event,
                             GITHUB_REF=ref, GITHUB_REF_PROTECTED=protected)):
                if allowed:
                    build = Build.select('preview')
                    self.assertEqual((build.channel, build.variant, build.preview_tag), ('preview', 'preview', tag))
                else:
                    with self.assertRaisesRegex(ValueError, 'protected.*workspace tag'):
                        Build.select('preview')
        with patch.dict(os.environ, GITHUB_ACTIONS='true', RELEASE_TAG='v' + version, GITHUB_EVENT_NAME='push',
                        GITHUB_REF=stable, GITHUB_REF_PROTECTED='false'):
            self.assertEqual(Build.select('local', 'preview').channel, 'disabled')
            self.assertEqual(Build.select('stable').channel, 'stable')
            with self.assertRaises(ValueError):
                Build.select('stable', 'preview')
            with self.assertRaises(ValueError):
                Build.select('candidate')
            os.environ['GITHUB_REF'] = f'refs/heads/release/{version}'
            self.assertEqual(Build.select('candidate').channel, 'stable')
            with self.assertRaises(ValueError):
                Build.select('stable')
        self.assertLess(preview_number('preview-20261218.9999'), preview_number(tag))

    def test_notes_lead_with_desktop_links_for_each_release_tag(self):
        with (tempfile.TemporaryDirectory() as temp,
              patch.dict(os.environ, GITHUB_REPOSITORY='test/repository', MACOS_SIGNING_MODE='adhoc')):
            notes = Path(temp) / 'RELEASE_NOTES.md'
            for build, label in [(Build('1.2.3', 'release', 'stable', 'v1.2.3'), '1.2.3'),
                                 (Build('1.2.3', 'preview', 'preview', 'preview-20261219.2'), 'preview-20261219.2')]:
                with self.subTest(tag=build.tag):
                    notes.unlink(missing_ok=True)
                    version_heading = '## v1.2.3 - 2026-12-23'
                    changes = '### Features\n- Add a feature ([abc1234](https://example.com/commit/abc1234))'
                    if not build.preview_tag:
                        notes.write_text(f'{version_heading}\n\n{changes}\n', 'utf-8')
                    publish.write_notes(notes, build, 'abc')
                    body = notes.read_text('utf-8')
                    header = body.partition(version_heading)[0]
                    prefix = f'https://github.com/test/repository/releases/download/{build.tag}/e-desktop-{label}-'
                    suffixes = ('windows-x64-setup.exe', 'windows-x64-portable.zip', 'macos-arm64.dmg',
                                'linux-x64.AppImage', 'linux-x64.deb', 'linux-x64.rpm')
                    self.assertCountEqual(re.findall(r'\]\(([^)]+)\)', header), [prefix + s for s in suffixes])
                    if build.preview_tag:
                        self.assertNotIn('<details', body)
                    else:
                        self.assertTrue(body.endswith(
                            f'{version_heading}\n\n<details>\n<summary>View full changelog</summary>\n\n'
                            f'{changes}\n\n</details>\n\nSource: `abc`\n'))

    def test_linux_package_identity_includes_application_version_and_separates_channels(self):
        for build, expected in [
            (Build('0.5.0', 'preview', 'local'), ('e-desktop-preview', '0.5.0~preview', 'e-desktop')),
            (Build('0.5.0', 'preview', 'preview', 'preview-20261219.10'),
             ('e-desktop-preview', '20261219.10+0.5.0', 'e-desktop')),
            (Build('0.5.0', 'release', 'stable', 'v0.5.0'), ('e-desktop', '0.5.0', 'e-desktop-preview')),
        ]:
            with self.subTest(build=build):
                self.assertEqual(linux.identity(build), expected)

    @staticmethod
    def linux_upgrade_pairs():
        def preview(version, tag=''):
            return linux.identity(Build(version, 'preview', 'preview' if tag else 'local', tag))[1]

        versions = ['0.0', preview('0.5.0'), preview('0.5.9'), preview('0.5.10'), '20261219.8',
                    preview('0.5.10', 'preview-20261219.9'), preview('0.5.10', 'preview-20261219.10'),
                    preview('0.5.0', 'preview-20261220.1')]
        yield from zip(versions, versions[1:])
        yield preview('0.5.0'), '0.5.0'

    @unittest.skipUnless(shutil.which('dpkg'), 'requires dpkg')
    def test_linux_deb_upgrade_order(self):
        for old, new in self.linux_upgrade_pairs():
            with self.subTest(old=old, new=new):
                subprocess.run(['dpkg', '--compare-versions', old + '-1', 'lt', new + '-1'], check=True)

    @unittest.skipUnless(shutil.which('rpm'), 'requires rpm')
    def test_linux_rpm_upgrade_order(self):
        for old, new in self.linux_upgrade_pairs():
            with self.subTest(old=old, new=new):
                expr = f'%{{lua:print(rpm.vercmp("{old}", "{new}"))}}'
                self.assertEqual(subprocess.check_output(['rpm', '--eval', expr], text=True).strip(), '-1')

    def test_linux_manifest_bounds_each_download(self):
        build = Build('0.10.0', 'release', 'stable', 'v0.10.0')
        limit = 512 * 1024 * 1024
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, GITHUB_REPOSITORY='test/repository'):
            root = Path(temp)
            files = [root / name for name in linux.names(build).values()]
            for file in files:
                file.write_bytes(b'x')
            for file in files:
                for size in (1, limit - 1, limit):
                    with self.subTest(file=file.name, size=size), reported_size(file, size):
                        path = linux.manifest(root, build, create=True)
                        self.assertEqual(json.loads(path.read_bytes())['assets'][file.name]['size'], size)
                        linux.manifest(root, build)
                for size in (0, limit + 1):
                    with self.subTest(file=file.name, size=size), reported_size(file, size):
                        reason = rf'{re.escape(file.name)}.*{size} bytes.*{limit}'
                        with self.assertRaisesRegex(ValueError, reason):
                            linux.manifest(root, build, create=True)
                        with self.assertRaisesRegex(ValueError, reason):
                            linux.manifest(root, build)

    def test_linux_published_client_cannot_omit_or_swap_its_anchor(self):
        stable, preview = test_anchor(), test_anchor()
        with (patch('sys.platform', 'linux'),
              patch.dict(os.environ, UPDATE_PUBLIC_KEY=stable, PREVIEW_UPDATE_PUBLIC_KEY=preview),
              patch('subprocess.check_output') as inspect):
            for build, key, other in [(Build('1.2.3', 'release', 'stable', 'v1.2.3'), stable, preview),
                                      (Build('1.2.3', 'preview', 'preview', 'preview-20261219.2'), preview, stable)]:
                identity = {'version': build.version, 'variant': build.variant, 'channel': build.channel,
                            'previewTag': build.preview_tag, 'capabilities': ['device-entry'] if build.preview_tag else []}
                for anchor in (None, other):
                    inspect.return_value = json.dumps(dict(identity, updateTrust=build.channel if anchor else None,
                                                           updateKeySha256=key_fingerprint(anchor) if anchor else None))
                    with self.assertRaisesRegex(ValueError, 'Expected Desktop'):
                        build.check(Path('e-desktop'))
                inspect.return_value = json.dumps(dict(identity, updateTrust=build.channel,
                                                       updateKeySha256=key_fingerprint(key)))
                build.check(Path('e-desktop'))

    def test_release_verifies_all_platforms_and_rejects_channel_mixups(self):
        for build in (Build('1.2.3', 'release', 'stable', 'v1.2.3'),
                      Build('0.5.1', 'preview', 'preview', 'preview-20261219.2')):
            with self.subTest(channel=build.channel):
                self.verify_distribution(build)

    def promote_rehearsal(self, source, build):
        sha = 'a' * 40
        repo = {'full_name': os.environ['GITHUB_REPOSITORY']}
        run = dict(id=37, run_attempt=1, run_number=5, path='.github/workflows/release-build.yml',
                   event='push', head_branch='release/1.2.3', head_sha=sha, repository=repo,
                   head_repository=repo, status='completed', conclusion='success')
        artifacts, data = [], {}
        latest = {'tag_name': 'v1.2.2'}

        def upload(name, files):
            stream = io.BytesIO()
            with ZipFile(stream, 'w') as archive:
                for path in files:
                    archive.write(path, path.name)
            number = len(artifacts) + 1
            data[number] = stream.getvalue()
            artifacts.append(dict(id=number, name=name, expired=False, workflow_run=dict(id=37, head_sha=sha),
                                  digest='sha256:' + hashlib.sha256(data[number]).hexdigest()))

        def api(path):
            if path == 'releases/latest':
                return latest
            if path.startswith('actions/runs?'):
                return {'workflow_runs': [run]}
            if path.startswith('actions/runs/37/artifacts?'):
                return {'artifacts': artifacts}
            raise AssertionError(path)

        def fetch(args, *, stdout, check):
            stdout.write(data[int(args[-1].split('/')[-2])])

        files = list(source.iterdir())
        upload('release-x86_64-pc-windows-msvc', [p for p in files if p.name.startswith('TUIONLY_') and 'windows' in p.name])
        upload('release-desktop-windows-x64', [p for p in files if p.name == 'latest.json' or
                                                ('windows' in p.name and not p.name.startswith('TUIONLY_'))])
        upload('release-desktop-linux-x64', [p for p in files if 'linux' in p.name])
        upload('release-macos-arm64', [p for p in files if 'macos' in p.name])
        sealed, promoted = source.parent / 'sealed', source.parent / 'promoted'
        candidate = Build(build.version, 'release', 'candidate', build.tag)
        with (patch.dict(os.environ, GITHUB_SHA=sha, GITHUB_RUN_ID='37', GITHUB_RUN_ATTEMPT='1',
                         MACOS_SIGNING_MODE='adhoc', STABLE_BASELINE='v1.2.2', GITHUB_REF_PROTECTED='true'),
              patch.object(publish, 'github', side_effect=api), patch.object(promotion, 'output', return_value=sha),
              patch.object(promotion, 'subprocess') as gh, redirect_stdout(io.StringIO())):
            gh.run.side_effect = fetch
            promotion.transfer('seal', sealed, candidate)
            upload('stable-receipt-1', [sealed / 'receipt.json'])
            promotion.transfer('promote', promoted, build)
            self.assertEqual({p.name: p.read_bytes() for p in promoted.iterdir()}, {p.name: p.read_bytes() for p in files})
            for obj, changes in [(run, {'conclusion': 'failure'}), (run, {'head_sha': 'b' * 40}),
                                 (run, {'head_branch': 'master'}), (run, {'run_attempt': 2}),
                                 (artifacts[0], {'expired': True}), (artifacts[0], {'id': 99}),
                                 (latest, {'tag_name': 'v1.2.1'}), (os.environ, {'UPDATE_PUBLIC_KEY': test_anchor()})]:
                with self.subTest(changes=changes), patch.dict(obj, changes), self.assertRaises(ValueError):
                    promotion.resolve(build)
            data[1] += b'changed in transit'
            with self.assertRaisesRegex(ValueError, 'artifact digest mismatch'):
                promotion.transfer('promote', source.parent / 'corrupt', build)
        return promoted

    def verify_distribution(self, build):
        key = Ed25519PrivateKey.generate()
        secret = key.private_bytes(Encoding.DER, PrivateFormat.PKCS8, NoEncryption())
        public = base64.b64encode(key.public_key().public_bytes(Encoding.DER, PublicFormat.SubjectPublicKeyInfo)).decode()
        with (tempfile.TemporaryDirectory() as temp,
              patch.dict(os.environ, GITHUB_REPOSITORY='test/repository', UPDATE_PUBLIC_KEY=public,
                         UPDATE_PRIVATE_KEY=base64.b64encode(secret).decode(), PREVIEW_UPDATE_PUBLIC_KEY=public)):
            root = Path(temp)
            stage, out = root / 'app', root / 'dist'
            (stage / 'licenses').mkdir(parents=True)
            out.mkdir()
            for name in release.FILES:
                (stage / name).write_bytes(name.encode())
            for name in ('LICENSE-MIT', 'LICENSE-APACHE', 'KaTeX-OFL.txt', 'gpu-lexer-MIT.txt',
                         'JetBrainsMono-OFL.txt', 'LobeHub-MIT.txt', 'Inter-OFL.txt'):
                (stage / 'licenses' / name).touch()
            identity = {'version': build.version, 'variant': build.variant,
                        'capabilities': ['device-entry', 'local-update'] if build.preview_tag else [],
                        'channel': build.channel, 'previewTag': build.preview_tag, 'updateTrust': build.channel,
                        'updateKeySha256': key_fingerprint(public)}
            with (patch.object(release, 'baseline', return_value=None),
                  patch.object(release, 'inputs', return_value={'client': 'one', 'server': 'two'}),
                  patch.object(release.subprocess, 'check_output', return_value=json.dumps(identity))):
                release.prepare(stage, out, build)
            stem = f'e-desktop-{build.label}-windows-x64-'
            (out / (stem + 'setup.exe')).write_bytes(b'setup')
            with ZipFile(out / (stem + 'portable.zip'), 'w') as archive:
                for file in stage.rglob('*'):
                    if file.is_file():
                        archive.write(file, file.relative_to(stage))
                archive.writestr('portable.bundle', '')
            release.validate(out, build, finalize=True)
            dmg = out / f'e-desktop-{build.label}-macos-arm64.dmg'
            dmg.write_bytes(b'disk image')
            (out / f'TUIONLY_e-tui-{build.label}-macos-arm64.tar.gz').write_bytes(b'cli')
            if build.preview_tag:
                with self.assertRaisesRegex(ValueError, 'distinct'):
                    publish.distribution('sign', out, build)
                os.environ['UPDATE_PUBLIC_KEY'] = test_anchor()
            else:
                (out / 'TUIONLY_e-tui-1.2.3-windows-x64.zip').write_bytes(b'cli')
            for name in linux.names(build).values():
                (out / name).write_bytes(name.encode())
            linux.manifest(out, build, create=True)
            if not build.preview_tag:
                out = self.promote_rehearsal(out, build)
                dmg = out / dmg.name
            with reported_size(out / linux.names(build)['cli'], 536870913):
                with self.assertRaisesRegex(ValueError, 'TUIONLY_.*536870913 bytes'):
                    publish.distribution('sign', out, build)
                self.assertFalse(list(out.glob('*.sig')))
            image = out / f'e-desktop-{build.label}-linux-x64.AppImage'
            image.write_bytes(b'swapped before signing')
            with self.assertRaisesRegex(ValueError, 'Linux metadata or digest mismatch'):
                publish.distribution('sign', out, build)
            image.write_bytes(image.name.encode())
            publish.distribution('sign', out, build)
            publish.distribution('verify', out, build)
            prefix = 'preview' if build.preview_tag else 'latest'
            if build.preview_tag:
                parts = json.loads((out / 'preview.json').read_bytes())['components']
                self.assertEqual(parts['client']['revision'], 202612190002)
            signature = out / f'{prefix}-linux-x64.json.sig'
            original = signature.read_bytes()
            signature.write_bytes((out / f'{prefix}.json.sig').read_bytes())
            with self.assertRaises(InvalidSignature):
                publish.distribution('verify', out, build)
            signature.write_bytes(original)
            dmg_bytes = dmg.read_bytes()
            dmg.write_bytes(b'other')
            with self.assertRaisesRegex(ValueError, 'macOS metadata or digest mismatch'):
                publish.distribution('verify', out, build)
            dmg.write_bytes(dmg_bytes)

            if not build.preview_tag:
                return

            # Dry-run the verified draft transaction; only the GitHub boundary is replaced.
            source, old = 'b' * 40, 'a' * 40
            calls = []
            baseline_version = build.version

            def gh(*args):
                if args[1:3] == ('release', 'download') and '--pattern' in args:
                    tag = args[3]
                    manifest = Path(args[args.index('--dir') + 1]) / 'preview.json'
                    manifest.write_text(json.dumps(dict(schemaVersion=1, target='windows-x64', channel='preview',
                                                        tag=tag, version=baseline_version)), 'utf-8')
                    signing.sign([manifest], public)
                    return
                calls.append(args)
                if args[1:3] == ('release', 'download'):
                    for artifact in out.iterdir():
                        shutil.copy(artifact, args[-1])

            with (chdir(root), patch.object(publish, 'run', side_effect=gh),
                  patch.object(publish, 'output', return_value=source),
                  patch.object(publish, 'github') as api, redirect_stdout(io.StringIO()) as log,
                  patch.dict(os.environ, GITHUB_ACTIONS='true', GITHUB_REF_PROTECTED='true',
                             GITHUB_REF=f'refs/tags/v{build.version}', GITHUB_EVENT_NAME='push',
                             GITHUB_SHA='not-the-checked-out-commit', MACOS_SIGNING_MODE='adhoc',
                             GITHUB_OUTPUT=str(root / 'outputs'))):
                newer = 'preview-20261219.3'
                responses = {'releases?per_page=100': [{'tag_name': newer, 'draft': False, 'prerelease': True}],
                             'git/matching-refs/tags/preview-': [],
                             f'git/ref/tags/{newer}': {'object': {'type': 'commit', 'sha': old}},
                             f'compare/{old}...{source}?per_page=1': {'status': 'ahead'}}
                api.side_effect = lambda path, **_: responses[path]
                with self.assertRaisesRegex(ValueError, 'rerun the entire workflow'):
                    publish.distribution('publish', out, build)
                responses[f'compare/{old}...{source}?per_page=1']['status'] = 'diverged'
                publish.distribution('publish', out, build)
                self.assertEqual(calls, [])
                self.assertFalse((out / 'SHA256SUMS').exists())

                responses['releases?per_page=100'][0]['tag_name'] = 'preview-20261219.1'
                responses['git/ref/tags/preview-20261219.1'] = responses.pop(f'git/ref/tags/{newer}')
                responses[f'compare/{old}...{source}?per_page=1']['status'] = 'ahead'
                # A job retry may have a fresh tag number but an obsolete workspace version.
                baseline_version = '0.6.0'
                publish.distribution('publish', out, build)
                self.assertIn('workspace version 0.5.1 is lower than preview-20261219.1 (0.6.0)', log.getvalue())
                with patch.dict(os.environ, GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_REF='refs/heads/master'):
                    with self.assertRaisesRegex(ValueError, 'Refusing manual Preview downgrade'):
                        publish.distribution('publish', out, build)
                self.assertEqual(calls, [])
                self.assertFalse((out / 'SHA256SUMS').exists())

                baseline_version = build.version
                self.assertFalse((root / 'outputs').exists())
                publish.distribution('publish', out, build)
                ref, create, download, edit = calls
                self.assertEqual((root / 'outputs').read_text(), f'published_tag={build.tag}\n')
                self.assertEqual(ref[:5], ('gh', 'api', 'repos/test/repository/git/refs', '--method', 'POST'))
                self.assertIn(f'ref=refs/tags/{build.tag}', ref)
                self.assertIn(f'sha={source}', ref)
                self.assertEqual(create[:4], ('gh', 'release', 'create', build.tag))
                self.assertTrue({'--verify-tag', '--draft', '--prerelease', '--latest=false'}.issubset(create))
                self.assertEqual(download[:4], ('gh', 'release', 'download', build.tag))
                self.assertEqual(edit, ('gh', 'release', 'edit', build.tag, '--draft=false', '--prerelease', '--latest=false'))
                self.assertIn(f'Source: `{source}`', Path('RELEASE_NOTES.md').read_text('utf-8'))

                # A lost response after publishing must not cause a second release on a job retry.
                (out / 'SHA256SUMS').unlink()
                (root / 'outputs').unlink()
                calls.clear()
                responses['releases?per_page=100'][0]['tag_name'] = build.tag
                responses[f'git/ref/tags/{build.tag}'] = {'object': {'type': 'commit', 'sha': source}}
                publish.distribution('publish', out, build)
                with patch.dict(os.environ, GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_REF='refs/heads/master'):
                    publish.distribution('publish', out, build)
                self.assertEqual(calls, [])
                self.assertFalse((root / 'outputs').exists())
