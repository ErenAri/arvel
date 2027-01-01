"""Compare the same greedy token selection across five native libraries."""
import argparse
import csv
import ctypes as ct
import hashlib
import os
from pathlib import Path
import platform
import random
import secrets
import socket
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack, contextmanager

import numpy as np
import build

names = ['C', 'Cpp', 'Rust', 'Zig', 'Arvel']
samples = []
i64 = ct.c_int64
ptr = ct.c_void_p


def kernels(work):
    batch = ct.CDLL(str(work / ('driver' + build.ext))).batch
    batch.restype = None
    batch.argtypes = [ptr, ptr, i64, i64, ptr, ct.c_int]
    funcs = {}
    for name in names:
        fn = ct.CDLL(str(work / (name + build.ext))).f32_argmax
        fn.argtypes = [i64, i64]
        fn.restype = i64
        funcs[name] = fn

    def scan(name, data, out, reps=1):
        batch(funcs[name], data.ctypes.data, *data.shape, out.ctypes.data, reps)
    return scan


def verify(scan):
    rng = np.random.default_rng(65)
    for n in [*range(131), 159, 255, 256, 257, 383, 384, 385, 511, 512, 513, 32000, 32001]:
        x = rng.integers(-20, 20, size=17*n+1).astype('f')[1:].reshape(17, n)
        x[0] = -np.inf
        x[1] = -0.
        x[1, 1::2] = 0.
        if n:
            x[2, -1] = np.inf
            x[3, [0, -1]] = np.inf
        if n > 128:
            x[4, [127, 128]] = np.inf
            x[5, 128] = np.inf
            x[6] = -1.
            x[6, 127] = -0.
            x[6, 128] = 0.
        if n > 256:
            x[7, [129, 256]] = np.inf
            x[8, 256] = np.inf
        ref = x.argmax(axis=1) if n else np.full(len(x), -1)
        for name in names:
            result = np.full(len(x), -2, dtype=np.int64)
            scan(name, x, result)
            np.testing.assert_array_equal(result, ref, err_msg=f'{name} width={n}')
    print('PASS differential cases', flush=True)


def measure(label, action, ref, rounds):
    timings = {name: [] for name in names}
    rng = random.Random(311)
    for r in range(rounds + 1):
        order = names.copy()
        rng.shuffle(order)
        for position, name in enumerate(order):
            start = time.perf_counter_ns()
            result, reps = action(name)
            elapsed = time.perf_counter_ns() - start
            np.testing.assert_array_equal(result, ref, err_msg=f'{label} {name}')
            if r:
                timings[name].append(elapsed / reps / 1000)
                samples.append((label, r, position, name, elapsed, reps))
    print(f'{label:20}', *(f'{statistics.median(v):10.3f}' for v in timings.values()), flush=True)


