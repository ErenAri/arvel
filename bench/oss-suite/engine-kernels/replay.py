"""Untimed engine trace capture followed by paired in-memory replay."""
import argparse
import csv
import ctypes as ct
from collections import Counter
from contextlib import closing
from pathlib import Path
import random
from statistics import median
from time import perf_counter_ns

from run import Engines, I, N, P, source_data, zstd


def capture(work, model_path, engines, *, decode=False):
    import llama_cpp
    records = {'prefix': [], 'dot': []}
    # Intern identical ranges so repeated vectors share storage. Preserve
    # relative cache-line alignment and keep buffers alive through replay.
    buffers = {}

    def copy(ptr, size):
        key = (ptr % 64, ct.string_at(ptr, size))
        if key not in buffers:
            buf = ct.create_string_buffer(size + 63)
            address = ct.addressof(buf)
            aligned = address + (ptr - address) % 64
            ct.memmove(aligned, ptr, size)
            buffers[key] = buf, aligned
        return buffers[key][1]

    reference = ct.CDLL(str(work / 'Control.so'))
    for fn in (reference.engine_prefix, reference.engine_dot):
        fn.argtypes = [I, I, I]
        fn.restype = I
    raw = source_data(work)
    source = ct.create_string_buffer(raw)
    begin = ct.addressof(source)
    errors = []

    @ct.CFUNCTYPE(I, I, I, I)
    def prefix(x, y, n):
        result = reference.engine_prefix(x, y, n)
        if min(x, y) < begin or max(x, y) + n > begin + len(raw):
            errors.append('prefix outside source')
        records['prefix'].append((x, y, n, result))
        return result

    @ct.CFUNCTYPE(I, I, I, I)
    def dot(x, y, n):
        result = reference.engine_dot(x, y, n)
        records['dot'].append((copy(x, n*4), copy(y, n*4), n, result))
        return result

    engines.bridge.select_kernels(dot, prefix, None, engines.orig_dot, engines.orig_find)
    try:
        lib = zstd(work / 'hook-zstd.so')
        out = ct.create_string_buffer(lib.ZSTD_compressBound(len(raw)))
        if lib.ZSTD_compress(out, len(out), source, len(raw), 3) > len(out):
            raise ValueError('Zstandard capture failed')
        # Large batched models can bypass the vector-dot hook entirely.
        # Keep prefill as the default and require explicit decode selection.
        with closing(llama_cpp.Llama(model_path=str(model_path), n_ctx=256, n_threads=1,
                                     n_batch=1 if decode else 256,
                                     n_threads_batch=1, logits_all=True, verbose=False)) as model:
            tokens = model.tokenize(b'Once upon a time, there was a very small bird. '*20)[:128]
            model.reset()
            model.eval(tokens[:16] if decode else tokens)
    finally:
        engines.choose('Stock')
    if errors or not all(records.values()):
        raise ValueError((errors[:1], {k: len(v) for k, v in records.items()}, 'trace cannot be replayed'))
    print('first mismatch before byte 32', sum(r < 32 for _, _, _, r in records['prefix']))
    print('dot sizes', Counter(n for _, _, n, _ in records['dot']))
    return records, (source, buffers)


def run(work, model, output, seed, names):
    engines = Engines(work)
    lib = ct.CDLL(str(work / 'replay.so'))
    lib.replay.argtypes = [P, P, N]
    lib.replay.restype = N
    plugins = {name: ct.CDLL(str(work / (name + '.so'))) for name in names}
    traces, keepalive = capture(work, model, engines)
    rng = random.Random(seed)
    rows = []
    for op, data in traces.items():
        samples = ((I * 4) * len(data))(*data)
        order = list(plugins)
        for r in range(22):
            rng.shuffle(order)
            for position, name in enumerate(order):
                fn = getattr(plugins[name], 'engine_' + op)
                start = perf_counter_ns()
                passed = lib.replay(fn, samples, len(data))
                elapsed = perf_counter_ns() - start
                if passed != len(data):
                    raise ValueError((op, name, passed))
                if r:
                    rows.append((seed, op, r, position, name, len(data), elapsed))
        print(op, len(data), {name: round(median(row[-1] / row[-2] for row in rows
              if row[1] == op and row[4] == name), 2) for name in plugins}, 'ns/call')
    with output.open('x', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(('seed', 'operation', 'round', 'position', 'variant', 'calls', 'elapsed_ns'))
        writer.writerows(rows)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('model', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--seed', type=int, required=True)
    parser.add_argument('--variants', nargs='+', default=['C', 'Cpp', 'Rust', 'Zig', 'Control', 'Arvel'])
    args = parser.parse_args()
    run(args.work.resolve(), args.model, args.output, args.seed, args.variants)
