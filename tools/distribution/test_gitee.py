import hashlib
import io
import json
import os
import unittest
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError

from . import gitee


class Mirror(unittest.TestCase):
    def test_repair_verifies_existing_and_new_assets_before_readiness(self):
        tag = 'preview-20261219.2'
        files = {'SHA256SUMS': b'checksums', 'client.zip': b'package', 'preview.json': b'manifest'}
        release = dict(tagName=tag, isDraft=False, isPrerelease=True, assets=[
            dict(name=name, size=len(data), digest='sha256:' + hashlib.sha256(data).hexdigest())
            for name, data in files.items()])
        existing = dict(id=15, tag_name=tag, prerelease=True, assets=[{'name': 'client.zip'}])
        uploads = []
        verified = []
        delayed = True

        def get(url, timeout):
            nonlocal delayed
            if '/api/' in url:
                return io.BytesIO(json.dumps(existing).encode())
            name = url.rsplit('/', 1)[1]
            if name == 'preview.json' and delayed:
                delayed = False
                raise HTTPError(url, 404, 'not yet visible', {}, None)
            verified.append(name)
            return io.BytesIO(files[name])

        def command(args, check, **kwargs):
            if args[:3] == ['gh', 'release', 'download']:
                name = args[args.index('--pattern') + 1]
                (Path(args[args.index('--dir') + 1]) / name).write_bytes(files[name])
            else:
                self.assertEqual(args[-1], 'https://gitee.com/api/v5/repos/gloridifice/e-agent/releases/15/attach_files')
                self.assertNotIn('fixture-token', ' '.join(args))
                self.assertEqual(kwargs['input'], b'Authorization: token fixture-token\n')
                path = kwargs['cwd'] / args[args.index('--form') + 1].removeprefix('file=@')
                self.assertEqual(path.read_bytes(), files[path.name])
                if path.name == 'SHA256SUMS':
                    self.assertCountEqual(verified, ['client.zip', 'preview.json'])
                uploads.append(path.name)
                return gitee.subprocess.CompletedProcess(args, 0, stdout=b'201')

        with (patch.dict(os.environ, GITEE_TOKEN='fixture-token'),
              patch.object(gitee, 'output', return_value=json.dumps(release)),
              patch.object(gitee, 'push', return_value='a' * 40) as push,
              patch.object(gitee.subprocess, 'run', side_effect=command),
              patch.object(gitee.urllib.request, 'urlopen', side_effect=get),
              patch('time.sleep')):
            gitee.sync(tag)
        push.assert_called_once_with('refs/tags/' + tag)
        self.assertEqual(uploads, ['preview.json', 'SHA256SUMS'])
        self.assertCountEqual(verified, files)

    def test_existing_tag_without_a_release_returns_json_null(self):
        release = dict(name='v0.5.4', body='Notes', isPrerelease=False)
        created = dict(id=25, tag_name='v0.5.4', prerelease=False, assets=None)
        with (patch.object(gitee.urllib.request, 'urlopen', return_value=io.BytesIO(b'null')),
              patch.object(gitee, 'output', return_value=json.dumps(created)) as command):
            self.assertEqual(gitee.mirror_assets('v0.5.4', 'a' * 40, release), (25, set()))
        args = command.call_args.args
        self.assertEqual(args[:3], ('gitee', 'release', 'create'))
        self.assertEqual(args[args.index('--tag') + 1], 'v0.5.4')
        self.assertNotIn('--prerelease', args)

    def test_wrong_bytes_never_qualify_as_a_mirror(self):
        asset = dict(name='pkg', size=3, digest='sha256:' + hashlib.sha256(b'abc').hexdigest())
        for bad in (b'ab', b'abcd', b'abx'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                gitee.verify(io.BytesIO(bad), asset)
