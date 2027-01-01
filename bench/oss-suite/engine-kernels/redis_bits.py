"""Paired Redis BITCOUNT trials. Run on one pinned CPU after build.py."""
import argparse
import csv
import ctypes as ct
import random
from contextlib import ExitStack
from pathlib import Path
from statistics import median

from run import NAMES, redis_client, source_data


def check(work):
    rng = random.Random(514)
    data = rng.randbytes(32768 + 32)
    for name in (*NAMES[1:], 'Loop', 'Harley'):
        lib = ct.CDLL(str(work / ('Arvel.so' if name == 'Loop' else name + '.so')))
        bits = lib.engine_bits_loop if name == 'Loop' else lib.engine_bits
        bits.argtypes = [ct.c_void_p, ct.c_int64]
        bits.restype = ct.c_int64
        for n in [0, 1, 7, 8, 31, 32, 511, 512, 513, 2047, 2048, 2049,
                  2559, 2560, 4095, 4096, 4097, 32768]:
            for off in range(32):
                raw = data[off:off+n]
                buf = ct.create_string_buffer(data[:off+n])
                if bits(ct.addressof(buf)+off, n) != int.from_bytes(raw, 'little').bit_count():
                    raise ValueError((name, n, off))


def trial(client, count, expected):
    with client.pipeline(transaction=False) as pipe:
        for _ in range(count):
            pipe.bitcount('data')
        before = client.info('commandstats')['cmdstat_bitcount']
        replies = pipe.execute()
        after = client.info('commandstats')['cmdstat_bitcount']
    if replies != [expected]*count or after['calls'] - before['calls'] != count:
        raise ValueError('BITCOUNT replies or command count mismatch')
    return after['usec'] - before['usec']


def main(work, output, seed, rounds, previous=False):
    check(work)
    raw = source_data(work)
    rng = random.Random(seed)
    names = [*NAMES, 'Loop', 'Harley']
    if previous:
        names.append('Previous')
    rows = []
    with ExitStack() as stack:
        clients = {k: stack.enter_context(redis_client(work, k)) for k in names}
        for size in (2048, 8192, 65536, 1048576, len(raw)):
            data = raw[:size]
            expected = int.from_bytes(data, 'little').bit_count()
            partial = int.from_bytes(data[1:-2], 'little').bit_count()
            count = max(5, min(512, (8 << 20)//size))
            times = {k: [] for k in names}
            for client in clients.values():
                client.set('data', data)
                if client.bitcount('data', 1, size-3) != partial:
                    raise ValueError('BITCOUNT range mismatch')
                trial(client, 3, expected)
            for r in range(rounds):
                rng.shuffle(names)
                for pos, k in enumerate(names):
                    us = trial(clients[k], count, expected)
                    times[k].append(us/count)
                    rows.append((seed, size, r, pos, k, count, us))
            print(size, {k: round(median(v), 3) for k, v in times.items()}, flush=True)
    with output.open('x', newline='') as f:
        writer = csv.writer(f)
        writer.writerow(('seed', 'bytes', 'round', 'order', 'implementation', 'calls', 'total_us'))
        writer.writerows(rows)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--seed', type=int, default=501)
    parser.add_argument('--rounds', type=int, default=21)
    parser.add_argument('--previous', action='store_true',
                        help='also load Previous.so from the work directory for a paired comparison')
    args = parser.parse_args()
    if args.rounds <= 0 or args.output.exists():
        parser.error('use positive rounds and a new log path')
    main(args.work.resolve(), args.output, args.seed, args.rounds, args.previous)
