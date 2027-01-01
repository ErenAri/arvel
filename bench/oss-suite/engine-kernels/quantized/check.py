"""Validate the ggml row ABI and time single-token decode in a fresh process."""
import ctypes as c
import random
import struct
import sys
import time
from pathlib import Path

work = Path(sys.argv[1]).resolve()
hook = c.CDLL(str(work / 'hook.so'), mode=c.RTLD_GLOBAL)
import llama_cpp as llama  # load after hook for ELF interposition

cpu = c.CDLL(str(Path(llama.__file__).parent / 'lib/libggml-cpu.so'))
cpu.ggml_cpu_init()  # populate ggml FP16 lookup tables before calling the row function
native = cpu.ggml_vec_dot_q4_0_q8_0
native.argtypes = [c.c_int, c.c_void_p, c.c_size_t, c.c_void_p, c.c_size_t,
                   c.c_void_p, c.c_size_t, c.c_int]
native.restype = None
candidate = c.CDLL(str(work / 'Arvel.so')).qdot
candidate.argtypes = [c.c_void_p, c.c_void_p, c.c_int64]
candidate.restype = c.c_uint32
for symbol, fn in [('native_dot', native), ('arvel_dot', candidate)]:
    c.c_void_p.in_dll(hook, symbol).value = c.cast(fn, c.c_void_p).value
enabled = c.c_int.in_dll(hook, 'enabled')
calls = c.c_uint64.in_dll(hook, 'calls')
rng = random.Random(1401)
for n in (0, -32, 31, 33):
    if candidate(None, None, n):
        raise ValueError(n)
for blocks in range(1, 65):
    for offset in range(4):
        x = bytearray(offset)
        y = bytearray(3 - offset)
        for _ in range(blocks):
            x.extend(struct.pack('<e', rng.uniform(-2, 2)) + rng.randbytes(16))
            y.extend(struct.pack('<e', rng.random()) + bytes(rng.randrange(255) - 127 & 255 for _ in range(32)))
        px = c.addressof(c.c_char.from_buffer(x)) + offset
        py = c.addressof(c.c_char.from_buffer(y)) + 3 - offset
        ref = c.c_uint32()
        native(32 * blocks, c.byref(ref), 0, px, 0, py, 0, 1)
        if candidate(px, py, blocks * 32) != ref.value:
            raise ValueError((blocks, offset))
print('256 row comparisons passed', file=sys.stderr)
default = llama.llama_cpp.llama_model_default_params


def unpacked():
    p = default()
    p.use_extra_bufts = False
    return p


def model():
    return llama.Llama(model_path=sys.argv[2], n_ctx=128, n_threads=1,
                       n_threads_batch=1, logits_all=True, verbose=False)


packed = model()
llama.llama_cpp.llama_model_default_params = unpacked
try:
    plain = model()
finally:
    llama.llama_cpp.llama_model_default_params = default
tokens = [1] + [rng.randrange(3, 2000) for _ in range(31)]
refs = {}
print('round,position,mode,calls,ns')
for r in range(12):
    order = ['default', 'native', 'arvel']
    if r:
        rng.shuffle(order)
    for pos, mode in enumerate(order):
        m = packed if mode == 'default' else plain
        enabled.value = int(mode == 'arvel')
        calls.value = 0
        m.reset()
        start = time.perf_counter_ns()
        for token in tokens:
            m.eval([token])
        elapsed = time.perf_counter_ns() - start
        key = 'default' if mode == 'default' else 'unpacked'
        result = (calls.value, m.scores[:len(tokens)].tobytes())
        if key == 'unpacked' and not calls.value:
            raise ValueError('no Q4 calls')
        if result != refs.setdefault(key, result):
            raise ValueError((r, mode, calls.value, 'call count or logits mismatch'))
        if r:
            print(r, pos, mode, calls.value, elapsed, sep=',')
