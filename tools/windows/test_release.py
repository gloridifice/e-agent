import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import release


class ReleaseContract(unittest.TestCase):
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
                self.assertEqual(args, [stage / 'e-desktop.exe', '--build-info'])
                return args[0].read_text('utf-8')

            with (patch.object(release, 'baseline', side_effect=baseline),
                  patch.object(release, 'inputs', return_value={'client': 'unchanged', 'server': 'new'}),
                  patch.object(release.subprocess, 'check_output', side_effect=inspect),
                  patch.dict(os.environ, RELEASE_TAG='v' + tag, GITHUB_REPOSITORY='test/repository')):
                for version, variant, capabilities in [(prior, 'preview', ['device-entry']),
                                                       (prior, 'release', ['device-entry']),
                                                       (tag, 'release', [])]:
                    with self.subTest(version=version, variant=variant, capabilities=capabilities):
                        reused = json.dumps(dict(version=version, variant=variant, capabilities=capabilities))
                        with self.assertRaisesRegex(ValueError, f'Expected Desktop release {prior}'):
                            release.prepare(stage, out, tag, 'stable')
                        self.assertEqual(list(out.iterdir()), [])
                reused = json.dumps(dict(version=prior, variant='release', capabilities=[]))
                release.prepare(stage, out, tag, 'stable')
                manifest = json.loads((out / 'latest.json').read_text('utf-8'))
                self.assertEqual(manifest['version'], tag)
                self.assertEqual(manifest['components']['client']['builtVersion'], prior)
                with ZipFile(out / release.names(tag)['update']) as archive:
                    self.assertEqual(archive.read('e-desktop.exe'), reused.encode())

    def test_detached_signature_authenticates_exact_bytes(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            manifest = root / 'latest.json'
            manifest.write_bytes(json.dumps({'version': '2.3.0'}).encode())
            subprocess.run(['node', release.SIGN, 'test-sign', root], check=True)
            env = dict(os.environ, UPDATE_PUBLIC_KEY=(root / 'test-public-key.txt').read_text())
            verify = ['node', release.SIGN, 'verify', root]
            subprocess.run(verify, env=env, check=True)
            manifest.write_bytes(manifest.read_bytes() + b'\n')
            self.assertNotEqual(subprocess.run(verify, env=env, capture_output=True).returncode, 0)
