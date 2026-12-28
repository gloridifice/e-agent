"""Refresh the Windows x64 terminal pair in a Scoop bucket checkout."""
import json

from stable import HOME, Stable


if __name__ == '__main__':
    release = Stable.latest()
    url, digest = release.asset(f'TUIONLY_e-tui-{release.version}-windows-x64.zip')
    manifest = {
        'version': release.version,
        'description': 'Terminal frontend for coding agents with a local session service',
        'homepage': HOME,
        'license': 'MIT OR Apache-2.0',
        'architecture': {'64bit': {'url': url, 'hash': digest}},
        'bin': ['e.exe', 'e-server.exe'],
    }
    release.write('bucket/e-agent-tui.json', json.dumps(manifest, indent=4) + '\n')
