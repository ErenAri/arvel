"""Run after building the six DoubleFast libraries and counters.so in work."""
import csv
import sys
from pathlib import Path
from random import Random

from counters import EVENTS, compression

if __name__ == '__main__':
    work = Path(sys.argv[1]).resolve()
    seed = 1401
    rows = []
    try:
        compression(work, work / 'blocks', Random(seed), rows, seed,
                    ('Stock', 'C', 'Cpp', 'Rust', 'Zig', 'Arvel'),
                    EVENTS + ('cache_references', 'cache_misses'))
    finally:
        with Path(sys.argv[2]).open('w', newline='') as f:
            writer = csv.writer(f, lineterminator='\n')
            writer.writerow('seed,workload,event,round,position,language,calls,value'.split(','))
            writer.writerows(rows)
