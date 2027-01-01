"""Validate raw samples, report dispersion and screen large slowdowns."""
import csv
import statistics as stats
import sys
from pathlib import Path

NAMES = ('plain', 'release', 'GCC', 'Clang', 'Cpp', 'Rust', 'Zig')


def summarize(rows):
    groups = {}
    for row in rows:
        series, rnd, pos, size, ns = (int(row[k]) for k in
            ('series', 'round', 'position', 'elements', 'elapsed_ns'))
        name = row['implementation']
        if (series not in range(1, 4) or rnd not in range(1, 32) or size != 262147
                or pos not in range(7) or ns <= 0 or name not in NAMES):
            raise ValueError('invalid timing row')
        group = groups.setdefault((series, rnd), {})
        if name in group or any(p == pos for p, _ in group.values()):
            raise ValueError('duplicate implementation or position')
        group[name] = pos, ns
    if len(groups) != 93 or any(len(g) != 7 for g in groups.values()):
        raise ValueError('incomplete timing matrix')
    for series in range(1, 4):
        for name in NAMES:
            samples = [groups[series, rnd][name][1] for rnd in range(1, 32)]
            m = stats.median(samples)
            yield series, name, m, stats.median(abs(x - m) for x in samples), stats.variance(samples)


def ratios(summary):
    medians = {(s, n): m for s, n, m, _, _ in summary}
    return [medians[s, 'release'] / medians[s, 'Clang'] for s in range(1, 4)]


def limit(vendor):
    with Path(__file__).with_name('calibration.csv').open() as f:
        rows = [r for r in csv.DictReader(f) if r['vendor'] == vendor]
    if len({r['run'] for r in rows}) < 2:
        raise ValueError(f'uncalibrated vendor {vendor}')
    # Allow parity with Clang even if the baseline was faster. Require
    # repeated evidence above the worst observed series plus 10% headroom.
    return max(1.0, max(int(r['release_ns']) / int(r['clang_ns']) for r in rows)) * 1.10


def check(values, threshold):
    if sum(v > threshold for v in values) >= 2:
        raise ValueError(f'repeated slowdown {values} above {threshold:.4f}')


if __name__ == '__main__':
    folder = Path(sys.argv[1])
    vendor = next(line.split(':', 1)[1].strip() for line in
                  (folder / 'host.txt').read_text().splitlines() if line.startswith('Vendor ID:'))
    with (folder / 'timings.csv').open() as f:
        rows = list(csv.DictReader(f))
    summary = list(summarize(rows))
    with (folder / 'summary.csv').open('w', newline='') as f:
        writer = csv.writer(f)
        writer.writerow(('series', 'implementation', 'median_ns', 'mad_ns', 'variance_ns2'))
        writer.writerows(summary)
    threshold = limit(vendor)
    actual = ratios(summary)
    print(vendor, 'release / Clang', actual, 'limit', threshold)
    check(actual, threshold)
    # Exercise the regression path on a copy. Never alter the measured CSV.
    for row in rows:
        if row['implementation'] == 'release':
            row['elapsed_ns'] = str(3 * int(row['elapsed_ns']))
    try:
        check(ratios(summarize(rows)), threshold)
    except ValueError as exc:
        if 'repeated slowdown' not in str(exc):
            raise
    else:
        raise AssertionError('seeded 3x slowdown was missed')
