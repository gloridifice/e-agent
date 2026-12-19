"""Preserve the standalone stable CLI archives for Windows and Linux."""
import tarfile
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

from .build import require, run


def package(build, target):
    require(build.mode == 'stable' and target in ('x86_64-pc-windows-msvc', 'x86_64-unknown-linux-gnu'),
            'Expected a stable CLI target')
    windows = 'windows' in target
    run('cargo', 'build', '--release', '--locked', '--target', target, '-p', 'e-agent', '--bins')
    profile = Path('target') / target / 'release'
    files = [profile / (name + ('.exe' if windows else '')) for name in ('e', 'e-server')]
    files.extend(map(Path, ['crates/e-agent/README.md', 'LICENSE-MIT', 'LICENSE-APACHE',
                            'crates/e-tui/assets/licenses/KaTeX-OFL.txt', 'crates/e-tui/assets/licenses/gpu-lexer-MIT.txt']))
    Path('dist').mkdir(exist_ok=True)
    stem = f'dist/e-{build.tag}-{target}'
    if windows:
        with ZipFile(stem + '.zip', 'w', compression=ZIP_DEFLATED) as archive:
            for path in files:
                archive.write(path, path.name)
    else:
        with tarfile.open(stem + '.tar.gz', 'w:gz') as archive:
            for path in files:
                archive.add(path, path.name)
