"""Assemble, sign and verify native packages before making a GitHub draft public."""
import json
import os
import re
import tempfile
from datetime import UTC, datetime
from pathlib import Path

from . import cli, linux, macos, release, signing
from .build import PREVIEW, Build, digest, output, require, run


def preview_tag():
    date = datetime.now(UTC).strftime('%Y%m%d')
    prefix = f'preview-{date}.'
    refs = output('gh', 'api', '--paginate', f'repos/{{owner}}/{{repo}}/git/matching-refs/tags/{prefix}',
                  '--jq', '.[].ref').splitlines()
    tags = [ref.removeprefix('refs/tags/') for ref in refs]
    sequence = max((int(m[2]) for tag in tags if (m := re.fullmatch(PREVIEW, tag))), default=0) + 1
    os.environ['RELEASE_TAG'] = prefix + str(sequence)
    build = Build.select('preview')
    with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as stream:
        print(f'tag={build.tag}', file=stream)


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


def write_notes(notes, build):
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
        stream.write(f'\n\nSource: `{os.environ["GITHUB_SHA"]}`\n')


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
    checksums(folder)
    notes = Path('RELEASE_NOTES.md')
    write_notes(notes, build)
    args = ['--verify-tag', '--title', build.tag]
    if build.preview_tag:
        args = ['--target', os.environ['GITHUB_SHA'], '--prerelease', '--latest=false', '--generate-notes',
                '--title', 'e Desktop Preview ' + build.tag.removeprefix('preview-')]
    run('gh', 'release', 'create', build.tag, *sorted(folder.iterdir()), '--draft', '--notes-file', notes, *args)
    with tempfile.TemporaryDirectory() as tmp:
        run('gh', 'release', 'download', build.tag, '--dir', tmp)
        require({p.name: digest(p) for p in Path(tmp).iterdir()} == {p.name: digest(p) for p in folder.iterdir()},
                'Uploaded release differs from verified artifacts; draft retained')
    run('gh', 'release', 'edit', build.tag, '--draft=false',
        *(['--prerelease', '--latest=false'] if build.preview_tag else ['--latest']))
