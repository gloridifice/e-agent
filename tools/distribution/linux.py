"""One GNU/Linux x86_64 build, four verified downloads."""
import json
import mmap
import os
import shutil
import stat
import subprocess
import tempfile
from pathlib import Path

from . import cli, release, voice
from .build import (CLIENTS, ENGINES, ROOT, build_clients, copy_native_licenses, digest,
                    exclusive, helper_pins, output, require, run, target_directory)

TARGET = 'linux-x64'
ASSET_LIMIT = 512 * 1024 * 1024
LIB = Path('usr/lib/e-desktop')
DESKTOP = Path('usr/share/applications/e-desktop.desktop')
ICON = Path('usr/share/icons/hicolor/256x256/apps/e-desktop.png')
NOTICES = Path('usr/share/doc/e-desktop')
RUNTIME = 'https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64'
RUNTIME_SHA = '2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d'


def names(build):
    stem = f'e-desktop-{build.label}-{TARGET}'
    return {'appimage': stem + '.AppImage', 'deb': stem + '.deb', 'rpm': stem + '.rpm',
            'cli': cli.archive_name(build, TARGET)}


def manifest(folder, build, *, create=False):
    path = folder / ('preview-linux-x64.json' if build.preview_tag else 'latest-linux-x64.json')
    sizes = {}
    for name in names(build).values():
        try:
            info = (folder / name).lstat()
        except FileNotFoundError as error:
            raise ValueError(f'Missing Linux package: {name}') from error
        require(stat.S_ISREG(info.st_mode), f'Expected a regular Linux package file: {name}')
        size = info.st_size
        require(1 <= size <= ASSET_LIMIT,
                f'Invalid Linux package size for {name}: {size} bytes; expected 1..{ASSET_LIMIT} bytes')
        sizes[name] = size
    assets = {name: {'sha256': digest(folder / name), 'size': size} for name, size in sizes.items()}
    metadata = dict(build.manifest(TARGET), ipcVersion=release.ipc_version(), assets=assets)
    data = (json.dumps(metadata, indent=2, sort_keys=True) + '\n').encode()
    if create:
        path.write_bytes(data)
    else:
        require(path.read_bytes() == data, 'Linux metadata or digest mismatch')
    return path


def identity(build):
    if build.variant == 'preview':
        # A later Preview tag must win even if its workspace version goes backwards.
        if build.preview_tag:
            version = build.preview_tag.removeprefix('preview-') + '+' + build.version
        else:
            version = build.version + '~preview'
        return 'e-desktop-preview', version, 'e-desktop'
    return 'e-desktop', build.version, 'e-desktop-preview'


def resources(root, build):
    for directory in (DESKTOP.parent, ICON.parent, NOTICES, Path('usr/bin')):
        (root / directory).mkdir(parents=True, exist_ok=True)
    for name in CLIENTS:
        (root / 'usr/bin' / name).symlink_to('../lib/e-desktop/' + name)
    title = 'e Desktop Preview' if build.variant == 'preview' else 'e Desktop'
    (root / DESKTOP).write_text(f'''[Desktop Entry]
Type=Application
Name={title}
Exec=e-desktop
Icon=e-desktop
StartupWMClass=e-desktop
Terminal=false
Categories=Development;
''', encoding='utf-8')
    run('desktop-file-validate', root / DESKTOP)
    run('convert', ROOT / 'tools/macos/icon.png', '-resize', '256x256', '-strip', root / ICON)
    licenses = root / NOTICES
    copy_native_licenses(licenses)
    notices = ROOT / 'tools/macos/licenses'
    for path in (ROOT / 'LICENSE-MIT', ROOT / 'LICENSE-APACHE',
                 ROOT / 'crates/e-tui/assets/licenses/KaTeX-OFL.txt',
                 ROOT / 'crates/e-tui/assets/licenses/gpu-lexer-MIT.txt',
                 *(notices / name for name in ('kissfft-BSD-3-Clause.txt', 'onnxruntime-MIT.txt',
                   'onnxruntime-ThirdPartyNotices.txt', 'sherpa-onnx-Apache-2.0.txt', 'whisper.cpp-MIT.txt'))):
        shutil.copyfile(path, licenses / path.name)
    require(all(p.stat().st_size for p in licenses.iterdir()) and (root / ICON).stat().st_size, 'Empty Linux resource')


def inventory(root):
    files = {}
    for path in root.rglob('*'):
        name = path.relative_to(root)
        if path.is_symlink():
            files[name] = ('link', os.readlink(path))
        elif not path.is_dir():
            require(path.is_file(), f'Unexpected package entry: {name}')
            files[name] = (path.stat().st_mode & 0o7777, digest(path))
    return files


