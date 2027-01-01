"""Audit and summarize the three controlled cross-language experiments."""
import csv
from pathlib import Path
from statistics import median
import sys

from report import NAMES


def summarize(folder, label, start=701):
    codec = label in ('zstd', 'compress')
    names = (*NAMES, 'Bridge', 'ArvelInline', 'CInline', 'CppInline') if codec else (*NAMES, 'Alternate')
    runs = []
    hashes = set()
    for seed in range(start, start + 3):
        path = folder / f'{label}-{seed}.csv'
        samples, positions = {}, set()
        with path.open(newline='') as f:
            for row in csv.DictReader(f):
                r, pos, k = int(row['round']), int(row['position']), row['name']
                if (r, k) in samples or (r, pos) in positions or pos not in range(len(names)):
                    raise ValueError(f'{path}: duplicate or invalid position')
                positions.add((r, pos))
                if int(row['seed']) != seed or int(row['elapsed_ns']) <= 0:
                    raise ValueError(f'{path}: seed or time')
                if codec:
                    if int(row['bridge_calls']) != (69939 if k == 'Bridge' else 0):
                        raise ValueError(f'{path}: bridge counter')
                    hashes.add(row['compressed_sha256'])
                    samples[r, k] = int(row['elapsed_ns']) / 1e6
                else:
                    count = 797696 if label == 'large' else 56192
                    if (int(row['tokens']) != 16 or int(row['calls']) != (0 if k == 'Stock' else count)
                            or int(row['fallbacks']) != (count if k == 'Stock' else 0)):
                        raise ValueError(f'{path}: missing dot products')
                    hashes.add(row['logits_sha256'])
                    samples[r, k] = int(row['elapsed_ns']) / 16e6
        if set(samples) != {(r,k) for r in range(1,22) for k in names} or len(hashes) != 1:
            raise ValueError(f'{path}: incomplete rounds or output mismatch')
        runs.append(samples)
    medians = [{k: median(run[r,k] for r in range(1,22)) for k in names} for run in runs]
    print(label, 'ms per compression' if codec else 'ms per token')
    for k in names:
        wins = sum(row[k] < min(v for other,v in row.items() if other != k) for row in medians)
        print(f'{k:12} {median(row[k] for row in medians):8.4f}   first {wins}/3')
    comparisons = [('ArvelInline','Arvel'), ('ArvelInline','Bridge'), ('ArvelInline','Stock'),
                   ('ArvelInline','CInline')] if codec else [('Alternate','Arvel'), ('Arvel','Stock')]
    for a, b in comparisons:
        better = sum(run[r,a] < run[r,b] for run in runs for r in range(1,22))
        print(f'{a} faster than {b} in {better}/63 rounds')


if __name__ == '__main__':
    if sys.argv[2:] == ['--scheduling']:
        for workload in ('compress', 'model', 'large'):
            summarize(Path(sys.argv[1]), workload, 941)
    elif len(sys.argv) == 2:
        for workload in ('zstd','model','large'):
            summarize(Path(sys.argv[1]), workload)
    else:
        raise SystemExit('usage: focus_report.py FOLDER [--scheduling]')
