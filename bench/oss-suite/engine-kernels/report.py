"""Recalculate engine timings from paired runs and validate the instrumentation."""
import argparse
import csv
from collections import defaultdict
from pathlib import Path
from statistics import median

NAMES = ('Stock', 'C', 'Cpp', 'Rust', 'Zig', 'Arvel')
WORKLOADS = ('llama.cpp', 'DuckDB', 'Zstandard', 'Redis')


def read(path, internal, min_rounds=1, names=NAMES, double_fast=False):
    records = defaultdict(dict)
    positions = set()
    with path.open(newline='') as f:
        for row in csv.DictReader(f):
            batch, name = row['batch'], row['language']
            r, pos, calls, skips, reps = (int(row[k]) for k in
                                         ('round','position','calls','fallbacks','reps'))
            if batch not in WORKLOADS or name not in names or r <= 0 or reps <= 0:
                raise ValueError(f'{path}: invalid sample {row}')
            if (r, name) in records[batch] or (batch, r, pos) in positions or pos not in range(len(names)):
                raise ValueError(f'{path}: inconsistent ordering {row}')
            positions.add((batch,r,pos))
            if name != 'Stock' and (calls <= 0 or skips):
                raise ValueError(f'{path}: missing kernel or fallback {row}')
            if batch == 'Redis' and calls != reps:
                raise ValueError(f'{path}: Redis command count mismatch')
            if double_fast and batch == 'Zstandard' and calls != (0 if name == 'Stock' else 40 * reps):
                raise ValueError(f'{path}: expected 40 DoubleFast calls per replacement compression')
            us = int(row['elapsed_ns']) / 1000
            if internal:
                us = (int(row['redis_command_us']) if batch == 'Redis'
                      else int(row['process_cpu_ns']) / 1000)
            if us <= 0:
                raise ValueError(f'{path}: nonpositive timing {row}')
            records[batch][r,name] = us / reps
    if not records:
        raise ValueError(f'{path}: no measurements')
    count = max(r for batch in records.values() for r,_ in batch)
    if count < min_rounds:
        raise ValueError(f'{path}: expected at least {min_rounds} rounds')
    expected = {(r,name) for r in range(1,count+1) for name in names}
    for batch in WORKLOADS:
        if records[batch].keys() != expected:
            raise ValueError(f'{path}: incomplete {batch} rounds')
    return {batch:[median(records[batch][r,name] for r in range(1,count+1))
                   for name in names] for batch in WORKLOADS}


def report(paths, internal, min_rounds=1, control=False, double_fast=False):
    names = (*NAMES[:-1], 'Control', 'Arvel') if control else NAMES
    runs = [read(path, internal, min_rounds, names, double_fast) for path in paths]
    sweep = True
    labels = ['C++' if n == 'Cpp' else n for n in names]
    extra = ['Beats four peers', 'Beats Control'] if control else []
    if double_fast:
        extra = ['Beats four peers', 'Beats stock']
    print('| Engine | ' + ' | '.join(labels + extra + ['Arvel first']) + ' |')
    print('|---|' + '---:|' * (len(names)+len(extra)+1))
    for name in WORKLOADS:
        rows = [run[name] for run in runs]
        wins = sum(row[-1] < min(row[:-1]) for row in rows)
        sweep &= wins == len(rows)
        cells = ' | '.join(f'{median(col):.2f}' for col in zip(*rows))
        if control:
            peers = sum(row[-1] < min(row[1:-2]) for row in rows)
            improved = sum(row[-1] < row[-2] for row in rows)
            cells += f' | {peers}/{len(rows)} | {improved}/{len(rows)}'
        if double_fast:
            peers = sum(row[-1] < min(row[1:-1]) for row in rows)
            stock = sum(row[-1] < row[0] for row in rows)
            cells += f' | {peers}/{len(rows)} | {stock}/{len(rows)}'
        print(f'| {name} | {cells} | {wins}/{len(rows)} |')
    return sweep


def redis_controls(paths):
    """Verify the independent size sweep, including hand-written AVX2 C."""
    required = {*NAMES, 'Loop', 'Harley'}
    names = None
    seeds = set()
    sizes = None
    wins = defaultdict(int)
    for path in paths:
        rows = defaultdict(dict)
        file_seeds = set()
        positions = set()
        with path.open(newline='') as f:
            data = list(csv.DictReader(f))
            present = {row['implementation'] for row in data}
            if names is None:
                names = present
            if present != names or present not in (required, required | {'Previous'}):
                raise ValueError(f'{path}: unexpected set of Redis controls')
            for row in data:
                seed, n, r, pos, calls, us = (int(row[k]) for k in
                    ('seed', 'bytes', 'round', 'order', 'calls', 'total_us'))
                name = row['implementation']
                if (name not in names or min(n, calls, us) <= 0 or r < 0 or
                        pos not in range(len(names)) or (n, r, pos) in positions or
                        (r, name) in rows[n]):
                    raise ValueError(f'{path}: invalid Redis control {row}')
                positions.add((n, r, pos))
                rows[n][r, name] = us / calls
                file_seeds.add(seed)
        if len(file_seeds) != 1 or file_seeds & seeds:
            raise ValueError(f'{path}: expected a distinct seed per run')
        seeds.update(file_seeds)
        if sizes is None:
            sizes = set(rows)
        if set(rows) != sizes or not {2048, 8192, 65536, 1048576} < sizes:
            raise ValueError(f'{path}: inconsistent Redis sizes')
        for n, samples in rows.items():
            rounds = 1 + max(r for r, _ in samples)
            if rounds < 21 or len(samples) != rounds * len(names):
                raise ValueError(f'{path}: incomplete Redis comparison')
            times = {k: median(samples[r, k] for r in range(rounds)) for k in names}
            candidate = times.pop('Arvel')
            wins[n] += candidate < min(times.values())
    for n in sorted(wins):
        print(f'Redis {n} bytes including AVX2 C: {wins[n]}/{len(paths)} first')
    return all(v == len(paths) for v in wins.values())


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('runs', nargs='+',type=Path)
    parser.add_argument('--loop-control', '--with-control', action='store_true',
                        help='validate trials including the additional Control.so build')
    parser.add_argument('--internal', action='store_true',
                        help='use process CPU time, or Redis server command time')
    parser.add_argument('--require-sweep', action='store_true',
                        help='require Arvel to win every run median on both clocks')
    parser.add_argument('--redis-controls', nargs='+', type=Path,
                        help='Redis size sweeps from redis_bits.py, required with --require-sweep')
    parser.add_argument('--double-fast', action='store_true',
                        help='validate full block coverage on the pinned Redis source corpus')
    args = parser.parse_args()
    if args.double_fast and args.loop_control:
        parser.error('select either DoubleFast or loop controls')
    rounds = 21 if args.require_sweep or args.loop_control or args.double_fast else 1
    if args.require_sweep:
        if len({path.read_bytes() for path in args.runs}) < 3 or len(args.redis_controls or []) < 3:
            parser.error('provide at least three distinct runs and three --redis-controls logs')
        wall = report(args.runs, False, rounds, args.loop_control, args.double_fast)
        print('\nProcess CPU or Redis server time\n')
        internal = report(args.runs, True, rounds, args.loop_control, args.double_fast)
        controls = redis_controls(args.redis_controls)
        if not (wall and internal and controls):
            raise SystemExit('Arvel did not win every workload and control')
    else:
        report(args.runs, args.internal, rounds, args.loop_control, args.double_fast)
        if args.redis_controls:
            redis_controls(args.redis_controls)
