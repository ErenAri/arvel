"""Compare bridged, directly linked and inlined Zstandard prefix code."""
import argparse
import csv
import ctypes as ct
import hashlib
from pathlib import Path
import random
from statistics import median
import time

from run import Engines, NAMES, source_data, zstd


def bench(work, output, rounds, seed):
    engines = Engines(work)
    stock = zstd(work / 'stock-zstd.so')
    hook = zstd(work / 'hook-zstd.so')
    libraries = {'Stock': stock, 'Bridge': hook}
    for name in (*NAMES[1:], 'CInline', 'CppInline', 'ArvelInline'):
        libraries[name] = zstd(work / 'fusion' / (name + '.so'))
    data = source_data(work)
    capacity = stock.ZSTD_compressBound(len(data))
    packed = ct.create_string_buffer(capacity)
    plain = ct.create_string_buffer(len(data))
    names = list(libraries)
    rng = random.Random(seed)
    rows = []
    times = {n: [] for n in names}
    for r in range(rounds + 1):
        if r:
            rng.shuffle(names)
        for pos, name in enumerate(names):
            engines.choose('Arvel' if name == 'Bridge' else 'Stock')
            compress = libraries[name].ZSTD_compress
            cpu = time.process_time_ns()
            start = time.perf_counter_ns()
            size = compress(packed, capacity, data, len(data), 3)
            elapsed = time.perf_counter_ns() - start
            cpu = time.process_time_ns() - cpu
            hits = engines.bridge.kernel_calls()
            if (hits > 0) != (name == 'Bridge'):
                raise ValueError((name, hits))
            if size > capacity or stock.ZSTD_decompress(plain,len(data),packed,size) != len(data):
                raise ValueError((name, size))
            result = packed.raw[:size]
            if not r and name == 'Stock':
                reference = result
                digest = hashlib.sha256(reference).hexdigest()
            if result != reference or plain.raw != data:
                raise ValueError(f'{name}: compressed bytes or round trip differ')
            if r:
                rows.append((seed, r, pos, name, elapsed, cpu, hits, size, digest))
                times[name].append(elapsed / 1e6)
    print({k: round(median(v), 3) for k,v in times.items()})
    with output.open('x', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow(('seed','round','position','name','elapsed_ns','cpu_ns','bridge_calls','bytes','compressed_sha256'))
        writer.writerows(rows)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--rounds', type=int, default=21)
    parser.add_argument('--seed', type=int, default=701)
    args = parser.parse_args()
    if args.rounds <= 0 or args.output.exists():
        parser.error('use positive rounds and a new output path')
    bench(args.work.resolve(), args.output, args.rounds, args.seed)
