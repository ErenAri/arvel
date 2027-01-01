"""Validate and summarize the prepared BLOB query trials using only Python."""
import csv
import argparse
from pathlib import Path
from statistics import median

PEERS = ('C', 'Cpp', 'Rust', 'Zig')
VARIANTS = ('row', 'batch', 'prepared', 'native', *PEERS)


def read(folder, seed):
    samples = {}
    positions = set()
    with (folder / f'{seed}.csv').open(newline='') as f:
        for row in csv.DictReader(f):
            k, v = row['needle'], row['variant']
            r, order, elapsed, calls, chunks, borrowed = (
                int(row[field]) for field in ('round','order','elapsed_ns','calls','chunks','borrowed'))
            if (int(row['seed']) != seed or v not in VARIANTS or not 1 <= r <= 21
                    or order not in range(len(VARIANTS)) or elapsed <= 0 or chunks != 3
                    or calls != (5049 if v == 'row' else chunks)
                    or borrowed != (chunks if v in ('native', *PEERS) else 0)
                    or (k,r,order) in positions or (k,r,v) in samples):
                raise ValueError(row)
            positions.add((k,r,order))
            samples[k,r,v] = elapsed
    if len(samples) != 8 * 21 * len(VARIANTS) or len({k for k,r,v in samples}) != 8:
        raise ValueError(f'incomplete trial {seed}')
    return samples


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('folder', type=Path, nargs='?', default=Path(__file__).resolve().parent)
    folder = parser.parse_args().folder
    runs = [read(folder, seed) for seed in (731,732,733)]
    if not all(run.keys() == runs[0].keys() for run in runs):
        raise ValueError('different workloads across runs')
    print('Milliseconds per query, then first places per search string and run')
    keys = sorted({k for k,r,v in runs[0]})
    for v in VARIANTS:
        times = [median(t for (k,r,name),t in run.items() if name == v)/1e6 for run in runs]
        wins = 0
        for run in runs:
            for key in keys:
                med = {name: median(run[key,r,name] for r in range(1,22)) for name in VARIANTS}
                wins += med.pop(v) < min(med.values())
        print(v, *(f'{t:.4f}' for t in times), f'{wins}/24')
    for v in ('row', *PEERS):
        wins = sum(t < run[k,r,v] for run in runs for (k,r,name),t in run.items() if name == 'native')
        print(f'native faster than {v} in {wins}/504 paired comparisons')
