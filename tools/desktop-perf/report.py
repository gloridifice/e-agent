"""Summarize a single run; never infer displayed FPS from UI work."""
import argparse
import csv
from collections import defaultdict
import json
import math
from pathlib import Path
from statistics import mean


def stats(samples):
    s = sorted(samples)
    if not s:
        return None
    return dict(n=len(s), mean=round(mean(s), 3), max=round(s[-1], 3), **{
        f'p{p}': round(s[math.ceil(len(s) * p / 100) - 1], 3) for p in (50, 95, 99)})


def rows(path):
    with path.open(encoding='utf-8-sig', newline='') as f:
        yield from csv.DictReader(f)


def resources(path):
    groups = defaultdict(list)
    for row in rows(path):
        groups[row['phase']].append(row)
    result = {}
    for phase, data in groups.items():
        result[phase] = {key: stats([float(r[key]) for r in data])
                         for key in ('cpu_core_pct', 'working_mib', 'private_mib')}
        result[phase]['foreground_samples'] = sum(int(r['foreground']) for r in data)
        result[phase]['minimized_samples'] = sum(int(r['minimized']) for r in data)
        result[phase]['private_delta_mib'] = round(float(data[-1]['private_mib']) - float(data[0]['private_mib']), 2)
    return result


def frames(out, hz):
    chains = defaultdict(list)
    for r in rows(out / 'frames.csv'):
        if r['DisplayLatency'] in ('NA', '', '0'):
            continue
        timestamp = float(r['CPUStartQPC']) + float(r['DisplayLatency'])
        chains[r['SwapChainAddress']].append(timestamp)
    if not chains:
        return None
    times = sorted(max(chains.values(), key=len))
    result = {}
    for action in rows(out / 'actions.csv'):
        if not action['phase'].startswith('scroll'):
            continue
        start, end = (1000 * float(action[key]) for key in ('start_s', 'end_s'))
        shown = [t for t in times if start <= t < end]
        intervals = [b - a for a, b in zip(shown, shown[1:])]
        result[action['phase']] = dict(displayed=len(shown), fps=round(len(shown) * 1000 / (end - start), 2),
            interval_ms=stats(intervals), over_pct={str(round(limit, 3)): round(100 * sum(t > limit for t in intervals) / len(intervals), 2)
            for limit in (1000 / hz, 33, 50, 100)} if intervals else None)
    return result


def report(out, hz):
    result = {'resources': resources(out / 'resources.csv')}
    if (out / 'service.csv').exists():
        result['service'] = resources(out / 'service.csv')
    if (out / 'frames.csv').exists() and (out / 'actions.csv').exists():
        result['display'] = frames(out, hz)
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('run', type=Path)
    parser.add_argument('--hz', type=float, required=True)
    args = parser.parse_args()
    data = json.dumps(report(args.run, args.hz), indent=2)
    (args.run / 'summary.json').write_text(data, encoding='utf8')
    print(data)
