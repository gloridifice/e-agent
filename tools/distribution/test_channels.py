import hashlib
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from .channels import stable


class StableChannels(unittest.TestCase):
    def setUp(self):
        self.name = 'TUIONLY_e-tui-1.9.0-windows-x64.zip'
        self.url = f'{stable.HOME}/releases/download/v1.9.0/{self.name}'
        self.digest = hashlib.sha256(b'archive').hexdigest()
        self.sums = f'{self.digest}  {self.name}\n'.encode()
        self.asset = dict(name=self.name, digest='sha256:' + self.digest, state='uploaded',
                          size=7, browser_download_url=self.url)
        receipt = dict(name='SHA256SUMS', id=1, digest='sha256:' + hashlib.sha256(self.sums).hexdigest())
        self.release = dict(tag_name='v1.9.0', draft=False, prerelease=False, assets=[receipt, self.asset])

    def test_checksum_and_release_asset_must_agree(self):
        with patch.object(stable, 'api', return_value=self.sums):
            self.assertEqual(stable.Stable(self.release).asset(self.name), (self.url, self.digest))
            for change in ({'digest': 'sha256:' + '0' * 64}, {'browser_download_url': self.url.replace('v1.', 'v2.')}):
                with self.subTest(change=change), patch.dict(self.asset, change), self.assertRaises(ValueError):
                    stable.Stable(self.release).asset(self.name)
            with self.assertRaises(ValueError):
                stable.Stable(dict(self.release, prerelease=True))
        with patch.object(stable, 'api', return_value=b'corrupt'), self.assertRaises(ValueError):
            stable.Stable(self.release)

    def test_refresh_preserves_newer_or_conflicting_packages(self):
        with patch.object(stable, 'api', return_value=self.sums):
            update = stable.Stable(self.release)
        with tempfile.TemporaryDirectory() as tmp:
            for filename, template in [('tool.rb', '  version "VERSION"\n  sha256 "HASH"\n'),
                                       ('tool.json', '{"version": "VERSION", "hash": "HASH"}\n')]:
                path = Path(tmp) / filename
                change = template.replace('VERSION', '1.9.0').replace('HASH', self.digest)
                path.write_text(change.replace('1.9.0', '1.8.0'))
                update.write(path, change)
                self.assertEqual(path.read_text(), change)
                for version in ('1.10.0', '1.9.0'):
                    original = template.replace('VERSION', version).replace('HASH', 'b' * 64)
                    path.write_text(original)
                    with self.subTest(package=filename, version=version), self.assertRaises(ValueError):
                        update.write(path, change)
                    self.assertEqual(path.read_text(), original)
