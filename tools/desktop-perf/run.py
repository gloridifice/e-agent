"""Windows-only benchmark driver. All input messages target the spawned fixture HWND."""
import argparse
import csv
import ctypes as ct
from ctypes import wintypes as wt
import json
import os
from pathlib import Path
import subprocess as sp
import time
from threading import Event, Thread

import psutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'target/desktop-perf'
USER = ct.windll.user32
if not USER.SetThreadDpiAwarenessContext(ct.c_void_p(-4)):
    raise ct.WinError()
PM = Path(os.environ.get('PRESENTMON', r'C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe'))
clock = time.perf_counter


def fixture(n):
    def item(i):
        if i % 10 == 0:
            return {'User': f'Inspect batch {i // 10}'}
        if i % 10 == 3:
            return {'Tool': {'label': '读取 main.rs', 'detail': f'fn sample_{i}() {{}}'}}
        if i % 10 == 6:
            return {'Answer': f'Example {i}\n\n```rust\nfn sample_{i}() {{}}\n```'}
        return {'Answer': f'**Result {i}**: check `value` and continue.'}
    return {'id': f'perf-{n}', 'cwd': str(ROOT), 'title': f'History {n}',
            'route': {'backend': 'codex', 'model': None},
            'items': [item(i) for i in range(n)]}


def window(proc):
    handles = []

    @ct.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        pid = wt.DWORD()
        USER.GetWindowThreadProcessId(hwnd, ct.byref(pid))
        if pid.value == proc.pid and USER.IsWindowVisible(hwnd) and USER.GetWindowTextLengthW(hwnd):
            handles.append(hwnd)
        return True

    deadline = clock() + 45
    while not handles and clock() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f'desktop exited: {proc.returncode}')
        USER.EnumWindows(visit, 0)
        if not handles:
            time.sleep(.01)
    if not handles:
        raise TimeoutError('no desktop window')
    return handles[0]


def resources(proc, path, stop, phase):
    process = psutil.Process(proc.pid)
    with path.open('w', newline='') as f:
        writer = csv.writer(f)
        writer.writerow(['qpc_s', 'phase', 'cpu_core_pct', 'working_mib', 'private_mib', 'foreground', 'minimized'])
        last = clock()
        cpu = sum(process.cpu_times()[:2])
        while proc.poll() is None and not stop.wait(.5):
            now = clock()
            total = sum(process.cpu_times()[:2])
            mem = process.memory_info()
            writer.writerow([now, phase[0], 100 * (total - cpu) / (now - last), mem.rss / 2**20,
                             mem.private / 2**20, int(USER.GetForegroundWindow() == phase[1]),
                             int(USER.IsIconic(phase[1]))])
            f.flush()
            last, cpu = now, total


def run(args):
    if not args.name or Path(args.name).name != args.name or args.name == '..':
        raise ValueError('use a new run name, not a path')
    out = OUT / args.name
    out.mkdir(parents=True, exist_ok=False)
    path = out / 'fixture.json'
    path.write_text(json.dumps([fixture(n) for n in args.sizes]), encoding='utf8')
    env = os.environ.copy()
    env.pop('EAGENT_TRACY', None)
    if args.trace:
        env['EAGENT_TRACY'] = '1'
    exe = OUT / ('profile.exe' if args.trace else 'plain.exe')
    meta = {'args': vars(args), 'commit': sp.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
            'power': sp.check_output(['powercfg', '/getactivescheme']).decode('mbcs', errors='replace').strip(),
            'exe': str(exe), 'cpu': os.environ.get('PROCESSOR_IDENTIFIER')}
    stop = Event()
    helpers = []
    proc = service = None
    try:
        command = [exe, '--fixture', path, '--state-dir', out]
        if args.scenario == 'live':
            state = out / 'state'
            env['EAGENT_CONFIG_DIR'] = str(out)
            env.pop('EAGENT_TRACY', None)
            service = sp.Popen([ROOT / 'target/release/examples/perf_service.exe', '--state-dir', state],
                               env=env, cwd=out, stdout=sp.PIPE, text=True)
            if service.stdout.readline().strip() != 'seeded':
                raise RuntimeError('service seed failed')
            time.sleep(1)
            if service.poll() is not None:
                raise RuntimeError('service startup failed')
            command = [exe, '--state-dir', state, '--cwd', state]
            if args.trace:
                env['EAGENT_TRACY'] = '1'
        start = clock()
        proc = sp.Popen(command, env=env, cwd=ROOT)
        hwnd = window(proc)
        meta.update(pid=proc.pid, visible_ms=1000 * (clock() - start), dpi=USER.GetDpiForWindow(hwnd))
        print(out, meta, flush=True)
        (out / 'meta.json').write_text(json.dumps(meta, indent=2), encoding='utf8')
        phase = ['warmup', hwnd]
        sampler = Thread(target=resources, args=(proc, out / 'resources.csv', stop, phase))
        sampler.start()
        if service:
            Thread(target=resources, args=(service, out / 'service.csv', stop, phase)).start()
        if args.trace:
            owners = {s.pid for s in psutil.net_connections('tcp') if s.status == 'LISTEN' and s.laddr.port == 8086}
            if owners != {proc.pid}:
                raise RuntimeError(f'Tracy port 8086 not uniquely owned by benchmark: {owners}')
            helpers.append(sp.Popen(['tracy-capture', '-o', out / 'ui.tracy', '-s', str(args.trace)],
                                    stdout=(out / 'capture.log').open('wb'), stderr=sp.STDOUT))
        if args.present:
            helpers.append(sp.Popen([PM, '--process_id', str(proc.pid), '--session_name', f'EPerf{proc.pid}',
                                     '--qpc_time_ms', '--no_console_stats', '--terminate_on_proc_exit',
                                     '--output_file', out / 'frames.csv'], stdout=(out / 'present.log').open('wb'), stderr=sp.STDOUT))
        time.sleep(args.warmup)
        if args.minimized:
            USER.ShowWindowAsync(hwnd, 6)
            time.sleep(1)
        phase[0] = 'idle'
        if args.scenario != 'idle':
            from scenarios import exercise
            exercise(hwnd, proc, args, phase, out)
        else:
            try:
                proc.wait(timeout=args.seconds)
            except sp.TimeoutExpired:
                pass
            else:
                raise RuntimeError('desktop closed early')
        if service and service.poll() is not None:
            raise RuntimeError('service exited early')
    finally:
        stop.set()
        for owned in (proc, service):
            if owned and owned.poll() is None:
                owned.terminate()
                owned.wait(timeout=10)
        for child in helpers:
            try:
                child.wait(timeout=15)
            except sp.TimeoutExpired:
                child.kill()
                child.wait()
            if child.returncode:
                print('Capture failed:', child.args, child.returncode)
    if args.trace:
        for name, flag in [('zones', '-u'), ('messages', '-m'), ('plots', '-up')]:
            with (out / f'{name}.csv').open('wb') as f:
                sp.run(['tracy-csvexport', flag, out / 'ui.tracy'], stdout=f, check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('name')
    parser.add_argument('--sizes', nargs='+', type=int, default=[20, 200, 2000, 10000])
    parser.add_argument('--seconds', type=int, default=60)
    parser.add_argument('--warmup', type=int, default=5)
    parser.add_argument('--minimized', action='store_true')
    parser.add_argument('--trace', type=int, metavar='SECONDS')
    parser.add_argument('--present', action='store_true')
    parser.add_argument('--scenario', choices=['idle', 'interaction', 'retention', 'live'], default='idle')
    run(parser.parse_args())
