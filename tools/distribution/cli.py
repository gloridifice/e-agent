"""Standalone Windows and Linux CLI archives."""
import tarfile
import tempfile
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

from .build import digest, require, run

TARGETS = {'x86_64-pc-windows-msvc': 'windows-x64', 'x86_64-unknown-linux-gnu': 'linux-x64'}


def archive_name(build, platform):
    extension = 'zip' if platform == 'windows-x64' else 'tar.gz'
    return f'TUIONLY_e-tui-{build.label}-{platform}.{extension}'


def package(build, target):
    require(build.mode in ('candidate', 'stable', 'manual') and target in TARGETS,
            'Expected a release CLI target')
    windows = 'windows' in target
    run('cargo', 'build', '--release', '--locked', '--target', target, '-p', 'e-agent', '--bins')
    profile = Path('target') / target / 'release'
    archive_pair(profile, Path('dist') / archive_name(build, TARGETS[target]), windows=windows)


def archive_pair(profile, package_path, *, windows=False):
    files = [profile / (name + ('.exe' if windows else '')) for name in ('e', 'e-server')]
    files.extend(map(Path, ['crates/e-agent/README.md', 'LICENSE-MIT', 'LICENSE-APACHE',
                            'crates/e-tui/assets/licenses/KaTeX-OFL.txt', 'crates/e-tui/assets/licenses/gpu-lexer-MIT.txt']))
    package_path.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        if windows:
            with ZipFile(package_path, 'w', compression=ZIP_DEFLATED) as archive:
                for path in files:
                    archive.write(path, path.name)
            with ZipFile(package_path) as archive:
                archive.extractall(temp)
        else:
            with tarfile.open(package_path, 'w:gz') as archive:
                for path in files:
                    archive.add(path, path.name)
            with tarfile.open(package_path, 'r:gz') as archive:
                archive.extractall(temp, filter='data')
        for path in files:
            require(digest(path) == digest(Path(temp) / path.name), f'CLI archive mismatch: {path.name}')
        for path in files[:2]:
            run(Path(temp) / path.name, '--help', timeout=15)
