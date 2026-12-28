"""Generate and validate the Desktop manifests, optionally proposing them from the publisher fork."""
import argparse
import json
import subprocess
from pathlib import Path

from stable import HOME, Stable

PACKAGE = 'Gloridifice.EAgent'
SCHEMA = '1.28.0'
UPSTREAM = 'microsoft/winget-pkgs'
FORK = 'gloridifice/winget-pkgs'


def manifests(release):
    version = release.version
    url, digest = release.asset(f'e-desktop-{version}-windows-x64-setup.exe')
    files = {}

    def add(kind, suffix, fields):
        files[f'{PACKAGE}{suffix}.yaml'] = (
            f'# yaml-language-server: $schema=https://aka.ms/winget-manifest.{kind}.{SCHEMA}.schema.json\n\n'
            f'PackageIdentifier: {PACKAGE}\nPackageVersion: {version}\n{fields}'
            f'ManifestType: {kind}\nManifestVersion: {SCHEMA}\n')

    add('version', '', 'DefaultLocale: en-US\n')
    add('defaultLocale', '.locale.en-US', f'''PackageLocale: en-US
Publisher: gloridifice
PublisherUrl: https://github.com/gloridifice
PublisherSupportUrl: {HOME}/issues
PackageName: e Desktop
PackageUrl: {HOME}
License: MIT OR Apache-2.0
LicenseUrl: {HOME}#license
ShortDescription: Desktop and terminal frontend for coding agents with a shared local session service.
Moniker: e-agent
Tags:
- coding-agent
- developer-tools
- terminal
ReleaseNotesUrl: {HOME}/releases/tag/v{version}
''')
    add('installer', '.installer', f'''InstallerType: inno
Scope: user
UpgradeBehavior: install
Installers:
- Architecture: x64
  InstallerUrl: {url}
  InstallerSha256: {digest.upper()}
  ProductCode: gloridifice.e-desktop_is1
  AppsAndFeaturesEntries:
  - DisplayName: e Desktop version {version}
    Publisher: gloridifice
    ProductCode: gloridifice.e-desktop_is1
''')
    return files


def github(repo, path, **body):
    args = ['gh', 'api', f'repos/{repo}/{path}']
    if body:
        args += ['--method', 'POST', '--input', '-']
    return json.loads(subprocess.check_output(args, input=json.dumps(body).encode() if body else None))


def submit(version, folder, files):
    branch = f'e-agent-{version}'
    head = 'gloridifice:' + branch
    existing = github(UPSTREAM, f'pulls?head={head}&state=all')
    if existing:
        print(existing[0]['html_url'])
        return
    refs = github(FORK, f'git/matching-refs/heads/{branch}')
    ref = next((ref for ref in refs if ref['ref'] == 'refs/heads/' + branch), None)
    if ref:
        commit = github(FORK, 'git/commits/' + ref['object']['sha'])
        main = commit['parents'][0]['sha']
    else:
        main = github(UPSTREAM, 'git/ref/heads/master')['object']['sha']
    base = github(UPSTREAM, 'git/commits/' + main)['tree']['sha']
    changes = [dict(path=f'{folder}/{name}', mode='100644', type='blob', content=text)
               for name, text in files.items()]
    tree = github(FORK, 'git/trees', base_tree=base, tree=changes)['sha']
    if tree == base:
        print('Already present upstream')
        return
    title = f'{PACKAGE} version {version}'
    if ref:
        if commit['tree']['sha'] != tree:
            raise ValueError('Existing submission branch differs; inspect the fork before retrying')
    else:
        author = dict(name='gloridifice', email='39210593+gloridifice@users.noreply.github.com')
        commit = github(FORK, 'git/commits', message=title, author=author, parents=[main], tree=tree)
        github(FORK, 'git/refs', ref='refs/heads/' + branch, sha=commit['sha'])
    body = (f'Publish the per-user x64 Inno Setup installer for [e Desktop {version}]({HOME}/releases/tag/v{version}). '
            'Includes the terminal client and local service. PATH integration remains opt-in.\n\n'
            'Checked the installer digest against SHA256SUMS and GitHub release metadata. '
            'Passed `winget validate --manifest`. Installation via WinGet awaits hosted validation.')
    print(github(UPSTREAM, 'pulls', title=title, head=head, base='master', body=body)['html_url'])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--submit', action='store_true', help='Open a public PR from the gloridifice fork')
    parser.add_argument('--tag', help='Require this exact GitHub Latest tag')
    args = parser.parse_args()
    latest = Stable.latest()
    if args.tag and args.tag != 'v' + latest.version:
        raise SystemExit('Requested tag is not the current stable release')
    folder = f'manifests/g/Gloridifice/EAgent/{latest.version}'
    destination = Path('target/winget') / folder
    destination.mkdir(parents=True, exist_ok=True)
    files = manifests(latest)
    for name, text in files.items():
        (destination / name).write_text(text, encoding='utf-8', newline='\n')
    subprocess.run(['winget', 'validate', '--manifest', destination], check=True)
    if args.submit:
        submit(latest.version, folder, files)
