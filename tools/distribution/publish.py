"""Assemble, sign and verify native packages before making a GitHub draft public."""
import json
import os
import re
import subprocess
import tempfile
from datetime import UTC, datetime
from pathlib import Path

from . import cli, linux, macos, release, signing
from .build import (
    digest, output, preview_linked, preview_number, publication_key, require, run, semver, workspace_version,
)


def github(path, *, paged=False):
    endpoint = f'repos/{os.environ["GITHUB_REPOSITORY"]}/{path}'
    data = json.loads(output('gh', 'api', endpoint, *(['--paginate', '--slurp'] if paged else [])))
    if paged:
        require(isinstance(data, list) and data and all(isinstance(page, list) for page in data),
                f'Invalid paginated GitHub response for {path}')
        return [item for page in data for item in page]
    return data


def newest_preview(tags):
    newest = (0, '')
    for tag in tags:
        try:
            newest = max(newest, (preview_number(tag), tag))
        except ValueError:
            continue  # Ignore names the Preview client cannot discover.
    return newest[1]


def preview_state():
    releases = github('releases?per_page=100', paged=True)
    require(all(isinstance(r['prerelease'], bool) and isinstance(r['draft'], bool) for r in releases),
            'Invalid GitHub release state')
    current = newest_preview(r['tag_name'] for r in releases if r['prerelease'] and not r['draft'])
    refs = github('git/matching-refs/tags/preview-', paged=True)
    allocated = newest_preview([r['tag_name'] for r in releases] +
                               [r['ref'].removeprefix('refs/tags/') for r in refs])
    return current, allocated


def tag_commit(tag):
    obj = github(f'git/ref/tags/{tag}')['object']
    seen = set()
    while True:
        sha = obj['sha']
        require(re.fullmatch(r'[0-9a-f]{40}', sha) and sha not in seen, 'Invalid Preview tag target')
        if obj['type'] == 'commit':
            return sha
        require(obj['type'] == 'tag', 'Preview tag does not point to a commit')
        seen.add(sha)
        obj = github(f'git/tags/{sha}')['object']


def preview_version_allows(current, version, linked):
    from cryptography.exceptions import InvalidSignature

    try:
        key = publication_key('preview')
        with tempfile.TemporaryDirectory() as tmp:
            manifest = Path(tmp) / 'preview.json'
            run('gh', 'release', 'download', current, '--repo', os.environ['GITHUB_REPOSITORY'], '--dir', tmp,
                '--pattern', manifest.name, '--pattern', manifest.name + '.sig')
            signing.verify(manifest, key)
            data = json.loads(manifest.read_bytes())
        identity = {'schemaVersion': 1, 'target': release.TARGET, 'channel': 'preview', 'tag': current}
        require(isinstance(data, dict) and identity.items() <= data.items(),
                'Unexpected Windows Preview manifest identity')
        previous = data.get('version')
        require(isinstance(previous, str), 'Missing or invalid version in Windows Preview manifest')
        baseline = semver(previous)
        require(max(baseline) < 2**64, 'Baseline version exceeds the supported SemVer range')
    except (InvalidSignature, OSError, ValueError, subprocess.CalledProcessError) as error:
        detail = 'invalid manifest signature' if isinstance(error, InvalidSignature) else str(error)
        raise ValueError(f'Cannot determine published Preview version for {current}: {detail}') from error
    if semver(version) >= baseline:
        return True
    reason = f'workspace version {version} is lower than {current} ({previous})'
    if not linked:
        raise ValueError(f'Refusing manual Preview downgrade: {reason}')
    print(f'::notice::Skip automatic Preview: {reason}.')
    return False


def preview_advances(current, source):
    previous = tag_commit(current)
    status = 'identical' if previous == source else github(f'compare/{previous}...{source}?per_page=1')['status']
    require(status in ('identical', 'ahead', 'behind', 'diverged'), 'Unknown GitHub commit comparison status')
    if status == 'ahead':
        return True
    print(f'::notice::Skip automatic Preview: source is {status} relative to {current} ({previous}).')
    return False


