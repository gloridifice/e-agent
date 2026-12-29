"""Run the mock desktop with a local GPUI picker patch, leaving Cargo's cache untouched."""

import json
from pathlib import Path
import shutil
import subprocess


root = Path(__file__).resolve().parents[2]
patch = Path(__file__).with_suffix('.patch').read_text(encoding='utf-8').encode()
local = root / 'target' / 'gpui-pre'
apply = ['git', 'apply', '--directory=target/gpui-pre']
if not local.exists():
    host = subprocess.check_output(['rustc', '--print', 'host-tuple'], text=True).strip()
    metadata = subprocess.check_output([
        'cargo', 'metadata', '--locked', '--format-version', '1', '--filter-platform', host,
    ], cwd=root)
    package, = [p for p in json.loads(metadata)['packages'] if p['name'] == 'gpui-pre']
    source = Path(package['manifest_path']).parent
    shutil.copytree(source, local)
    subprocess.run(apply, input=patch, cwd=root, check=True)

subprocess.run([*apply, '--reverse', '--check'], input=patch, cwd=root, check=True)
subprocess.run([
    'cargo', 'run', '--locked', '--config', 'paths=["target/gpui-pre"]',
    '-p', 'e-desktop', '--bin', 'e-desktop', '--features', 'devtools',
    '--', '--mock', '--state-dir', 'target/demo-state',
], cwd=root, check=True)
