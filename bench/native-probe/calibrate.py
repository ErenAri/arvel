"""Recompute the calibration CSV from gh run download directories."""
import csv
from pathlib import Path
import sys
from gate import summarize

writer = csv.writer(sys.stdout, lineterminator='\n')
writer.writerow(('run', 'vendor', 'model', 'series', 'release_ns', 'clang_ns'))
for arg in sys.argv[1:]:
    run = Path(arg)
    for folder in sorted(run.glob('probe-*')):
        info = (folder / 'host.txt').read_text().splitlines()
        vendor, model = (next(line.split(':', 1)[1].strip() for line in info
                              if line.startswith(key)) for key in ('Vendor ID:', 'Model name:'))
        with (folder / 'timings.csv').open() as f:
            medians = {(s, n): m for s, n, m, _, _ in summarize(csv.DictReader(f))}
        for s in range(1, 4):
            writer.writerow((run.name, vendor, model, s, medians[s,'release'], medians[s,'Clang']))
