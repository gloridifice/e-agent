"""Native Windows x64 packaging. Only the hosted smoke job runs Setup."""
import os
import shutil
import subprocess
import tempfile
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

from . import release, signing, voice
from .build import (
    ROOT,
    build_clients,
    digest,
    exclusive,
    helper_pins,
    output,
    require,
    run,
    target_directory,
)


def toolchain():
    programs = Path(os.environ['ProgramFiles(x86)'])
    vs = Path(output(programs / 'Microsoft Visual Studio/Installer/vswhere.exe', '-latest', '-products', '*',
                     '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath', '-utf8'))
    script = vs / 'Common7/Tools/VsDevCmd.bat'
    require(script.is_file(), 'Visual Studio x64 C++ tools required')
    if os.environ.get('VSCMD_ARG_TGT_ARCH') != 'x64':
        command = f'call "{script}" -no_logo -arch=amd64 -host_arch=amd64 >nul && set'
        lines = subprocess.check_output(command, shell=True, encoding='oem')
        for line in lines.splitlines():
            key, _, value = line.partition('=')
            if key:
                os.environ[key] = value
    return vs


def compiler_path(compiler):
    if compiler:
        return compiler
    found = shutil.which('ISCC.exe')
    if found:
        return found
    for base in (Path(os.environ['LOCALAPPDATA']) / 'Programs', Path(os.environ['ProgramFiles(x86)'])):
        path = base / 'Inno Setup 6/ISCC.exe'
        if path.is_file():
            return path
    raise ValueError('Install Inno Setup 6, specify --compiler PATH or use --portable-only')


def compiler_ci():
    require(os.getenv('RUNNER_ENVIRONMENT') == 'github-hosted', 'Only install Inno on a disposable runner')
    temp = Path(os.environ['RUNNER_TEMP'])
    installer = temp / 'innosetup.exe'
    run('curl.exe', '-q', '-fLsS', '--retry', '2', '-o', installer,
        'https://github.com/jrsoftware/issrc/releases/download/is-6_7_4/innosetup-6.7.4.exe')
    require(digest(installer) == 'a549929319f9120716677c685535ca4671e4b937b5fdc87e2585f32d8eb30e8c',
            'Compiler digest mismatch')
    run(installer, '/CURRENTUSER', '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', f'/DIR={temp / "iscc"}')
    return temp / 'iscc/ISCC.exe'


def stage_runtime(stage, vs, crt_dir):
    if not crt_dir:
        matches = (vs / 'VC/Redist/MSVC').glob('*/x64/Microsoft.VC*.CRT')
        crt_dir = max(matches, key=lambda p: tuple(map(int, p.parts[-3].split('.'))))
    crt = crt_dir / 'vcruntime140.dll'
    run('signtool.exe', 'verify', '/pa', '/r', 'Microsoft Root Certificate Authority', crt)
    shutil.copy(crt, stage)
    for name in release.FILES:
        with (stage / name).open('rb') as binary:
            binary.seek(0x3c)
            binary.seek(int.from_bytes(binary.read(4), 'little'))
            require(binary.read(6) == b'PE\0\0\x64\x86', f'Not a Windows x64 binary: {name}')
    licenses = stage / 'licenses'
    licenses.mkdir()
    for file in (ROOT / 'LICENSE-MIT', ROOT / 'LICENSE-APACHE', *(ROOT / 'crates/e-tui/assets/licenses').glob('*.txt')):
        shutil.copy(file, licenses)
    assets = ROOT / 'crates/e-desktop/assets'
    shutil.copy(assets / 'fonts/Inter-OFL.txt', licenses)
    shutil.copy(assets / 'fonts/OFL.txt', licenses / 'JetBrainsMono-OFL.txt')
    shutil.copy(assets / 'agents/LICENSE-LobeHub', licenses / 'LobeHub-MIT.txt')


def archive_symbols(pack, profile, stage):
    pdb = profile / 'e_desktop.pdb'
    image = digest(stage / 'e-desktop.exe')
    if pdb.exists() and image == digest(profile / 'e-desktop.exe'):
        symbols = pack / 'symbols' / image
        symbols.mkdir(parents=True, exist_ok=True)
        shutil.copy(stage / 'e-desktop.exe', symbols)
        shutil.copy(pdb, symbols)


def package(args, build):
    require(os.getenv('WINDOWS_SIGNING_MODE', 'unsigned') == 'unsigned', 'Only unsigned Windows builds are configured')
    vs = toolchain()
    local = build.mode == 'local'
    setup = not args.portable_only and build.variant != 'debug'
    if setup:
        compiler = compiler_path(args.compiler) if local else compiler_ci()
    pack = target_directory(build)
    dest = pack / release.TARGET / build.folder
    dest.mkdir(parents=True, exist_ok=True)
    with exclusive(pack / 'windows.lock'), tempfile.TemporaryDirectory(dir=pack) as tmp:
        stage, out = Path(tmp) / 'app', Path(tmp) / 'dist'
        out.mkdir()
        voice.engines(stage)
        profile = build_clients(stage, helper_pins(stage, '.exe'), build, pack / 'cargo')
        stage_runtime(stage, vs, args.crt_dir)
        build.check(stage / 'e-desktop.exe')
        if not local:
            release.prepare(stage, out, build)
        archive_symbols(pack, profile, stage)
        names = release.names(build.label)
        product = 'gloridifice.e-desktop' + ('-preview' if build.variant == 'preview' else '')
        if setup:
            title = 'e Desktop Preview' if build.variant == 'preview' else 'e Desktop'
            run(compiler, '/Qp', f'/DProductVersion={build.label}', f'/DProductId={product}', f'/DProductName={title}',
                f'/DOutputStem={Path(names["setup"]).stem}', f'/DPayload={stage}', f'/O{out}', ROOT / 'tools/windows/desktop.iss')
        (stage / 'portable.bundle').write_text('Create portable.flag here to use private data/config and data/state.', 'utf-8')
        with ZipFile(out / names['portable'], 'w', compression=ZIP_DEFLATED) as archive:
            for file in sorted(stage.rglob('*')):
                if file.is_file():
                    archive.write(file, file.relative_to(stage))
        if local:
            app = dest / 'app'
            if app.exists():
                require(not (app / 'data').exists(), 'Move portable data outside the build tree before rebuilding')
                app.rename(Path(tmp) / 'old')
            stage.rename(app)
        else:
            release.validate(out, build, finalize=True)
            from .windows_smoke import smoke
            smoke(out, names, profile, product, build)
            if build.mode == 'manual':
                signing.sign([release.manifest_path(out, build)], test=True)
                from .publish import checksums
                checksums(out)
        if (dest / 'dist').exists():
            (dest / 'dist').rename(Path(tmp) / 'old-dist')
        out.rename(dest / 'dist')
        print(f'Windows packages: {dest}')
