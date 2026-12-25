"""Record the English Ferra desktop fixture on Windows. See doco/guides/demo-recording.md."""
import argparse
import ctypes
import json
import math
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

import win32api
import win32con as wm
import win32gui as gui
import win32process
from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = Path(__file__).with_name('demo.en.json').resolve()
ORIGINAL = ROOT / 'crates/e-desktop/src/demo.json'
SESSIONS = json.loads(FIXTURE.read_text('utf8'))
TABS = ['demo-charts', 'demo-tools', 'demo-code-math', 'demo-memory', 'demo-build-breakdown', 'search', 'demo-children']
ROWS = {session: 262 + 32 * i for i, session in enumerate(TABS)}
SIZE = (1920, 1080)
INSET = 60
WIDTH, HEIGHT = (n - INSET * 2 for n in SIZE)
FPS, SECONDS = 60, 19.5
FRAMES = round(FPS * SECONDS)
PROMPT = 'Can we speed up compilation?'
# Start, arrival, client coordinates and optional action on arrival.
MOVES = [
    (0.0, 0.1, 612, 570, None),
    (0.35, 0.75, 1085, 510, None),
    (1.1, 1.45, 1455, 525, None),
    (1.85, 2.45, 159, ROWS['demo-code-math'], 'click'),
    (4.15, 4.35, 139, ROWS['demo-memory'], 'click'),
    (4.65, 5.1, 1055, 365, None),
    (5.35, 5.65, 955, 690, 'scroll'),
    (6.35, 6.8, 151, ROWS['search'], 'click'),
    (7.35, 7.75, 765, 304, 'click'),
    (7.95, 8.2, 1030, 299, None),
    (9.2, 9.65, 148, ROWS['demo-children'], 'click'),
    (11.0, 11.2, 162, ROWS['demo-build-breakdown'], 'click'),
    (11.45, 11.95, 1100, 432, None),
    (12.45, 12.85, 775, 879, 'click'),  # Model picker
    (13.2, 13.45, 778, 668, 'click'),   # Codex / OpenAI
    (14.0, 14.35, 992, 606, 'click'),   # gpt-5.5
    (14.65, 14.95, 1120, 827, 'compose'),
    (17.0, 17.35, 1462, 879, 'click'),  # Send
    (17.65, 17.95, 1550, 760, None),
]


def structure(value):
    if isinstance(value, list):
        return [structure(item) for item in value]
    if isinstance(value, dict):
        return {key: None if key in {'title', 'label', 'detail', 'User', 'Thinking', 'text'}
                or (key == 'Answer' and isinstance(item, str)) else structure(item)
                for key, item in value.items()}
    return value


def start(directory):
    original = [row for row in json.loads(ORIGINAL.read_text('utf8')) if not row.get('questions')]
    if structure(SESSIONS) != structure(original):
        raise ValueError('The English fixture no longer matches the bundled demo. Update it before recording.')
    tabs = dict(enumerate(TABS, 1))
    split = {'id': 3, 'vertical': True, 'ratio': 0.19, 'children': [
        {'Dock': {'id': 1, 'tabs': [0], 'active': 0}},
        {'Dock': {'id': 2, 'tabs': list(tabs), 'active': 1}},
    ]}
    state = {
        'language': 'en', 'theme': 'ferra', 'typography': {'global': 120},
        'layout': {'root': {'Split': split}, 'focused': 2}, 'tabs': tabs,
        'projects': [], 'collapsed': [], 'reduced': False, 'aliases': {}, 'preview': {},
    }
    (directory / 'desktop-demo-v1.json').write_text(json.dumps(state), encoding='utf8')
    return sp.Popen([ROOT / 'target/release/e-desktop.exe', '--fixture', FIXTURE,
                     '--state-dir', directory], cwd=ROOT, env=dict(os.environ, EAGENT_CONFIG_DIR=str(directory)))


