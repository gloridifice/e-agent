"""Create a native drag-to-install disk image without a Finder session."""
import os
import subprocess

from ds_store import DSStore
from mac_alias import Alias

from .build import ROOT, require, run

BACKGROUND = '.background/tide.tiff'
BOUNDS = '{{160, 160}, {688, 404}}'
APP = (172, 135)
APPLICATIONS = (516, 135)


def artwork(stage, volume):
    # Ferra tide, frame 12. Magda Ehlers, https://www.pexels.com/video/37604242/ (Pexels License).
    target = volume / BACKGROUND
    target.parent.mkdir()
    layers = []
    for scale in (1, 2):
        layer = stage / f'tide-{scale}.tiff'
        dpi = str(72 * scale)
        run('sips', '-s', 'format', 'tiff', '-z', str(404 * scale), str(688 * scale),
            '-s', 'dpiWidth', dpi, '-s', 'dpiHeight', dpi, ROOT / 'tools/macos/tide.png',
            '--out', layer, stdout=subprocess.DEVNULL)
        layers.append(layer)
    run('tiffutil', '-cat', *layers, '-out', target)


def create(stage, volume, app, dmg):
    artwork(stage, volume)
    writable = stage / 'layout.dmg'
    mount = stage / 'layout'
    run('hdiutil', 'create', '-volname', app.stem, '-fs', 'HFS+', '-format', 'UDRW',
        '-srcfolder', volume, writable)
    run('hdiutil', 'attach', '-nobrowse', '-noautoopen', '-mountpoint', mount, writable)
    try:
        # Finder needs the final volume's file IDs, not those of the staging folder.
        alias = Alias.for_file(str((mount / BACKGROUND).resolve()))
        alias.volume.posix_path = f'/Volumes/{app.stem}'
        with DSStore.open(str(mount / '.DS_Store'), 'w+') as store:
            root = store['.']
            root['vSrn'] = ('long', 1)
            root['vstl'] = ('type', b'icnv')
            root['bwsp'] = {
                'WindowBounds': BOUNDS, 'ShowSidebar': False, 'ShowToolbar': False,
                'ShowStatusBar': False, 'ShowPathbar': False, 'ShowTabView': False,
            }
            root['icvp'] = {
                'viewOptionsVersion': 1, 'arrangeBy': 'none', 'iconSize': 120.0, 'textSize': 14.0,
                'showIconPreview': False, 'showItemInfo': False, 'labelOnBottom': True,
                'scrollPositionX': 0.0, 'scrollPositionY': 0.0, 'gridSpacing': 100.0,
                'backgroundType': 2, 'backgroundImageAlias': alias.to_bytes(),
            }
            store[app.name]['Iloc'] = APP
            store['Applications']['Iloc'] = APPLICATIONS
    finally:
        run('hdiutil', 'detach', mount)
    run('hdiutil', 'convert', writable, '-format', 'UDZO', '-o', dmg)


def verify(mount, app):
    require(os.readlink(mount / 'Applications') == '/Applications', 'Invalid Applications link')
    with DSStore.open(str(mount / '.DS_Store'), 'r') as store:
        require(store['.']['bwsp']['WindowBounds'] == BOUNDS and store[app.name]['Iloc'] == APP
                and store['Applications']['Iloc'] == APPLICATIONS, 'Incorrect Finder layout')
        view = store['.']['icvp']
        alias = Alias.from_bytes(view['backgroundImageAlias'])
        require(view['backgroundType'] == 2 and alias.target.posix_path == '/' + BACKGROUND
                and alias.target.cnid == (mount / BACKGROUND).stat().st_ino, 'Broken Finder background')
