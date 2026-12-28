"""Optional per-thread Linux counters. Requires access to user-mode perf events."""
import argparse
import csv
import ctypes as ct
import os
from pathlib import Path
import random
from statistics import median

from replay import capture
from run import Engines, I, N, P

EVENTS = ('cycles', 'instructions', 'branches', 'branch_misses')


def run(work, model, output, seed):
    traces, keepalive = capture(work, model, Engines(work))
    libs = {name: ct.CDLL(str(work / (name + '.so'))) for name in ('Control', 'Arvel')}
    counter = ct.CDLL(str(work / 'counters.so')).count_replay
    counter.argtypes = [P, P, N, ct.c_uint, ct.POINTER(ct.c_uint64)]
    counter.restype = ct.c_int
    rng = random.Random(seed)
    rows = []
    for op, data in traces.items():
        samples = ((I * 4) * len(data))(*data)
        for event, label in enumerate(EVENTS):
            results = {name: [] for name in libs}
            for r in range(22):
                order = list(libs)
                rng.shuffle(order)
                for pos, name in enumerate(order):
                    value = ct.c_uint64()
                    err = counter(getattr(libs[name], 'engine_' + op), samples,
                                  len(data), event, ct.byref(value))
                    if err:
                        raise OSError(err, f'{label} unavailable or invalid replay, {os.strerror(err)}')
                    if r:
                        results[name].append(value.value / len(data))
                        rows.append((seed, op, label, r, pos, name, len(data), value.value))
            print(op, label, {k: round(median(v), 4) for k, v in results.items()})
    with output.open('x', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(('seed', 'operation', 'event', 'round', 'position', 'variant', 'calls', 'count'))
        writer.writerows(rows)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('model', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--seed', type=int, required=True)
    args = parser.parse_args()
    run(args.work.resolve(), args.model, args.output, args.seed)
