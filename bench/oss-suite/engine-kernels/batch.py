"""Measure row dispatch, batching and repeated-key preparation inside DuckDB."""
import argparse
import csv
import ctypes as ct
from pathlib import Path
import random
from statistics import median
import time

import _duckdb

from duck_search import NEEDLES
from run import I, P, source_data


def run(work, output, seed, rounds, pgo=None):
    api = ct.CDLL(str(work / 'scan.so'))
    api.scan_open.argtypes = [P, P, ct.c_size_t]
    api.scan_open.restype = P
    api.scan_run.argtypes = [P, P, P, P, ct.c_char_p, I, P, P]
    api.scan_close.argtypes = [P]
    api.scan_close.restype = None
    variants = {}
    if pgo:
        for name in (('train',) if pgo == 'train' else ('baseline', 'optimized')):
            lib = ct.CDLL(str(work / 'pgo' / (name + '.so')))
            variants[name] = (None, lib.engine_find_batch, lib.engine_find_duck)
    else:
        lib = ct.CDLL(str(work / 'Arvel.so'))
        variants = {'row': (lib.engine_find, None, None), 'batch': (None, lib.engine_find_rows, None),
                    'prepared': (None, lib.engine_find_batch, None),
                    'native': (None, lib.engine_find_batch, lib.engine_find_duck)}
        for language in ('C', 'Cpp', 'Rust', 'Zig'):
            peer = ct.CDLL(str(work / (language + '.so')))
            variants[language] = (peer.engine_find, None, peer.engine_find_duck)
    rng = random.Random(seed)
    rows = []

    def scan(data, keys, timed):
        n = len(data)
        lengths = (I*n)(*(len(x or b'') for x in data))
        strings = (ct.c_char_p*n)(*data)
        handle = api.scan_open(strings, lengths, n)
        if not handle:
            raise RuntimeError('DuckDB setup failed')
        try:
            expected = {k: [-2 if x is None else x.find(k) for x in data] for k in keys}
            out = (I*n)()
            stats = (I*3)()
            for r in range(rounds+1 if timed else 1):
                for k in rng.sample(keys, len(keys)):
                    for pos, name in enumerate(rng.sample(list(variants), len(variants))):
                        one, many, direct = variants[name]
                        start = time.perf_counter_ns()
                        rc = api.scan_run(handle, one, many, direct, k, len(k), out, stats)
                        elapsed = time.perf_counter_ns() - start
                        if rc or list(out) != expected[k]:
                            raise ValueError((name, k, 'wrong byte offsets', rc))
                        calls, chunks, borrowed = stats
                        if direct and None not in data and borrowed != chunks:
                            raise ValueError('missed direct batch')
                        if not chunks or (one is None and calls != chunks) or (
                                one and not borrowed and calls != n):
                            raise ValueError((name, calls, chunks))
                        if r:
                            rows.append((seed, r, k.decode(), pos, name, elapsed, calls, chunks, borrowed))
        finally:
            api.scan_close(handle)

    scan([None, b'', b'a', b'a\0b', 'éa'.encode(), b'xyz'*12, b'a'*64] * 301,
         [b'', b'a', b'\0', b'xyz', b'aaaa', b'a'*65], False)
    scan([b'x'*i for i in range(66)] + [b'\0abc', 'éa'.encode()],
         [b'', b'a', b'\0', b'x'*12, b'x'*13], False)
    if pgo == 'train':
        sources = sorted((work / 'zstd/lib/compress').glob('*.c'))
        raw = b'\n'.join(path.read_bytes() for path in sources)
        keys = [b'ZSTD_', b'size_t', b'match', b'else ', b'const', b'break;', b'offset', b'no_hit_557']
        if not raw or set(keys).intersection(s.encode() for s in NEEDLES):
            raise ValueError('missing training data or overlapping keys')
    else:
        raw = source_data(work)
        keys = [s.encode() for s in NEEDLES]
    scan([raw[i:i+1024] for i in range(0,len(raw),1024)], keys, True)
    with output.open('x', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow(('seed','round','needle','order','variant','elapsed_ns','calls','chunks','borrowed'))
        writer.writerows(rows)
    for name in variants:
        times = [row[5] for row in rows if row[4] == name]
        print(name, round(median(times)/1e6, 4), 'ms', {row[6] for row in rows if row[4] == name}, 'calls')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--seed', type=int, default=721)
    parser.add_argument('--rounds', type=int, default=21)
    parser.add_argument('--pgo', choices=('train','evaluate'))
    args = parser.parse_args()
    if args.rounds < 1 or args.output.exists():
        parser.error('use positive rounds and a new output file')
    run(args.work.resolve(), args.output, args.seed, args.rounds, args.pgo)