def resident(scan, x, rounds, label):
    out = np.empty(len(x), dtype=np.int64)
    reps = max(1, 64 * 1024**2 // x.nbytes)

    def action(name):
        scan(name, x, out, reps)
        return out, reps
    measure(label, action, x.argmax(axis=1), rounds)


@contextmanager
def cache():
    import redis
    with tempfile.TemporaryDirectory() as tmp:
        path = str(Path(tmp) / 'redis.sock')
        if build.win:
            with socket.socket() as s:
                s.bind(('127.0.0.1', 0))
                port = s.getsockname()[1]
            password = secrets.token_hex(24)
            flags = ['--bind', '127.0.0.1', '--port', str(port), '--requirepass', password]
            connection = dict(host='127.0.0.1', port=port, password=password)
        else:
            flags = ['--port', '0', '--unixsocket', path, '--unixsocketperm', '700']
            connection = dict(unix_socket_path=path)
        with subprocess.Popen([os.getenv('REDIS_SERVER', 'redis-server'), *flags,
                               '--save', '', '--appendonly', 'no'], cwd=tmp,
                              stdout=subprocess.DEVNULL) as server:
            try:
                with redis.Redis(**connection, socket_timeout=3, protocol=2) as client:
                    for _ in range(200):
                        if server.poll() is not None:
                            raise RuntimeError('private Redis exited')
                        try:
                            if client.ping():
                                break
                        except redis.ConnectionError:
                            time.sleep(.01)
                    else:
                        raise TimeoutError('Redis startup')
                    print('Redis', client.info('server')['redis_version'])
                    yield client
            finally:
                server.terminate()


def native_sql(work, x, ref, rounds, engine):
    if engine == 'DuckDB':
        import _duckdb
        library = _duckdb.__file__
    else:
        library = '-l:libsqlite3.so.0'
    driver = engine.lower() + '_driver'
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
        path = Path(tmp) / (driver + '.so')
        subprocess.run(['clang', '-O3', '-Wall', '-Wextra', '-Werror', '-shared', '-fPIC',
                        build.src / (driver + '.c'), library, '-o', path], check=True)
        api = ct.CDLL(str(path))
        api.scores_open.argtypes = [ptr, ptr, ct.c_int, ct.c_int]
        api.scores_open.restype = ptr
        api.scores_run.argtypes = [ptr, ptr, ct.c_int]
        api.scores_run.restype = ct.c_int
        api.scores_close.argtypes = [ptr]
        api.scores_close.restype = None
        handles = {}
        for name in names:
            fn = ct.CDLL(str(work / (name + build.ext))).f32_argmax
            handle = api.scores_open(fn, x.ctypes.data, *x.shape)
            if not handle:
                raise RuntimeError(f'native {engine} setup failed for {name}')
            stack.callback(api.scores_close, handle)
            handles[name] = handle
        out = np.empty(len(x), dtype=np.int64)

        def query(name):
            reps = 64 if engine == 'SQLite' else 8
            status = api.scores_run(handles[name], out.ctypes.data, reps)
            if status:
                raise RuntimeError(f'{name} {engine} query failed with code {status}')
            return out, reps
        measure(engine + ' native UDF', query, ref, rounds)


def pipelines(scan, model, rounds, work, engines):
    import duckdb
    import zstandard as zstd
    from llama_cpp import Llama
    llm = Llama(model_path=str(model), verbose=False, n_ctx=256, n_threads=1,
                n_threads_batch=1, logits_all=True)
    tokens = llm.tokenize(b'Once upon a time, there was a very small bird. ' * 20)[:128]

    def infer():
        llm.reset()
        llm.eval(tokens)
        return np.ascontiguousarray(llm.scores[:len(tokens)], dtype='f')

    x = infer().copy()
    if not np.isfinite(x).all():
        raise ValueError('expected finite logits')
    ref = x.argmax(axis=1)
    print('logits', x.shape, hashlib.sha256(x).hexdigest())
    resident(scan, x, rounds, 'scores only')
    for engine in engines:
        native_sql(work, x, ref, rounds, engine)
    data = x.tobytes()
    out = np.empty(len(x), dtype=np.int64)

    def test(label, fetch):
        def action(name):
            raw = fetch()
            view = np.frombuffer(raw, dtype='f').reshape(x.shape)
            scan(name, view, out)
            return out, 1
        if memoryview(fetch()).tobytes() != data:
            raise ValueError(f'{label} changed scores')
        measure(label, action, ref, rounds)

    test('llama.cpp eval', infer)
    with ExitStack() as stack:
        for label, db in [('SQLite', sqlite3.connect(':memory:')),
                          ('DuckDB', duckdb.connect(config={'threads': 1}))]:
            stack.callback(db.close)
            db.execute('create table scores (id integer primary key, logits blob)')
            db.execute('insert into scores values (1, ?)', [data])
            test(label, lambda: db.execute('select logits from scores where id=1').fetchone()[0])
            db.execute('create table tokens (pos integer primary key, logits blob)')
            db.executemany('insert into tokens values (?, ?)',
                           [(i, row.tobytes()) for i, row in enumerate(x)])

            def callback(name):
                def pick(blob):
                    scan(name, np.frombuffer(blob, dtype='f').reshape(1, -1), out)
                    return int(out[0])
                return pick

            for name in names:
                if label == 'SQLite':
                    db.create_function('pick_' + name, 1, callback(name))
                else:
                    db.create_function('pick_' + name, callback(name), ['BLOB'], 'BIGINT')

            def query(name):
                rows = db.execute(f'select pick_{name}(logits) from tokens order by pos').fetchall()
                return [r[0] for r in rows], 1
            measure(label + ' SQL UDF', query, ref, rounds)
        compressed = zstd.ZstdCompressor(level=3).compress(data)
        dec = zstd.ZstdDecompressor()
        test('Zstd decompress', lambda: dec.decompress(compressed))
        client = stack.enter_context(cache())
        client.set('scores', data)
        test('Redis GET', lambda: client.get('scores'))
        listener = stack.enter_context(socket.socket())
        listener.bind(('127.0.0.1', 0))
        listener.listen()
        tx = stack.enter_context(socket.create_connection(listener.getsockname(), timeout=5))
        rx = stack.enter_context(listener.accept()[0])
        rx.settimeout(5)
        buf = bytearray(len(data))

        def transfer():
            for pos in range(0, len(data), 32768):
                chunk = memoryview(data)[pos:pos+32768]
                tx.sendall(chunk)
                dest = memoryview(buf)[pos:pos+len(chunk)]
                while dest:
                    got = rx.recv_into(dest)
                    if not got:
                        raise EOFError
                    dest = dest[got:]
            return buf
        test(platform.system() + ' TCP', transfer)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--model', type=Path)
    parser.add_argument('--native-sqlite', action='store_true',
                        help='also run prepared SQL with native callbacks on Linux')
    parser.add_argument('--native-duckdb', action='store_true',
                        help='run native DuckDB callbacks with matching duckdb.h on Linux')
    parser.add_argument('--reuse', type=Path, help='existing directory of compiled libraries')
    parser.add_argument('--rounds', type=int, default=11)
    parser.add_argument('--csv', type=Path, help='save individual measurements to a new file')
    args = parser.parse_args()
    engines = [name for name, enabled in [('SQLite', args.native_sqlite),
                                          ('DuckDB', args.native_duckdb)] if enabled]
    if engines and (not args.model or platform.system() != 'Linux'):
        parser.error('native SQL drivers need Linux and --model')
    if args.rounds < 1:
        parser.error('rounds must be positive')
    if args.csv and args.csv.exists():
        parser.error('choose a new CSV filename')
    with tempfile.TemporaryDirectory() as tmp:
        work = (args.reuse or Path(tmp)).resolve()
        if not args.reuse:
            build.build(work)
            # Windows holds DLL files open until the process exits.
            if build.win:
                subprocess.run([sys.executable, '-B', *sys.argv, '--reuse', work], check=True)
                sys.exit(0)
        scan = kernels(work)
        verify(scan)
        print('median us per batch ', *(f'{n:>10}' for n in names))
        for n in [512, 4096, 32000]:
            resident(scan, np.random.default_rng(1).standard_normal((64, n), dtype='f'),
                     args.rounds, f'random 64x{n}')
        if args.model:
            pipelines(scan, args.model, args.rounds, work, engines)
        else:
            print('SKIP application pipelines without --model')
        if args.csv:
            with args.csv.open('x', newline='') as f:
                writer = csv.writer(f, lineterminator='\n')
                writer.writerow(['batch', 'round', 'position', 'language', 'elapsed_ns', 'reps'])
                writer.writerows(samples)
