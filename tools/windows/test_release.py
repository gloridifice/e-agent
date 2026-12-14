import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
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
