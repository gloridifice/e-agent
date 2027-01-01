"""Bind a Stable tag to verified packages from its successful branch rehearsal."""
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import urlencode
from zipfile import ZipFile

from . import cli, linux, macos, publish, release
from .build import Build, digest, key_fingerprint, output, publication_key, require, semver, workspace_version

WORKFLOW = '.github/workflows/release-build.yml'


def packages(build):
    return {
        'release-x86_64-pc-windows-msvc': {cli.archive_name(build, release.TARGET)},
        'release-desktop-windows-x64': {'latest.json', *release.names(build.label).values()},
        'release-desktop-linux-x64': {'latest-linux-x64.json', *linux.names(build).values()},
        'release-macos-arm64': {p.name for p in macos.packages(Path(), build)},
    }


def rehearsal(repository, version, sha):
    branch = f'release/{version}'
    query = urlencode(dict(branch=branch, head_sha=sha, event='push', per_page=100))
    runs = publish.github(f'actions/runs?{query}')['workflow_runs']
    matching = [r for r in runs if r['path'] == WORKFLOW and r['event'] == 'push'
                and r['head_branch'] == branch and r['head_sha'] == sha
                and r['repository']['full_name'] == repository
                and r['head_repository']['full_name'] == repository]
    require(matching, f'No {branch} rehearsal for {sha}')
    run = max(matching, key=lambda r: r['run_number'])
    require(run['status'] == 'completed' and run['conclusion'] == 'success',
            f"Rehearsal {run['id']} did not succeed; do not tag this commit")
    return run['id'], run['run_attempt']


def inventory(run_id, sha, names):
    items = publish.github(f'actions/runs/{run_id}/artifacts?per_page=100')['artifacts']
    result = {}
    for item in items:
        name = item['name']
        if name not in names:
            continue
        source = item['workflow_run']
        require(name not in result and source['id'] == run_id and source['head_sha'] == sha
                and not item['expired'] and re.fullmatch('sha256:[0-9a-f]{64}', item['digest'] or ''),
                f'Invalid or expired artifact: {name}')
        result[name] = {'id': item['id'], 'digest': item['digest']}
    require(result.keys() == names, f'Missing rehearsal artifacts: {sorted(names - result.keys())}')
    return result


def download(artifact, folder, names):
    endpoint = f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/artifacts/{artifact['id']}/zip"
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / 'artifact.zip'
        with path.open('wb') as stream:
            subprocess.run(['gh', 'api', endpoint], stdout=stream, check=True)
        require('sha256:' + digest(path) == artifact['digest'], 'GitHub artifact digest mismatch')
        with ZipFile(path) as archive:
            require(sorted(archive.namelist()) == sorted(names), 'Unexpected artifact contents')
            for name in names:
                with archive.open(name) as source, (folder / name).open('xb') as target:
                    shutil.copyfileobj(source, target)


def resolve(build, *, seal=False):
    repository = os.environ['GITHUB_REPOSITORY']
    sha = output('git', 'rev-parse', 'HEAD')
    require(sha == os.getenv('GITHUB_SHA', sha), 'Checkout is not the triggering commit')
    if seal:
        run, attempt = int(os.environ['GITHUB_RUN_ID']), int(os.environ['GITHUB_RUN_ATTEMPT'])
    else:
        run, attempt = rehearsal(repository, build.version, sha)
    baseline = publish.github('releases/latest')['tag_name']
    require(baseline.startswith('v') and semver(baseline[1:]) < semver(build.version), 'Expected a newer Stable version')
    if seal:
        require(os.environ['STABLE_BASELINE'] == baseline, 'Stable baseline changed during rehearsal')
    mode = os.environ['MACOS_SIGNING_MODE']
    require(mode in ('adhoc', 'developer-id'), 'Invalid macOS signing mode')
    receipt = f'stable-receipt-{attempt}'
    names = set(packages(build))
    artifacts = inventory(run, sha, names if seal else names | {receipt})
    record = dict(repository=repository, sha=sha, tag=build.tag, run=run, attempt=attempt,
                  baseline=baseline, macos=mode, updateKey=key_fingerprint(publication_key('stable')),
                  artifacts={name: artifacts[name] for name in names})
    if not seal:
        with tempfile.TemporaryDirectory() as tmp:
            download(artifacts[receipt], Path(tmp), {'receipt.json'})
            saved = json.loads((Path(tmp) / 'receipt.json').read_bytes())
            require(saved == record, 'Rehearsal inputs or artifacts changed; rehearse again')
    print(f'{build.tag} at {sha}: rehearsal {run}, attempt {attempt}, baseline {baseline}')
    return record


def transfer(phase, folder, build):
    seal = phase == 'seal'
    require((seal and build.mode == 'candidate') or
            (phase == 'promote' and build.mode == 'stable' and os.getenv('GITHUB_REF_PROTECTED') == 'true'),
            'Expected a candidate push for sealing or a protected Stable tag for promotion')
    record = resolve(build, seal=seal)
    folder.mkdir(parents=True, exist_ok=True)
    require(not any(folder.iterdir()), 'Expected empty artifact directory')
    for name, files in packages(build).items():
        download(record['artifacts'][name], folder, files)
    require((folder / cli.archive_name(build, release.TARGET)).stat().st_size, 'Empty Windows CLI package')
    release.validate(folder, build)
    linux.manifest(folder, build)
    for path in macos.packages(folder, build):
        require(path.stat().st_size, 'Empty macOS package')
        if not seal and record['macos'] == 'developer-id':
            path.unlink()  # Only the protected Developer ID workflow can supply these files.
    if seal:
        (folder / 'receipt.json').write_text(json.dumps(record, sort_keys=True), encoding='utf-8')


def preflight():
    require(not output('git', 'status', '--porcelain', '--untracked-files=no'), 'Commit changes before preflight')
    os.environ['GITHUB_REPOSITORY'] = output('gh', 'repo', 'view', '--json', 'nameWithOwner', '--jq', '.nameWithOwner')
    variables = {v['name']: v['value'] for v in json.loads(output('gh', 'variable', 'list', '--json', 'name,value'))}
    os.environ['UPDATE_PUBLIC_KEY'] = variables['UPDATE_PUBLIC_KEY']
    os.environ['MACOS_SIGNING_MODE'] = variables.get('MACOS_SIGNING_MODE') or (
        'developer-id' if variables.get('MACOS_RELEASE_ENABLED') == 'true' else 'adhoc')
    version = workspace_version()
    resolve(Build(version, 'release', 'stable', 'v' + version))