def smoke(root, build, pins):
    binaries = root / LIB
    require(helper_pins(binaries) == pins, 'Speech helpers changed after building Desktop')
    with (binaries / 'e-desktop').open('rb') as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
        for key, pin in pins.items():
            require(image.find(pin.encode()) >= 0, f'Missing or stale pin: {key}')
    for name in (*CLIENTS, *(f'e-voice-{engine}' for engine in ENGINES)):
        path = binaries / name
        with path.open('rb') as f:
            header = f.read(20)
        require(header.startswith(b'\x7fELF\x02\x01') and header[18:] == b'\x3e\0' and os.access(path, os.X_OK),
                f'Expected x86_64 ELF executable: {path}')
        require('not found' not in output('ldd', path), f'Missing shared library: {name}')
        if name.startswith('e-voice-'):
            result = subprocess.run([path], stdin=subprocess.DEVNULL, capture_output=True, timeout=15)
            require(result.returncode == 1 and b'Missing model' in result.stderr, f'Helper startup failed: {name}')
    launcher = root / 'AppRun'
    build.check(launcher if launcher.exists() else root / 'usr/bin/e-desktop')
    for name, flag in [('e', '--cli'), ('e-server', '--server')]:
        command = [launcher, flag] if launcher.exists() else [root / 'usr/bin' / name]
        run(*command, '--help', stdout=subprocess.DEVNULL, timeout=15)


def appimage(root, dest, extracted, build):
    launcher = root / 'AppRun'
    shutil.copyfile(ROOT / 'tools/linux/AppRun', launcher)
    launcher.chmod(0o755)
    desktop = root / 'e-desktop.desktop'
    desktop.write_text((root / DESKTOP).read_text('utf-8') + f'X-AppImage-Version={build.label}\n', encoding='utf-8')
    run('desktop-file-validate', desktop)
    for name, target in [('e-desktop.png', ICON), ('.DirIcon', ICON)]:
        (root / name).symlink_to(target)
    shutil.copyfile(ROOT / 'tools/linux/AppImage-runtime-LICENSE.txt', root / NOTICES / 'AppImage-runtime-LICENSE.txt')
    runtime = root.parent / 'runtime'
    run('/usr/bin/curl', '-q', '--proto', '=https', '-fsSL', '--retry', '2', '--max-time', '120',
        '--max-filesize', '944632', '-o', runtime, RUNTIME)
    require(digest(runtime) == RUNTIME_SHA, 'AppImage runtime digest mismatch')
    squash = root.parent / 'payload.squashfs'
    run('mksquashfs', root, squash, '-noappend', '-no-progress', '-all-root', '-no-xattrs', '-comp', 'zstd')
    with dest.open('wb') as out, squash.open('rb') as data:
        out.write(runtime.read_bytes())
        shutil.copyfileobj(data, out)
    dest.chmod(0o755)
    run(dest, '--appimage-extract', cwd=extracted.parent, stdout=subprocess.DEVNULL)
    (extracted.parent / 'squashfs-root').rename(extracted)


def deb(root, dest, extracted, build):
    name, version, conflicts = identity(build)
    # Debian accounts for each installed file in whole KiB and charges one KiB per directory.
    installed_kib = sum(1 if path.is_dir() else (path.lstat().st_size + 1023) // 1024
                        for path in root.rglob('*'))
    (root / 'DEBIAN').mkdir()
    (root / 'DEBIAN').chmod(0o755)
    # Let dpkg compute the actual libc/libstdc++ and other ELF version floors.
    work = root.parent / 'debian'
    work.mkdir()
    (work / 'control').write_text(f'Source: {name}\n\nPackage: {name}\nArchitecture: amd64\n', encoding='ascii')
    deps = output('dpkg-shlibdeps', '-O', *(p for p in (root / LIB).iterdir() if os.access(p, os.X_OK)),
                  cwd=root.parent)
    require(deps.startswith('shlibs:Depends=') and 'libc6' in deps and '\n' not in deps,
            'Missing Debian shared library dependencies')
    deps = deps.removeprefix('shlibs:Depends=').split(', ')
    detected = {entry.split()[0] for entry in deps}
    runtime = ('libvulkan1', 'libwayland-client0', 'libxcb1', 'libxkbcommon-x11-0', 'xdg-utils')
    deps.extend(name for name in runtime if name not in detected)
    (root / 'DEBIAN/control').write_text(f'''Package: {name}
Version: {version}-1
Architecture: amd64
Section: devel
Priority: optional
Maintainer: e contributors <noreply@github.com>
Installed-Size: {installed_kib}
Depends: {', '.join(deps)}
Recommends: xdg-desktop-portal, gnome-keyring
Conflicts: {conflicts}
Description: e Desktop, terminal client and local agent service
''', encoding='utf-8')
    run('dpkg-deb', '--root-owner-group', '-Zxz', '-z3', '--build', root, dest)
    actual = output('dpkg-deb', '--showformat=${Package} ${Version} ${Architecture}', '--show', dest)
    require(actual == f'{name} {version}-1 amd64', f'Unexpected DEB identity: {actual}')
    shutil.rmtree(root / 'DEBIAN')
    run('dpkg-deb', '--extract', dest, extracted)


