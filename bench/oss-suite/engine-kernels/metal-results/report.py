"""Check replay coverage and summarize per-call medians in nanoseconds."""
import csv
from pathlib import Path
from statistics import median
import sys

NAMES = ('C', 'Cpp', 'Rust', 'Zig', 'Control', 'Arvel')
COUNTS = {'prefix': 69939, 'dot': 40960}


def read(path):
    samples = {}
    positions = set()
    seed = int(path.stem.split('-')[-1])
    with path.open(newline='') as stream:
        for row in csv.DictReader(stream):
            op, name = row['operation'], row['variant']
            r, pos, calls, ns = (int(row[k]) for k in ('round', 'position', 'calls', 'elapsed_ns'))
            key = (op, name, r)
            if (int(row['seed']) != seed or calls != COUNTS[op] or ns <= 0
                    or name not in NAMES or r not in range(1, 22) or pos not in range(len(NAMES))
                    or key in samples or (op, r, pos) in positions):
                raise ValueError((path, row))
            positions.add((op, r, pos))
            samples[key] = ns / calls
    return {op: [median(samples[op, name, r] for r in range(1, 22)) for name in NAMES]
            for op in COUNTS}


if __name__ == '__main__':
    folder = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parent
    runs = [read(folder / f'replay-{seed}.csv') for seed in (911, 912, 913)]
    print('ns/call', *NAMES, 'peer wins', 'control wins')
    for op in COUNTS:
        rows = [run[op] for run in runs]
        print(op, *(f'{median(x):.2f}' for x in zip(*rows)),
              sum(x[-1] < min(x[:4]) for x in rows), sum(x[-1] < x[-2] for x in rows))
