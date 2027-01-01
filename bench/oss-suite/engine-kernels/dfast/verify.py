"""Differential validation of raw compressed bytes and stock decompression."""
import argparse
import ctypes as ct
import random
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from run import NAMES, source_data, zstd


def cases(work):
    rng = random.Random(1717)
    for n in [0, 1, 7, 8, 9, 15, 31, 32, 63, 64, 65, 255, 256, 257, 4095,
              16383, 16384, 16385, 65535, 65536, 65537, 131071, 131072, 131073,
              262143, 262144, 262145, 2097151, 2097152, 2097153]:
        yield f'period7-{n}', (b'abacaba' * (n//7+1))[:n]
    yield 'incompressible', rng.randbytes(400000)
    yield 'long-literal', rng.randbytes(70000) + b'x'*50000
    yield 'long-match', b'abc'*43000
    yield 'window-slide', (rng.randbytes(99991)*25 + rng.randbytes(32000))*2
    for i in range(30):
        raw = bytearray()
        for _ in range(rng.randrange(8, 64)):
            if len(raw) > 4096 and rng.randrange(3):
                start = rng.randrange(len(raw)-4096)
                raw.extend(raw[start:start+rng.randrange(4, 4097)])
            else:
                raw.extend(rng.randbytes(rng.randrange(1, 3072)))
        yield f'mixed-{i}', bytes(raw)
    for size in (15, 16, 17, 18, 24, 31, 32, 33):
        yield f'literal-boundary-{size}', bytes(range(size)) * 4096
    yield 'redis', source_data(work)


def verify(work, folder, names=NAMES):
    libs = {name: zstd(folder / (name + '.so')) for name in names}
    stock = libs['Stock']
    for name in names[1:]:
        libs[name].df_calls.restype = libs[name].df_bytes.restype = ct.c_uint64
    tested = active = blocks = 0
    for label, raw in cases(work):
        cap = stock.ZSTD_compressBound(len(raw))
        buf, plain = ct.create_string_buffer(cap), ct.create_string_buffer(len(raw))
        for level in (2, 3, 4):
            tested += 1
            counts = set()
            for name, lib in libs.items():
                if name != 'Stock':
                    before = lib.df_calls(), lib.df_bytes()
                size = lib.ZSTD_compress(buf, cap, raw, len(raw), level)
                if size > cap:
                    raise ValueError((name, label, level, 'compression error'))
                if name == 'Stock':
                    reference = buf.raw[:size]
                else:
                    counts.add((lib.df_calls()-before[0], lib.df_bytes()-before[1]))
                    if reference != buf.raw[:size]:
                        raise ValueError((name, label, level, 'compressed bytes differ'))
                if stock.ZSTD_decompress(plain, len(raw), buf, size) != len(raw) or plain.raw != raw:
                    raise ValueError((name, label, level, 'round trip failed'))
            if len(counts) != 1:
                raise ValueError((label, level, 'block coverage differs', counts))
            calls, total = counts.pop()
            if label == 'redis' and level == 3 and (calls, total) != (40, len(raw)):
                raise ValueError((label, level, 'missing DoubleFast calls', calls, total))
            active += int(calls > 0)
            blocks += calls
    print(f'{tested} input/level pairs passed, {active} used DoubleFast, {blocks} blocks per replacement')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('folder', type=Path)
    args = parser.parse_args()
    verify(args.work.resolve(), args.folder.resolve())
