import csv
import ctypes as ct
from ctypes import wintypes as wt
import shutil
import subprocess as sp
import time

user = ct.windll.user32


def exercise(hwnd, proc, args, phase, out):
    scale = user.GetDpiForWindow(hwnd) / 96
    rect = wt.RECT()
    user.GetClientRect(hwnd, ct.byref(rect))
    w, h = rect.right / scale, rect.bottom / scale

    def post(msg, param, pos):
        pid = wt.DWORD()
        user.GetWindowThreadProcessId(hwnd, ct.byref(pid))
        if pid.value != proc.pid or proc.poll() is not None:
            raise RuntimeError('lost fixture window')
        if not user.PostMessageW(hwnd, msg, param, pos):
            raise RuntimeError('input was not queued')

    def point(x, y):
        return round(x * scale) & 65535 | (round(y * scale) & 65535) << 16

    def click(x, y):
        pos = point(x, y)
        post(0x200, 0, pos)
        post(0x201, 1, pos)
        post(0x202, 0, pos)

    def select(i):
        click(94, 216 + 30 * i)

    def evidence(name):
        path = sp.check_output(['cutty', '--pid', str(proc.pid), '-r', '0.5x'], text=True, timeout=10).strip()
        shutil.move(path, out / f'{name}.png')

    def scroll():
        p = wt.POINT(round(480 * scale), round(310 * scale))
        user.ClientToScreen(hwnd, ct.byref(p))
        for direction in (1, -1):
            for _ in range(60):
                post(0x20a, direction * 120 << 16, (p.x & 65535) | (p.y & 65535) << 16)
                time.sleep(1 / 60)

    def send():
        click(440, h - 108)
        for char in 'benchmark':
            post(0x102, ord(char), 1)
            time.sleep(.03)
        post(0x100, 13, 0x1c0001)
        post(0x101, 13, 0xc01c0001)

    def record(name, action):
        phase[0] = name
        start = time.perf_counter()
        action()
        writer.writerow([name, start, time.perf_counter()])
        f.flush()
        phase[0] = 'settle'

    def switches(count):
        for i in range(count):
            select((i + 1) % 2)
            time.sleep(.35)

    with (out / 'actions.csv').open('w', newline='') as f:
        writer = csv.writer(f)
        writer.writerow(['phase', 'start_s', 'end_s'])
        evidence('initial')
        if args.scenario == 'live':
            select(0)
            time.sleep(2)
            evidence('attached')
            phase[0] = 'live-idle'
            time.sleep(args.seconds)
            return
        if args.scenario == 'retention':
            record('switch', lambda: switches(200))
            for _ in range(100):
                for _ in range(2):
                    click(w - 65, 61)
                    time.sleep(.3)
            evidence('after')
            time.sleep(30)
            return
        select(1)
        time.sleep(1)
        evidence('second')
        record('scroll', scroll)
        time.sleep(.5)
        record('stream', send)
        time.sleep(.5)
        evidence('stream')
        record('switch', lambda: switches(10))
        evidence('first')
        for i in range(2, len(args.sizes)):
            record(f'cold-{args.sizes[i]}', lambda: select(i))
            time.sleep(4)
            evidence(f'cold-{args.sizes[i]}')
            record(f'scroll-{args.sizes[i]}', scroll)
            time.sleep(1)
        phase[0] = 'post-stream'
        time.sleep(args.seconds)
