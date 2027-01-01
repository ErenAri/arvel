"""Optional per-thread Linux counters. Requires access to user-mode perf events."""
import argparse
import csv
import ctypes as ct
import os
from pathlib import Path
import random
from statistics import median

from replay import capture
from run import Engines, I, N, P, source_data, zstd

EVENTS = ('cycles', 'instructions', 'branches', 'branch_misses')


def compression(work, folder, rng, rows, seed, names=('Stock', 'Control', 'Arvel'), events=EVENTS):
    raw = source_data(work)
    codecs = {name: zstd(folder / (name + '.so')) for name in names}
    stock = codecs['Stock']
    cap = stock.ZSTD_compressBound(len(raw))
    buf = ct.create_string_buffer(cap)
    size = stock.ZSTD_compress(buf, cap, raw, len(raw), 3)
    if size > cap:
        raise ValueError('stock Zstandard compression failed')
    expected = buf.raw[:size]
    counter = ct.CDLL(str(work / 'counters.so')).count_compression
    counter.argtypes = [P, P, N, P, N, ct.POINTER(N), ct.c_uint, ct.POINTER(ct.c_uint64)]
    counter.restype = ct.c_int
    for name, lib in codecs.items():
        if name != 'Stock':
            lib.df_calls.restype = lib.df_bytes.restype = ct.c_uint64
    for event, label in enumerate(events):
        results = {name: [] for name in codecs}
        for r in range(22):
            order = list(codecs)
            rng.shuffle(order)
            for pos, name in enumerate(order):
                lib = codecs[name]
                if name != 'Stock':
                    calls, total = lib.df_calls(), lib.df_bytes()
                written, value = N(), ct.c_uint64()
                err = counter(lib.ZSTD_compress, buf, cap, raw, len(raw), ct.byref(written),
                              event, ct.byref(value))
                if err:
                    raise OSError(err, f'{label} unavailable', os.strerror(err))
                if written.value != size or buf.raw[:size] != expected:
                    raise ValueError((name, 'frame mismatch'))
                if name != 'Stock' and (lib.df_calls()-calls, lib.df_bytes()-total) != (40, len(raw)):
                    raise ValueError((name, 'incomplete DoubleFast coverage'))
                if r:
                    results[name].append(value.value)
                    rows.append((seed, 'compression', label, r, pos, name, 1, value.value))
        print('compression', label, {k: median(v) for k, v in results.items()})


def run(work, model, output, seed, double_fast=None, *, decode=False):
    traces, keepalive = capture(work, model, Engines(work), decode=decode)
    libs = {name: ct.CDLL(str(work / (name + '.so'))) for name in ('Control', 'Arvel')}
    counter = ct.CDLL(str(work / 'counters.so')).count_replay
    counter.argtypes = [P, P, N, ct.c_uint, ct.POINTER(ct.c_uint64)]
    counter.restype = ct.c_int
    rng = random.Random(seed)
    rows = []
    for op, data in traces.items():
        samples = ((I * 4) * len(data))(*data)
        for event, label in enumerate(EVENTS):
            results = {name: [] for name in libs}
            for r in range(22):
                order = list(libs)
                rng.shuffle(order)
                for pos, name in enumerate(order):
                    value = ct.c_uint64()
                    err = counter(getattr(libs[name], 'engine_' + op), samples,
                                  len(data), event, ct.byref(value))
                    if err:
                        raise OSError(err, f'{label} unavailable or invalid replay, {os.strerror(err)}')
                    if r:
                        results[name].append(value.value / len(data))
                        rows.append((seed, op, label, r, pos, name, len(data), value.value))
            print(op, label, {k: round(median(v), 4) for k, v in results.items()})
    if double_fast:
        compression(work, double_fast, rng, rows, seed)
    with output.open('x', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(('seed', 'operation', 'event', 'round', 'position', 'variant', 'calls', 'count'))
        writer.writerows(rows)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('model', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--seed', type=int, required=True)
    parser.add_argument('--double-fast', type=Path, help='count complete level-3 compressions too')
    parser.add_argument('--decode', action='store_true',
                        help='capture 16 tokens one at a time instead of batched prefill')
    args = parser.parse_args()
    run(args.work.resolve(), args.model, args.output, args.seed, args.double_fast, decode=args.decode)
