import io
import json
import os
import subprocess
import tempfile
import unittest
from contextlib import redirect_stdout
from datetime import UTC, datetime
from pathlib import Path
from unittest.mock import patch

from . import publish
from .build import workspace_version


class PreviewPlan(unittest.TestCase):
    def test_plan_uses_published_tag_commit_and_reserves_fresh_number(self):
        latest, tag_object = 'preview-20261219.10', 'a' * 40
        previous, candidate = 'b' * 40, 'c' * 40

        def release(tag, *, draft=False, prerelease=True):
            # The release target hint is deliberately not the Git tag's commit.
            return {'tag_name': tag, 'draft': draft, 'prerelease': prerelease, 'target_commitish': 'dev/main'}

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
            objects = {} if case in catalogs or case == 'manual' else {
                ref: {'object': {'type': 'tag', 'sha': tag_object}},
                f'git/tags/{tag_object}': {'object': {'type': 'commit', 'sha': previous}},
            }
            if objects and case != 'identical':
                objects[compare] = {'status': case}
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
                  redirect_stdout(io.StringIO()) as log):
                result = Path(temp) / 'output'
                clock.now.return_value = datetime(2026, 12, 19, tzinfo=UTC)
                manual = case == 'manual'
                with patch.dict(os.environ, GITHUB_ACTIONS='true', GITHUB_REF_PROTECTED='true',
                                GITHUB_REPOSITORY='test/repository', GITHUB_OUTPUT=str(result),
                                GITHUB_EVENT_NAME='workflow_dispatch' if manual else 'push',
                                GITHUB_REF='refs/heads/dev/main' if manual else f'refs/tags/v{workspace_version()}'):
                    if isinstance(expected, type):
                        with self.assertRaises(expected):
                            publish.preview_tag()
                        self.assertFalse(result.exists())
                    else:
                        publish.preview_tag()
                        if expected is None:
                            self.assertFalse(result.exists())
                            self.assertIn(f'{case} relative to {latest}', log.getvalue())
                        else:
                            self.assertEqual(result.read_text('utf-8'), f'tag={expected}\n')
