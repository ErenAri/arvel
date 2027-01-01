"""Validate full comparison logs and print per-language medians in microseconds."""
import argparse
import csv
from collections import defaultdict
from pathlib import Path
from statistics import median

LANGUAGES = ('C', 'Cpp', 'Rust', 'Zig', 'Arvel')


def read_run(path):
    batches = defaultdict(dict)
    with path.open(newline='') as f:
        for row in csv.DictReader(f):
            name = row['language']
            key = int(row['round']), name
            samples = batches[row['batch']]
            ns, reps = int(row['elapsed_ns']), int(row['reps'])
            if key in samples or name not in LANGUAGES or min(ns, reps, key[0]) <= 0:
                raise ValueError(f'{path}: invalid or duplicate sample {row}')
            samples[key] = ns / reps / 1000
    if not batches:
        raise ValueError(f'{path}: empty run')
    count = max(r for samples in batches.values() for r, _ in samples)
    expected = {(r, lang) for r in range(1, count + 1) for lang in LANGUAGES}
    for label, samples in batches.items():
        if samples.keys() != expected:
            raise ValueError(f'{path}: incomplete rounds in {label}')
    return {label: [median(samples[r, lang] for r in range(1, count + 1))
                    for lang in LANGUAGES] for label, samples in batches.items()}


def report(paths):
    runs = [read_run(path) for path in paths]
    if any(run.keys() != runs[0].keys() for run in runs):
        raise ValueError('different workloads across runs')
    print('| Batch | C | C++ | Rust | Zig | Arvel | Arvel first |')
    print('|---|---:|---:|---:|---:|---:|---:|')
    for label in runs[0]:
        rows = [run[label] for run in runs]
        wins = sum(row[-1] < min(row[:-1]) for row in rows)
        cells = ' | '.join(f'{median(column):.3f}' for column in zip(*rows))
        print(f'| {label} | {cells} | {wins}/{len(rows)} |')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('logs', nargs='+', type=Path)
    report(parser.parse_args().logs)