def rpm(root, dest, extracted, build):
    name, version, conflicts = identity(build)
    top = root.parent / 'rpmbuild'
    top.mkdir()
    spec = top / 'desktop.spec'
    spec.write_text(f'''%global __os_install_post %{{nil}}
%global debug_package %{{nil}}
%global _build_id_links none
Name: {name}
Version: {version}
Release: 1
Summary: e Desktop, terminal client and local agent service
License: MIT OR Apache-2.0
Requires: vulkan-loader, libwayland-client, libxcb, libxkbcommon-x11, xdg-utils
Recommends: xdg-desktop-portal, gnome-keyring
Conflicts: {conflicts}

%description
Native desktop and terminal clients with a matching local service and CPU speech engines.

%install
mkdir -p "%{{buildroot}}"
cp -a "$E_RPM_ROOT/usr" "%{{buildroot}}/"

%files
%defattr(-,root,root,-)
/{LIB}
/usr/bin/e
/usr/bin/e-desktop
/usr/bin/e-server
/{DESKTOP}
/{ICON}
/{NOTICES}
''', encoding='utf-8')
    run('rpmbuild', '-bb', '--define', f'_topdir {top}', spec, env=dict(os.environ, E_RPM_ROOT=str(root)))
    result, = (top / 'RPMS/x86_64').glob('*.rpm')
    result.rename(dest)
    actual = output('rpm', '-qp', '--queryformat', '%{NAME} %{VERSION}-%{RELEASE} %{ARCH}', dest)
    require(actual == f'{name} {version}-1 x86_64', f'Unexpected RPM identity: {actual}')
    # The RPM owns the launcher symlinks, not /usr/bin. GNU cpio can defer
    # links containing '..' before creating their missing parent directory.
    (extracted / 'usr/bin').mkdir(parents=True)
    with tempfile.TemporaryFile() as archive:
        run('rpm2cpio', dest, stdout=archive)
        archive.seek(0)
        run('cpio', '-idm', '--no-absolute-filenames', stdin=archive, cwd=extracted)


def package(build):
    require('host: x86_64-unknown-linux-gnu' in output('rustc', '-vV'), 'Use native GNU/Linux x64 Rust')
    target = target_directory(build)
    directory = target / TARGET / build.folder
    with exclusive(target / TARGET / 'package.lock'), tempfile.TemporaryDirectory(dir=directory.parent) as temp:
        work = Path(temp)
        root = work / 'payload'
        binaries = root / LIB
        voice.engines(binaries)
        pins = helper_pins(binaries)
        build_clients(binaries, pins, build, target / 'cargo')
        resources(root, build)
        for path in root.rglob('*'):
            if not path.is_symlink():
                path.chmod(0o755 if path.is_dir() or path.parent == binaries else 0o644)
        build.check(binaries / 'e-desktop')
        shared = inventory(root)
        dist = work / 'dist'
        dist.mkdir()
        assets = names(build)
        cli.archive_pair(binaries, dist / assets['cli'])
        for kind, pack in [('appimage', appimage), ('deb', deb), ('rpm', rpm)]:
            stage = work / kind
            shutil.copytree(root, stage, symlinks=True)
            marker = stage / LIB / 'install-kind'
            marker.write_text(kind + '\n', encoding='ascii')
            marker.chmod(0o644)
            extracted = work / 'extracted'
            pack(stage, dist / assets[kind], extracted, build)
            actual = inventory(extracted)
            require(inventory(stage) == actual, f'Changed {kind} payload, permissions or links')
            require(shared.items() <= actual.items(), f'{kind} differs from the common build')
            smoke(extracted, build, pins)
            shutil.rmtree(extracted)
            shutil.rmtree(stage)
        if build.tag:
            manifest(dist, build, create=True)
        directory.mkdir(exist_ok=True)
        if (directory / 'dist').exists():
            shutil.rmtree(directory / 'dist')
        dist.rename(directory / 'dist')
        print(f'Linux packages: {directory / "dist"}')
