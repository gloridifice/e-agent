"""Build the two isolated speech engines against verified Sherpa static libraries."""
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

from .build import ENGINES, ROOT, digest, exclusive, require, run

VOICE = ROOT / 'tools/voice'
VERSION = 'v1.12.39'


def engines(out):
    windows = sys.platform == 'win32'
    if windows:
        triple, suffix = 'x86_64-pc-windows-msvc', '.exe'
        archive = f'sherpa-onnx-{VERSION}-win-x64-static-MT-Release-lib'
        sha = '2ed08b1b475e8b1ee90555c64c1bcd55e65639a2876bdb14cbd01f913690ee45'
        limit = '268435456'
        default = Path(tempfile.gettempdir()) / 'ev-desktop'
    elif sys.platform == 'linux':
        triple, suffix = 'x86_64-unknown-linux-gnu', ''
        archive = f'sherpa-onnx-{VERSION}-linux-x64-static-lib'
        sha = '6ea5c772e35bde76ac7892809c5d05e7edf0bb57798fcea67fd7a0f77eafc344'
        limit = '20146638'
        default = VOICE / 'target'
    else:
        triple, suffix = 'aarch64-apple-darwin', ''
        archive = f'sherpa-onnx-{VERSION}-osx-arm64-static-lib'
        sha = 'a78aeccaed65e2fd5419b32e07ad2b2eea2dff71ed087a320a8a97938a71f31d'
        limit = '18556146'
        default = VOICE / 'target'
    target = Path(os.environ.get('E_VOICE_TARGET_DIR', default)).resolve()
    cached = target / f'{archive}.tar.bz2'
    native = target / ('native-' + sha[:16])
    out.mkdir(parents=True, exist_ok=True)
    with exclusive(target / 'voice-build.lock'):
        if native.exists():
            shutil.rmtree(native)
        native.mkdir()
        try:
            if not cached.is_file() or digest(cached) != sha:
                curl = Path(os.environ['SystemRoot']) / 'System32/curl.exe' if windows else '/usr/bin/curl'
                download = native / 'download'
                run(curl, '-q', '--proto', '=https', '--fail', '--location', '--silent', '--show-error',
                    '--connect-timeout', '15', '--max-time', '300', '--retry', '2', '--max-filesize',
                    limit, '--output', download,
                    f'https://github.com/k2-fsa/sherpa-onnx/releases/download/{VERSION}/{cached.name}')
                require(digest(download) == sha, 'Sherpa archive digest mismatch')
                download.replace(cached)
            with tarfile.open(cached, 'r:bz2') as package:
                package.extractall(native, filter='data')
            lib = native / archive / 'lib'
            require(lib.is_dir(), 'Missing Sherpa native libraries')
            env = dict(os.environ, SHERPA_ONNX_LIB_DIR=str(lib), GGML_NATIVE='OFF')
            if windows:
                env['CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS'] = '-C target-feature=+crt-static'
            elif sys.platform == 'darwin':
                env['MACOSX_DEPLOYMENT_TARGET'] = '14.0'
            else:
                # GGML_NATIVE=OFF alone enables AVX2 on native x86 builds.
                for feature in ('SSE42', 'AVX', 'AVX2', 'BMI2', 'FMA', 'F16C'):
                    env['GGML_' + feature] = 'OFF'
            for engine in ENGINES:
                folder = target / engine
                env['CARGO_BUILD_BUILD_DIR'] = str(folder)
                with subprocess.Popen(['cargo', 'build', '--locked', '--release', '--features', engine,
                                       '--target', triple, '--target-dir', folder], cwd=VOICE, env=env) as process:
                    try:
                        code = process.wait(timeout=900 if windows else 3600)
                    except subprocess.TimeoutExpired:
                        if windows:
                            subprocess.run(['taskkill', '/F', '/T', '/PID', str(process.pid)], check=False)
                        process.kill()
                        raise
                    require(code == 0, f'Failed to build {engine}')
                shutil.copy(folder / triple / 'release' / ('e-voice' + suffix), out / f'e-voice-{engine}{suffix}')
        finally:
            shutil.rmtree(native)