def preview_tag():
    version = workspace_version()
    linked = preview_linked(version)
    current, allocated = preview_state()
    if current and (not preview_version_allows(current, version, linked) or
                    (linked and not preview_advances(current, output('git', 'rev-parse', 'HEAD')))):
        return
    date = datetime.now(UTC).strftime('%Y%m%d')
    last = preview_number(allocated) if allocated else 0
    require(last // 10000 <= int(date), f'Preview tag {allocated} is later than today in UTC')
    sequence = last % 10000 + 1 if last // 10000 == int(date) else 1
    tag = f'preview-{date}.{sequence}'
    preview_number(tag)
    with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as stream:
        print(f'tag={tag}', file=stream)


def checksums(folder):
    rows = [f'{digest(file)}  {file.name}\n' for file in sorted(folder.iterdir()) if file.name != 'SHA256SUMS']
    (folder / 'SHA256SUMS').write_bytes(''.join(rows).encode('ascii'))


def manifest_paths(folder, build, prepare):
    windows = release.validate(folder, build)
    mac = folder / (windows.stem + '-macos-arm64.json')
    artifacts = macos.packages(folder, build)
    assets = {p.name: {'sha256': digest(p), 'size': p.stat().st_size} for p in artifacts}
    require(all(a['size'] for a in assets.values()), 'Empty macOS package')
    manifest = dict(build.manifest('macos-arm64'), assets=assets)
    if prepare:
        mac.write_bytes((json.dumps(manifest, indent=2, sort_keys=True) + '\n').encode())
    else:
        require(json.loads(mac.read_bytes()) == manifest, 'macOS metadata or digest mismatch')
    return [windows, mac, linux.manifest(folder, build)]


def write_notes(notes, build, source):
    changelog = '' if build.preview_tag else notes.read_text('utf-8')
    base = f'https://github.com/{os.environ["GITHUB_REPOSITORY"]}/releases/download/{build.tag}'
    windows = release.names(build.label)
    packages = linux.names(build)
    warning = 'Windows binaries are unsigned. Windows SmartScreen may warn or block installation.'
    if os.environ['MACOS_SIGNING_MODE'] == 'adhoc':
        warning += ' macOS builds are ad hoc signed, not notarized. Gatekeeper may block first launch.'
    with notes.open('w', encoding='utf-8') as stream:
        stream.write('## Download e Desktop\n\n'
                     f'- **Windows x64:** [Installer (recommended)]({base}/{windows["setup"]}) · '
                     f'[Portable ZIP]({base}/{windows["portable"]})\n'
                     f'- **macOS (Apple Silicon):** [Download DMG]({base}/{macos.dmg_name(build)})\n'
                     f'- **Linux x64:** [AppImage (recommended)]({base}/{packages["appimage"]}) · '
                     f'[DEB]({base}/{packages["deb"]}) · [RPM]({base}/{packages["rpm"]})\n\n'
                     'Linux: make the AppImage executable (`chmod +x`) or install one native package. '
                     'Use `--cli` to open the terminal client from the AppImage.\n\n'
                     'In Assets, `TUIONLY_` packages are for the terminal only. '
                     'Do not install `UPDATER_` packages manually.\n\n'
                     f'**Installation:** {warning} Verify downloads against `SHA256SUMS`.\n')
        if not build.preview_tag:
            stream.write('\n**Upgrading:** Close e Desktop, e and e-server before replacing them together. '
                         'Back up your e state directory first; older versions may not read migrated history. '
                         'LAN workspaces are available in Preview only.\n\n')
            heading, _, changes = changelog.strip('\n').partition('\n')
            stream.write(heading)
            if changes := changes.strip('\n'):
                stream.write('\n\n<details>\n<summary>View full changelog</summary>\n\n'
                             f'{changes}\n\n</details>')
        stream.write(f'\n\nSource: `{source}`\n')


def distribution(phase, folder, build):
    key = os.environ['UPDATE_PUBLIC_KEY']
    require(key, 'Missing stable UPDATE_PUBLIC_KEY')
    if build.preview_tag:
        preview = os.environ.get('PREVIEW_UPDATE_PUBLIC_KEY')
        require(preview and preview != key, 'Preview requires a distinct PREVIEW_UPDATE_PUBLIC_KEY')
        key = preview
    paths = manifest_paths(folder, build, phase == 'sign')
    if phase == 'sign':
        signing.sign(paths, key)
        return
    expected = set()
    for path in paths:
        signing.verify(path, key)
        expected.update(json.loads(path.read_bytes())['assets'])
        expected.update((path.name, path.name + '.sig'))
    if not build.preview_tag:
        expected.add(cli.archive_name(build, 'windows-x64'))
    actual = {file.name for file in folder.iterdir()}
    require(actual == expected and all(p.is_file() and p.stat().st_size for p in folder.iterdir()),
            f'Unexpected release files: {actual ^ expected}')
    if phase == 'verify':
        return
    args = ['--verify-tag', '--title', build.tag]
    if build.preview_tag:
        source = output('git', 'rev-parse', 'HEAD')
        linked = preview_linked(build.version)
        current, allocated = preview_state()
        if current and (not preview_version_allows(current, build.version, linked) or
                        (linked and not preview_advances(current, source))):
            return
        if not linked and current == build.tag and tag_commit(current) == source:
            print(f'::notice::Preview {current} is already published for {source}.')
            return
        require(not allocated or preview_number(build.tag) > preview_number(allocated),
                f'Preview tag {build.tag} is no longer available after {allocated}; inspect drafts and rerun the entire workflow')
        args = ['--verify-tag', '--prerelease', '--latest=false', '--generate-notes',
                '--title', 'e Desktop Preview ' + build.tag.removeprefix('preview-')]
    else:
        source = os.environ['GITHUB_SHA']
    checksums(folder)
    notes = Path('RELEASE_NOTES.md')
    write_notes(notes, build, source)
    if build.preview_tag:
        # Claim the number atomically and bind it to the built SHA before drafting the release.
        run('gh', 'api', f'repos/{os.environ["GITHUB_REPOSITORY"]}/git/refs', '--method', 'POST',
            '-f', f'ref=refs/tags/{build.tag}', '-f', f'sha={source}', '--silent')
    run('gh', 'release', 'create', build.tag, *sorted(folder.iterdir()), '--draft', '--notes-file', notes, *args)
    with tempfile.TemporaryDirectory() as tmp:
        run('gh', 'release', 'download', build.tag, '--dir', tmp)
        require({p.name: digest(p) for p in Path(tmp).iterdir()} == {p.name: digest(p) for p in folder.iterdir()},
                'Uploaded release differs from verified artifacts; draft retained')
    run('gh', 'release', 'edit', build.tag, '--draft=false',
        *(['--prerelease', '--latest=false'] if build.preview_tag else ['--latest']))
    if 'GITHUB_OUTPUT' in os.environ:
        with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as stream:
            print(f'published_tag={build.tag}', file=stream)
