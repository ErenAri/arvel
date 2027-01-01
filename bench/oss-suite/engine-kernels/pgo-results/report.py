"""Validate the held-out DuckDB trials and report paired query wins."""
import csv
from pathlib import Path
from statistics import median
import sys

KEYS = ('return ', 'if', 'redis', 'server.', 'typedef', 'unsigned long',
        'aaaaaaaa', 'no_such_identifier_7841')


def report(folder, seed):
    pairs = {(r, key): {} for r in range(1, 22) for key in KEYS}
    with (folder / f'{seed}.csv').open(newline='') as stream:
        for row in csv.DictReader(stream):
            pair = pairs[int(row['round']), row['needle']]
            name = row['variant']
            ns = int(row['elapsed_ns'])
            if (int(row['seed']) != seed or ns <= 0 or name in pair
                    or name not in ('baseline', 'optimized')
                    or any(int(row[k]) != 3 for k in ('calls', 'chunks', 'borrowed'))):
                raise ValueError(row)
            pair[name] = (int(row['order']), ns)
    base, opt = [], []
    for key, pair in pairs.items():
        if {order for order, _ in pair.values()} != {0, 1}:
            raise ValueError((seed, key, pair))
        base.append(pair['baseline'][1])
        opt.append(pair['optimized'][1])
    a, b = median(base), median(opt)
    wins = sum(y < x for x, y in zip(base, opt))
    print(f'{seed}  {a/1e6:.4f} → {b/1e6:.4f} ms  {1-b/a:+.2%} reduction  '
          f'{wins}/{len(pairs)} paired wins')


if __name__ == '__main__':
    root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parent
    for trial in (761, 762, 763):
        report(root, trial)
