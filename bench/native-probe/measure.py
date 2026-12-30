"""Warm up and time identical native, unaligned C ABI calls."""
import array
import csv
import ctypes as ct
import os
from pathlib import Path
import random
import statistics
import sys
import time

root = Path(sys.argv[1])
os.sched_setaffinity(0, {min(os.sched_getaffinity(0))})
rng = random.Random(81341)
functions = {}
for name in ("tier1", "plain", "release", "GCC", "Clang", "Cpp", "Rust", "Zig"):
    fn = ct.CDLL(str(root / (name + ".so"))).sum_i32
    fn.argtypes = [ct.c_void_p, ct.c_int64]
    fn.restype = ct.c_int64
    functions[name] = fn

values = array.array("i", (rng.randrange(-2**31, 2**31) for _ in range(262147)))
buf = ct.create_string_buffer(b"!" + values.tobytes())
ptr = ct.addressof(buf) + 1
for n in [*range(70), 1023, 65536, len(values)]:
    expected = sum(values[:n])
    for name, fn in functions.items():
        if fn(ptr, n) != expected:
            raise ValueError((name, n))
del functions["tier1"]
order = list(functions)
with (root / "timings.csv").open("x", newline="") as stream:
    writer = csv.writer(stream)
    writer.writerow(("series", "round", "position", "implementation", "elements", "elapsed_ns"))
    for series in range(1, 4):
        samples = {name: [] for name in order}
        for r in range(-3, 32):
            rng.shuffle(order)
            for pos, name in enumerate(order):
                fn = functions[name]
                start = time.perf_counter_ns()
                result = fn(ptr, n)
                elapsed = time.perf_counter_ns() - start
                if result != expected:
                    raise ValueError((name, result))
                if r > 0:
                    writer.writerow((series, r, pos, name, n, elapsed))
                    samples[name].append(elapsed)
        print("series", series, "median ns", {k: statistics.median(v) for k, v in samples.items()})
