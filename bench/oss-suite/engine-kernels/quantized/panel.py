"""Compare the active 8x8 GEMV against the installed GGML AVX2 implementation."""
import ctypes as c
from pathlib import Path
import random
import struct
import sys
import time

work = Path(sys.argv[1]).resolve()
hook = c.CDLL(str(work / 'panel.so'), mode=c.RTLD_GLOBAL)
import llama_cpp as llama  # import after the interposer

cpu = c.CDLL(str(Path(llama.__file__).parent / 'lib/libggml-cpu.so'))
cpu.ggml_cpu_init()
native = cpu.ggml_gemv_q4_0_8x8_q8_0
native.argtypes = [c.c_int, c.c_void_p, c.c_size_t, c.c_void_p, c.c_void_p, c.c_int, c.c_int]
native.restype = None
candidate = c.CDLL(str(work / 'Arvel.so')).qgemv
candidate.argtypes = [c.c_void_p, c.c_void_p, c.c_int64, c.c_void_p, c.c_int64]
candidate.restype = c.c_int64
for name, fn in [('native_panel', native), ('arvel_panel', candidate)]:
    c.c_void_p.in_dll(hook, name).value = c.cast(fn, c.c_void_p).value
calls = c.c_uint64.in_dll(hook, 'panel_calls')
enabled = c.c_int.in_dll(hook, 'use_panel')
rng = random.Random(1510)
for n, cols in [(0, 8), (31, 8), (32, 7), (32, -8)]:
    if candidate(None, None, n, None, cols):
        raise ValueError((n, cols))
for blocks in range(1, 65):
    for panels in range(1, 5):
        x = bytearray([0])
        y = bytearray(3)
        for _ in range(blocks):
            y.extend(struct.pack('<e', rng.random()) + bytes((rng.randrange(255)-127) & 255 for _ in range(32)))
        for _ in range(panels * blocks):
            x.extend(struct.pack('<8e', *(rng.uniform(-2, 2) for _ in range(8))) + rng.randbytes(128))
        px = c.addressof(c.c_char.from_buffer(x)) + 1
        py = c.addressof(c.c_char.from_buffer(y)) + 3
        cols = 8 * panels
        expected = c.create_string_buffer(4 * cols)
        actual = c.create_string_buffer(b'!' * (4 * cols + 2))
        native(blocks * 32, expected, cols, px, py, 1, cols)
        rc = candidate(px, py, blocks * 32, c.byref(actual, 1), cols)
        if rc != cols or actual.raw != b'!' + expected.raw + b'!\0':
            raise ValueError((blocks, panels, expected.raw[:12], actual.raw[1:13]))
print('256 panel comparisons passed', file=sys.stderr)
model = llama.Llama(model_path=sys.argv[2], n_ctx=128, n_threads=1,
                    n_threads_batch=1, logits_all=True, verbose=False)
tokens = [1] + [rng.randrange(3, 2000) for _ in range(31)]
ref = None
print('round,position,mode,calls,ns')
for r in range(22):
    order = ['native', 'arvel']
    if r:
        rng.shuffle(order)
    for pos, mode in enumerate(order):
        enabled.value = int(mode == 'arvel')
        calls.value = 0
        model.reset()
        start = time.perf_counter_ns()
        for token in tokens:
            model.eval([token])
        elapsed = time.perf_counter_ns() - start
        value = calls.value, model.scores[:len(tokens)].tobytes()
        if ref is None:
            ref = value
        if not calls.value or value != ref:
            raise ValueError((r, mode, calls.value, 'dispatch or logit mismatch'))
        if r:
            print(r, pos, mode, calls.value, elapsed, sep=',')