def window(proc):
    handles = []

    def visit(hwnd, _):
        if (win32process.GetWindowThreadProcessId(hwnd)[1] == proc.pid
                and gui.IsWindowVisible(hwnd) and gui.GetWindowText(hwnd) == 'e Desktop · Demo'):
            handles.append(hwnd)
        return True

    deadline = time.monotonic() + 15
    while not handles:
        if proc.poll() is not None or time.monotonic() > deadline:
            raise RuntimeError('No fixture window')
        gui.EnumWindows(visit, None)
        time.sleep(0.05)
    hwnd = handles[0]
    left, top, right, bottom = gui.GetWindowRect(hwnd)
    _, _, w, h = gui.GetClientRect(hwnd)
    scale = ctypes.windll.user32.GetDpiForWindow(hwnd) / 96
    size = round(WIDTH * scale), round(HEIGHT * scale)
    gui.MoveWindow(hwnd, 50, 40, size[0] + right - left - w, size[1] + bottom - top - h, True)
    time.sleep(1)
    if gui.GetClientRect(hwnd)[2:] != size:
        raise RuntimeError('Recording requires an 1800 × 960 logical client area')
    return hwnd


def artwork(directory):
    # A transparent cutout over the client capture keeps other windows out of the margins.
    mask = Image.new('L', (SIZE[0] * 4, SIZE[1] * 4))
    edge = INSET * 4
    bounds = (edge, edge, mask.width - edge - 1, mask.height - edge - 1)
    ImageDraw.Draw(mask).rounded_rectangle(bounds, 14 * 4, fill=255)
    mask = mask.resize(SIZE, Image.Resampling.LANCZOS)
    shadow = Image.new('L', SIZE)
    shadow.paste(mask, (0, 12))
    frame = Image.composite(Image.new('RGB', SIZE, '#615356'), Image.new('RGB', SIZE, '#D7CCCA'),
                            shadow.filter(ImageFilter.GaussianBlur(19)))
    frame.putalpha(mask.point(lambda a: 255 - a))
    frame.save(directory / 'frame.png')

    cursor = Image.new('RGBA', (120, 144))
    outline = [(12, 12), (12, 108), (39, 84), (58, 126), (77, 117), (58, 76), (94, 76)]
    draw = ImageDraw.Draw(cursor)
    draw.polygon(outline, 'white')
    draw.line(outline + [outline[0]], '#161417', width=6, joint='curve')
    cursor.resize((30, 36), Image.Resampling.LANCZOS).save(directory / 'cursor.png')


def cursor_axis(index):
    # The pointer follows the same eased path as the window messages, not the user's mouse.
    terms = [str(INSET - 3 + MOVES[0][index])]
    for prev, move in zip(MOVES, MOVES[1:]):
        start, end = move[:2]
        distance = move[index] - prev[index]
        terms.append(f'{distance}*(1-cos(PI*clip((t-{start})/{end-start:.3f},0,1)))/2')
    return '+'.join(terms)


def drive(hwnd, proc, warmup=False):
    scale = ctypes.windll.user32.GetDpiForWindow(hwnd) / 96

    def post(msg, param, point=None):
        if proc.poll() is not None or win32process.GetWindowThreadProcessId(hwnd)[1] != proc.pid:
            raise RuntimeError('Lost the fixture window')
        lparam = 1
        if point is not None:
            pixels = tuple(round(axis * scale) for axis in point)
            if msg == wm.WM_MOUSEWHEEL:
                pixels = gui.ClientToScreen(hwnd, pixels)
            lparam = win32api.MAKELONG(*pixels)
        gui.PostMessage(hwnd, msg, param, lparam)

    x, y = MOVES[0][2:4]
    if warmup:
        # Prime native formula, diagram and code rendering, then return to the first chart.
        for session in ['demo-code-math', 'search', 'demo-memory', 'demo-charts']:
            for msg in [wm.WM_MOUSEMOVE, wm.WM_LBUTTONDOWN, wm.WM_LBUTTONUP]:
                post(msg, int(msg == wm.WM_LBUTTONDOWN), (140, ROWS[session]))
            time.sleep(0.45)
            post(wm.WM_MOUSEMOVE, 0, (x, y))
            if session == 'demo-memory':
                post(wm.WM_MOUSEWHEEL, 1200 << 16, (x, y))
                time.sleep(0.35)
        return

    origin = time.perf_counter()

    def wait(t):
        time.sleep(max(0, origin + t - time.perf_counter()))

    for start, end, tx, ty, action in MOVES:
        steps = round((end - start) * FPS)
        for i in range(1, steps + 1):
            wait(start + i / FPS)
            k = (1 - math.cos(math.pi * i / steps)) / 2
            post(wm.WM_MOUSEMOVE, 0, (round(x + (tx - x) * k), round(y + (ty - y) * k)))
        x, y = tx, ty
        if action in ('click', 'compose'):
            wait(end + 0.06)
            post(wm.WM_LBUTTONDOWN, 1, (x, y))
            wait(end + 0.13)
            post(wm.WM_LBUTTONUP, 0, (x, y))
            if action == 'compose':
                for i, char in enumerate(PROMPT):
                    wait(end + 0.25 + i * 0.06)
                    post(wm.WM_CHAR, ord(char))
        elif action == 'scroll':
            for i in range(24):
                wait(end + i / FPS)
                post(wm.WM_MOUSEWHEEL, -15 << 16, (x, y))


