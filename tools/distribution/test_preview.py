import io
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from contextlib import redirect_stdout
from datetime import UTC, datetime
from pathlib import Path
from unittest.mock import patch

from . import publish, signing


class PreviewPlan(unittest.TestCase):
    def test_plan_uses_published_tag_commit_and_reserves_fresh_number(self):
        latest, tag_object = 'preview-20261219.10', 'a' * 40
        version = '0.10.0'
        previous, candidate = 'b' * 40, 'c' * 40

        def release(tag, *, draft=False, prerelease=True):
            # The release target hint is deliberately not the Git tag's commit.
            return {'tag_name': tag, 'draft': draft, 'prerelease': prerelease, 'target_commitish': 'master'}

        catalog = [[release('preview-20261219.9'), release('preview-20261219.11', draft=True)],
                   [release(latest), release('preview-20261219.8', prerelease=False),
                    release('preview-20261232.1'), release('v9.0.0', prerelease=False)]]
        for case, expected in (
            ('first', 'preview-20261219.1'),
            ('draft only', 'preview-20261219.12'),
            ('ahead', 'preview-20261219.13'),
            ('identical', None),
            ('behind', None),
            ('diverged', None),
            ('manual', 'preview-20261219.13'),
            ('numeric advance', 'preview-20261219.13'),
            ('linked downgrade', None),
            ('manual downgrade', ValueError),
            ('missing baseline asset', ValueError),
            ('missing baseline version', ValueError),
            ('invalid baseline version', ValueError),
            ('wrong baseline tag', ValueError),
            ('tampered baseline', ValueError),
            ('missing tag', subprocess.CalledProcessError),
            ('failed compare', subprocess.CalledProcessError),
            ('unknown status', ValueError),
            ('failed catalog', subprocess.CalledProcessError),
            ('malformed catalog', ValueError),
            ('failed refs', subprocess.CalledProcessError),
        ):
            catalogs = {
                'first': [[]],
                'draft only': [[release('preview-20261219.11', draft=True)]],
                'malformed catalog': [[release(latest, draft='false')]],
            }
            refs = [[]] if case in catalogs else [[{'ref': 'refs/tags/preview-20261219.12'}]]
            pages = {'releases?per_page=100': catalogs.get(case, catalog), 'git/matching-refs/tags/preview-': refs}
            ref, compare = f'git/ref/tags/{latest}', f'compare/{previous}...{candidate}?per_page=1'
            manual = case.startswith('manual')
            objects = {} if case in catalogs or manual else {
                ref: {'object': {'type': 'tag', 'sha': tag_object}},
                f'git/tags/{tag_object}': {'object': {'type': 'commit', 'sha': previous}},
            }
            if objects and case != 'identical':
                status = case if case in ('behind', 'diverged', 'unknown status') else 'ahead'
                objects[compare] = {'status': status}
            failed = {'failed catalog': 'releases?per_page=100', 'failed refs': 'git/matching-refs/tags/preview-',
                      'missing tag': ref, 'failed compare': compare}.get(case)

            def read(*args):
                if args == ('git', 'rev-parse', 'HEAD'):
                    return previous if case == 'identical' else candidate
                self.assertEqual(args[:2], ('gh', 'api'))
                path = args[2].removeprefix('repos/test/repository/')
                if path == failed:
                    raise subprocess.CalledProcessError(1, args)
                if args[3:] == ('--paginate', '--slurp'):
                    return json.dumps(pages[path])
                return json.dumps(objects[path])

            with (self.subTest(case=case), tempfile.TemporaryDirectory() as temp,
                  patch.object(publish, 'output', side_effect=read), patch.object(publish, 'datetime') as clock,
                  patch.object(publish, 'workspace_version', return_value=version), redirect_stdout(io.StringIO()) as log):
                root = Path(temp)
                result, manifest = root / 'output', root / 'preview.json'
                older = {'numeric advance': '0.9.0', 'invalid baseline version': '0.10.0-rc.1',
                         'linked downgrade': '0.11.0', 'manual downgrade': '0.11.0'}.get(case, version)
                baseline = dict(schemaVersion=1, target='windows-x64', channel='preview', tag=latest, version=older)
                if case == 'missing baseline version':
                    del baseline['version']
                if case == 'wrong baseline tag':
                    baseline['tag'] = 'preview-20261219.9'
                manifest.write_text(json.dumps(baseline), 'utf-8')
                signing.sign([manifest], test=True)
                if case == 'tampered baseline':
                    manifest.write_text('{}', 'utf-8')

                def download(*args):
                    self.assertEqual(args[:4], ('gh', 'release', 'download', latest))
                    if case == 'missing baseline asset':
                        raise subprocess.CalledProcessError(1, args)
                    for name in ('preview.json', 'preview.json.sig'):
                        shutil.copy(root / name, args[args.index('--dir') + 1])

                clock.now.return_value = datetime(2026, 12, 19, tzinfo=UTC)
                with (patch.object(publish, 'run', side_effect=download),
                      patch.dict(os.environ, GITHUB_ACTIONS='true', GITHUB_REF_PROTECTED='false' if manual else 'true',
                                 GITHUB_REPOSITORY='test/repository', GITHUB_OUTPUT=str(result),
                                 PREVIEW_UPDATE_PUBLIC_KEY=(root / 'test-public-key.txt').read_text(),
                                 GITHUB_EVENT_NAME='workflow_dispatch' if manual else 'push',
                                 GITHUB_REF='refs/heads/master' if manual else f'refs/tags/v{version}')):
                    if isinstance(expected, type):
                        with self.assertRaises(expected) as failure:
                            publish.preview_tag()
                        if 'baseline' in case:
                            self.assertIn(f'Cannot determine published Preview version for {latest}', str(failure.exception))
                        if case == 'manual downgrade':
                            self.assertIn('workspace version 0.10.0 is lower than', str(failure.exception))
                        self.assertFalse(result.exists())
                    else:
                        publish.preview_tag()
                        if expected is None:
                            self.assertFalse(result.exists())
                            reason = 'workspace version 0.10.0 is lower than' if case == 'linked downgrade' else f'{case} relative to'
                            self.assertIn(reason, log.getvalue())
                            self.assertIn(latest, log.getvalue())
                        else:
                            self.assertEqual(result.read_text('utf-8'), f'tag={expected}\n')
