"""Run the four real engines in a fresh, single-threaded Linux process."""
import argparse
import csv
import ctypes as ct
import hashlib
import importlib.util
import os
import random
import statistics
import subprocess
import tempfile
import time
from contextlib import ExitStack, closing, contextmanager
from pathlib import Path

import numpy as np

NAMES = ('Stock', 'C', 'Cpp', 'Rust', 'Zig', 'Arvel')
P = ct.c_void_p
I = ct.c_int64
N = ct.c_size_t


class Engines:
    def __init__(self, work):
        self.work = work
        # Load before either wheel so their PLT relocations resolve here.
        self.bridge = ct.CDLL(str(work / 'bridge.so'), mode=ct.RTLD_GLOBAL)
        self.bridge.select_kernels.argtypes = [P] * 5
        self.bridge.select_kernels.restype = None
        for counter in (self.bridge.kernel_calls, self.bridge.kernel_skips):
            counter.restype = ct.c_uint64
        self.duck = ct.CDLL(importlib.util.find_spec('_duckdb').origin)
        folder = Path(importlib.util.find_spec('llama_cpp').origin).parent
        self.ggml = ct.CDLL(str(folder / 'lib/libggml-cpu.so'))
        self.orig_dot = self.ggml.ggml_vec_dot_f32
        self.orig_dot.argtypes = [ct.c_int, P, N, P, N, P, N, ct.c_int]
        self.orig_dot.restype = None
        self.orig_find = self.duck._ZN6duckdb12FindStrInStrEPKhmS1_m
        self.libs = {}
        for name in NAMES[1:]:
            lib = ct.CDLL(str(work / (name + '.so')))
            self.libs[name] = lib
            for fn, arity in [(lib.engine_bits, 2), (lib.engine_prefix, 3),
                              (lib.engine_dot, 3), (lib.engine_find, 4)]:
                fn.argtypes = [I] * arity
                fn.restype = I
        self.choose('Stock')

    def choose(self, name):
        lib = self.libs.get(name)
        funcs = (lib.engine_dot, lib.engine_prefix, lib.engine_find) if lib else (None,)*3
        self.bridge.select_kernels(*funcs, self.orig_dot, self.orig_find)

    def check(self):
        rng = np.random.default_rng(513)
        for n in [*range(130), 172, 255, 256, 257, 511, 512, 513, 1023, 1024, 1025, 4097]:
            raw = rng.bytes(n)
            left = ct.create_string_buffer(b'x' + raw)
            x = ct.addressof(left) + 1
            bits = int.from_bytes(raw, 'little').bit_count()
            for pos in {0, n//2, max(0,n-1), n, *(i for i in (7,8,31,32,63,64) if i < n)}:
                other = bytearray(raw)
                if pos < n:
                    other[pos] ^= 1
                right = ct.create_string_buffer(bytes(other))
                for name, lib in self.libs.items():
                    if lib.engine_bits(x,n) != bits or lib.engine_prefix(x,ct.addressof(right),n) != pos:
                        raise ValueError((name, 'bits/prefix', n, pos))
            for key in [b'', raw[:1], raw[-4:], raw[-7:], raw[-8:], raw[n//2:][:33], b'xxx', raw+b'x']:
                buf = ct.create_string_buffer(key)
                for name, lib in self.libs.items():
                    if lib.engine_find(x,n,ct.addressof(buf),len(key)) != raw.find(key):
                        raise ValueError((name, 'find', n, key))
            if n and n % 4 == 0:
                a, b = rng.standard_normal((2,n), dtype='f')
                bits = ct.c_uint32()
                self.orig_dot(n,ct.byref(bits),0,a.ctypes.data,0,b.ctypes.data,0,1)
                for name, lib in self.libs.items():
                    if lib.engine_dot(a.ctypes.data,b.ctypes.data,n) != bits.value:
                        raise ValueError((name, 'dot', n))
        # Force false positives in the interior-byte filter and a real hit
        # in the overlapping final vector, including binary needles.
        for key in (b'aba', b'abca', b'abcd ', b'aaaabaaa', b'a\x00a', b'\x00'*9):
            for offset in (0, 1, 30, 31, 32, 33, 63, 64, 65, 127):
                bad = key[:-1] + bytes([key[-1] ^ 1])
                raw = (bad*128)[:offset] + key
                left = ct.create_string_buffer(raw)
                right = ct.create_string_buffer(key)
                for name, lib in self.libs.items():
                    if lib.engine_find(ct.addressof(left), len(raw), ct.addressof(right), len(key)) != raw.find(key):
                        raise ValueError((name, 'interior filter', key, offset))
        print('PASS kernel comparisons', flush=True)


def source_data(work):
    # Restrict inputs to pristine translation units, excluding generated files.
    paths = sorted((work/'redis72/src').glob('*.c'))
    paths = [p for p in paths if p.name != 'bitops.c']
    return b'\n'.join(p.read_bytes() for p in paths)


@contextmanager
def redis_client(work, name):
    import redis
    with tempfile.TemporaryDirectory() as tmp:
        sock = Path(tmp)/'r.sock'
        stock = name == 'Stock'
        binary = work / ('stock-redis' if stock else 'hook-redis')
        library = work / ('Arvel.so' if name == 'Loop' else name+'.so')
        env = dict(os.environ, BENCH_KERNEL=str(library))
        env.pop('BENCH_LOOP', None)
        if name == 'Loop':
            env['BENCH_LOOP'] = '1'
        with subprocess.Popen([binary, '--port', '0', '--unixsocket', sock,
                               '--unixsocketperm', '700', '--save', '', '--appendonly', 'no'],
                              cwd=tmp, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                              env=env) as proc:
            try:
                for _ in range(500):
                    if proc.poll() is not None:
                        raise RuntimeError(proc.stderr.read().decode())
                    if sock.exists():
                        break
                    time.sleep(.01)
                else:
                    raise TimeoutError(name)
                with redis.Redis(unix_socket_path=str(sock), protocol=2, socket_timeout=5) as client:
                    yield client
            finally:
                proc.terminate()
                _, error = proc.communicate(timeout=10)
            symbol = 'engine_bits_loop' if name == 'Loop' else 'engine_bits'
            if not stock and f'redisPopcount: {library} {symbol}\n'.encode() not in error:
                raise RuntimeError(f'{name}: Redis did not invoke the kernel')


def zstd(path):
    z = ct.CDLL(str(path))
    z.ZSTD_compressBound.argtypes = [N]
    z.ZSTD_compressBound.restype = N
    z.ZSTD_compress.argtypes = [P,N,P,N,ct.c_int]
    z.ZSTD_compress.restype = N
    z.ZSTD_decompress.argtypes = [P,N,P,N]
    z.ZSTD_decompress.restype = N
    return z


def run(work, model_path, rounds, log, seed, needle='return ', double_fast=None):
    engines = Engines(work)
    engines.check()
    import duckdb
    import llama_cpp
    raw = source_data(work)
    print('source bytes', len(raw), hashlib.sha256(raw).hexdigest())
    rows = []
    print('median us'.ljust(16), *(f'{name:>11}' for name in NAMES))

    def measure(label, operation, validate, reps=1, command_count=None, block_count=None):
        samples = {name: [] for name in NAMES}
        rng = random.Random(seed)
        for r in range(rounds+1):
            order = list(NAMES)
            if r:
                rng.shuffle(order)
            for position, name in enumerate(order):
                engines.choose(name)
                if command_count:
                    before = command_count(name)
                if block_count:
                    old_calls, old_bytes = block_count(name)
                cpu = time.process_time_ns()
                start = time.perf_counter_ns()
                for _ in range(reps):
                    result = operation(name)
                elapsed = time.perf_counter_ns() - start
                cpu = time.process_time_ns() - cpu
                checked = validate(result)
                if r == 0 and name == 'Stock':
                    ref = checked
                if checked != ref:
                    raise ValueError(f'{label}: output mismatch in {name}')
                hits = engines.bridge.kernel_calls()
                skipped = engines.bridge.kernel_skips()
                if block_count:
                    new_calls, new_bytes = block_count(name)
                    hits = new_calls - old_calls
                    if name != 'Stock' and (new_bytes - old_bytes != len(raw) * reps
                                            or hits != ((len(raw) + 131071) // 131072) * reps):
                        raise ValueError((name, 'incomplete DoubleFast coverage', hits, new_bytes - old_bytes))
                if command_count:
                    # One full-key BITCOUNT enters redisPopcount once. The
                    # server independently logs the selected function on entry.
                    after = command_count(name)
                    hits = after['calls'] - before['calls']
                    cpu = ''  # the work is in the separate server process
                    server_us = after['usec'] - before['usec']
                    if hits != reps:
                        raise ValueError(f'{name}: unexpected BITCOUNT count')
                else:
                    server_us = ''
                if name != 'Stock' and (not hits or skipped):
                    raise ValueError((label, name, hits, skipped))
                if r:
                    samples[name].append(elapsed/reps/1000)
                    rows.append((label,r,position,name,elapsed,reps,hits,skipped,cpu,server_us))
        print(label.ljust(16), *(f'{statistics.median(v):11.3f}' for v in samples.values()), flush=True)
        engines.choose('Stock')

    with closing(llama_cpp.Llama(model_path=str(model_path), n_ctx=256, n_threads=1,
                                 n_threads_batch=1, logits_all=True, verbose=False)) as model:
        tokens = model.tokenize(b'Once upon a time, there was a very small bird. '*20)[:128]

        def infer(_):
            model.reset()
            model.eval(tokens)
            return model.scores[:len(tokens)]

        measure('llama.cpp', infer, lambda a: a.tobytes())

    with duckdb.connect(config={'threads': 1}) as db:
        db.execute('CREATE TABLE files(pos INTEGER, code VARCHAR)')
        pieces = [raw[i:i+1024].decode('utf8', 'replace') for i in range(0,len(raw),1024)]
        db.executemany('INSERT INTO files VALUES (?,?)', list(enumerate(pieces)))
        expect = [(piece.find(needle)+1,) for piece in pieces]
        query = 'SELECT instr(code, ?) FROM files ORDER BY pos'

        def search(_):
            return db.execute(query, [needle]).fetchall()

        if search('Stock') != expect:
            raise ValueError('DuckDB reference disagrees with Python')
        measure('DuckDB', search, lambda result: result)

    if double_fast:
        codecs = {name: zstd(double_fast / (name + '.so')) for name in NAMES}
        stock = codecs['Stock']
        for name in NAMES[1:]:
            codecs[name].df_calls.restype = codecs[name].df_bytes.restype = ct.c_uint64
    else:
        stock = zstd(work/'stock-zstd.so')
        hooked = zstd(work/'hook-zstd.so')
        codecs = {name: stock if name == 'Stock' else hooked for name in NAMES}

    def coverage(name):
        if name == 'Stock':
            return 0, 0
        return codecs[name].df_calls(), codecs[name].df_bytes()
    cap = stock.ZSTD_compressBound(len(raw))
    packed = ct.create_string_buffer(cap)
    plain = ct.create_string_buffer(len(raw))

    def compress(name):
        z = codecs[name]
        return z.ZSTD_compress(packed,cap,raw,len(raw),3)

    def verify(n):
        if n > cap or stock.ZSTD_decompress(plain,len(raw),packed,n) != len(raw) or plain.raw != raw:
            raise ValueError('Zstandard round trip')
        return packed.raw[:n]

    measure('Zstandard', compress, verify, block_count=coverage if double_fast else None)

    with ExitStack() as stack:
        clients = {name:stack.enter_context(redis_client(work,name)) for name in NAMES}
        expected = int.from_bytes(raw,'little').bit_count()
        for name, client in clients.items():
            client.set('data', raw)
            if client.bitcount('data') != expected or client.bitcount('data',1,65) != int.from_bytes(raw[1:66],'little').bit_count():
                raise ValueError(f'{name}: Redis BITCOUNT')
        def command_count(name):
            return clients[name].info('commandstats')['cmdstat_bitcount']
        measure('Redis', lambda name: clients[name].bitcount('data'), int, 5, command_count)

    with log.open('x',newline='') as f:
        writer = csv.writer(f,lineterminator='\n')
        writer.writerow(['batch','round','position','language','elapsed_ns','reps','calls','fallbacks',
                         'process_cpu_ns','redis_command_us'])
        writer.writerows(rows)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('model', type=Path)
    parser.add_argument('csv', type=Path)
    parser.add_argument('--rounds',type=int,default=21)
    parser.add_argument('--seed',type=int,default=111)
    parser.add_argument('--double-fast', type=Path, help='full block libraries built by dfast/build_blocks.py')
    parser.add_argument('--loop-control', '--with-control', action='store_true',
                        help='include Control.so alongside the peers, e.g. a --no-loop-scans build')
    parser.add_argument('--long-key', action='store_true',
                        help='exercise first-mismatch verification on a longer DuckDB search')
    parser.add_argument('--compare-previous', action='store_true',
                        help='diagnostic mode comparing stock, before.so and Arvel.so only')
    args = parser.parse_args()
    if args.double_fast and (args.loop_control or args.compare_previous):
        parser.error('--double-fast requires the standard five replacement libraries')
    if args.loop_control:
        if args.compare_previous:
            parser.error('select one control group')
        NAMES = (*NAMES[:-1], 'Control', 'Arvel')
    if args.compare_previous:
        NAMES = ('Stock', 'before', 'Arvel')
    if args.rounds <= 0 or args.csv.exists():
        parser.error('use positive rounds and a new log path')
    needle = 'Redistribution and use in source and binary forms' if args.long_key else 'return '
    run(args.work.resolve(), args.model, args.rounds, args.csv, args.seed, needle, args.double_fast)