def record(hwnd, proc, directory):
    artwork(directory)
    graph = (f'gfxcapture=hwnd={hwnd}:capture_cursor=0:width={WIDTH}:height={HEIGHT}:resize_mode=scale,hwdownload,format=bgra,'
             f'showinfo=checksum=0,fps={FPS},pad={SIZE[0]}:{SIZE[1]}:{INSET}:{INSET}[app];'
             '[app][0:v]overlay=format=rgb[framed];'
             f"[framed][1:v]overlay=x='{cursor_axis(2)}':y='{cursor_axis(3)}':format=rgb,"
             'scale=out_color_matrix=bt709,format=yuv420p')
    command = ['ffmpeg', '-hide_banner', '-nostdin', '-nostats', '-i', 'frame.png', '-i', 'cursor.png',
               '-filter_complex', graph, '-frames:v', str(FRAMES), '-an', '-c:v', 'libx264',
               '-crf', '12', '-preset', 'veryfast', '-maxrate', '3600k', '-bufsize', '7200k',
               '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709',
               '-movflags', '+faststart', 'clip.mp4']
    log = directory / 'ffmpeg.log'
    with log.open('wb') as err, sp.Popen(command, cwd=directory, stderr=err) as encoder:
        try:
            deadline = time.monotonic() + 10
            while 'pts_time:' not in log.read_text(errors='replace'):
                if encoder.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError('Could not start window capture')
                time.sleep(0.005)
            drive(hwnd, proc)
            if encoder.wait(timeout=15) or proc.poll() is not None:
                raise RuntimeError('Window capture failed')
        except BaseException:
            encoder.kill()
            print(log.read_text(errors='replace')[-1800:])
            raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, default=ROOT / 'desktop-demo.mp4')
    output = parser.parse_args().output.resolve()
    if output.exists():
        parser.error(f'Output already exists: {output}')
    if not ctypes.windll.user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4)):
        raise ctypes.WinError()
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        directory = Path(temp)
        with start(directory) as proc:
            try:
                hwnd = window(proc)
                drive(hwnd, proc, warmup=True)
                record(hwnd, proc, directory)
            finally:
                if proc.poll() is None:
                    proc.terminate()
        clip = directory / 'clip.mp4'
        info = json.loads(sp.check_output(['ffprobe', '-v', 'error', '-show_streams', '-of', 'json', clip]))
        stream, = info['streams']
        if (stream['codec_name'] != 'h264' or (stream['width'], stream['height']) != SIZE
                or stream['avg_frame_rate'] != f'{FPS}/1' or int(stream['nb_frames']) != FRAMES
                or float(stream['duration']) > 20
                or clip.stat().st_size >= 10_000_000):
            raise RuntimeError('Video did not meet the output limits')
        clip.rename(output)
        print(f'{output} ({stream["duration"]} s, {output.stat().st_size:,} bytes)')


if __name__ == '__main__':
    main()
