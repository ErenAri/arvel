"""Compare identical bytes through one shared span and two separately supplied spans."""
import argparse
import csv
import ctypes as ct
from pathlib import Path
import random
import struct
from statistics import median
import time


def compare(lib, data, output):
    total = lib.sum_i32
    total.argtypes = [ct.c_void_p, ct.c_int64]
    total.restype = ct.c_int64
    for n in (*range(66), 255, 256, 257):
        values = ([-2147483648, 2147483647, 0, -7, 15] * 52)[:n]
        buf = ct.create_string_buffer(b'!' + struct.pack(f'={n}i', *values))
        if total(ct.addressof(buf) + 1, n) != sum(values):
            raise ValueError(('sum_i32', n))
    rng = random.Random(741)
    fused, separate = lib.count_separators, lib.count_separate
    fused.argtypes = [ct.c_void_p, ct.c_int64]
    separate.argtypes = [ct.c_void_p, ct.c_void_p, ct.c_int64]
    fused.restype = separate.restype = ct.c_int64
    if fused(None, 0) != 0 or separate(b',,', b'\n,', 2) != 3:
        raise ValueError('empty or distinct slices failed')
    for n in (*range(130), 255, 256, 257, 4095, 4096, 4097):
        raw = rng.randbytes(n)
        buf = ct.create_string_buffer(b'!' + raw)
        p = ct.addressof(buf) + 1
        expected = raw.count(b',') + raw.count(b'\n')
        if fused(p,n) != expected or separate(p,p,n) != expected:
            raise ValueError(n)
    expected = data.count(b',') + data.count(b'\n')
    options = [(fused, (data, len(data))), (separate, (data, data, len(data)))]
    rows = []
    for r in range(64):
        rng.shuffle(options)
        for pos, (fn, args) in enumerate(options):
            start = time.perf_counter_ns()
            result = fn(*args)
            elapsed = time.perf_counter_ns() - start
            if result != expected:
                raise ValueError(fn.__name__)
            if r:
                rows.append((r, pos, fn.__name__, len(data), result, elapsed))
    with output.open('x', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow(('round','position','name','bytes','result','elapsed_ns'))
        writer.writerows(rows)
    for fn, _ in options:
        print(fn.__name__, median(row[-1] for row in rows if row[2] == fn.__name__)/1e6, 'ms')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('library', type=Path)
    parser.add_argument('input', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    compare(ct.CDLL(str(args.library.resolve())), args.input.read_bytes(), args.output)
