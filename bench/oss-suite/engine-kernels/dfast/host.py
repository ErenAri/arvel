"""Standalone pinned DoubleFast correctness and single-thread timing probe."""
import csv
import ctypes as ct
import hashlib
import os
from pathlib import Path
import random
from statistics import median
import sys
import time

from build_blocks import SCHEDULES, build, fetch
from verify import verify
from run import NAMES, source_data, zstd


def measure(folder, data, seed, names):
    codecs = {name: zstd(folder / (name + '.so')) for name in names}
    stock = codecs['Stock']
    for name in names[1:]:
        codecs[name].df_calls.restype = codecs[name].df_bytes.restype = ct.c_uint64
    cap = stock.ZSTD_compressBound(len(data))
    buf = ct.create_string_buffer(cap)
    size = stock.ZSTD_compress(buf, cap, data, len(data), 3)
    if size > cap:
        raise ValueError('stock compression failed')
    expected = buf.raw[:size]
    digest = hashlib.sha256(expected).hexdigest()
    samples = {name: [] for name in names}
    rng = random.Random(seed)
    with (folder.parent / f'{seed}.csv').open('x', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(('seed', 'round', 'position', 'name', 'elapsed_ns', 'cpu_ns',
                         'input_bytes', 'compressed_bytes', 'sha256'))
        for r in range(22):
            order = list(names)
            rng.shuffle(order)
            for pos, name in enumerate(order):
                lib = codecs[name]
                if name != 'Stock':
                    calls, covered = lib.df_calls(), lib.df_bytes()
                cpu = time.process_time_ns()
                start = time.perf_counter_ns()
                written = lib.ZSTD_compress(buf, cap, data, len(data), 3)
                elapsed = time.perf_counter_ns() - start
                cpu = time.process_time_ns() - cpu
                if written != size or buf.raw[:size] != expected:
                    raise ValueError((name, 'frame mismatch'))
                if name != 'Stock' and (lib.df_calls()-calls, lib.df_bytes()-covered) != (40, len(data)):
                    raise ValueError((name, 'incomplete DoubleFast coverage'))
                if r:
                    samples[name].append(elapsed)
                    writer.writerow((seed, r, pos, name, elapsed, cpu, len(data), size, digest))
    print(seed, 'median ms', {k: round(median(v)/1e6, 3) for k, v in samples.items()})


if __name__ == '__main__':
    work = Path(sys.argv[1]).resolve()
    work.mkdir(parents=True, exist_ok=True)
    blocks = work / 'blocks'
    fetch(work / 'redis72', 'redis/redis', '7.2.4',
          '0a62b9ae89b4be4e8d40c0035c83a72cb6776f4b62fe53553981a57f0f4ff73d')
    data = source_data(work)
    if hashlib.sha256(data).hexdigest() != 'b2e6a490b1e8fa3581f1c486c1b504d33bd3b2c50053f7645a2a40916c3ec356':
        raise ValueError('unexpected Redis source corpus')
    names = tuple(NAMES) + SCHEDULES
    build(blocks, paired=True)
    verify(work, blocks, names)
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    print('Logical CPU', cpu)
    for run in (2101, 2102, 2103):
        measure(blocks, data, run, names)
