"""Compare wrapping mixed sums and ordered binary32 sums, including tails."""
import ctypes as ct
from pathlib import Path
import random
import struct
import sys

root = Path(sys.argv[1])
libs = [ct.CDLL(str(root / (mode + ".so"))) for mode in ("tier1", "release", "plain")]
for lib in libs:
    lib.packed_probe.argtypes = [ct.c_int64]
    lib.packed_probe.restype = ct.c_int64
    assert lib.packed_probe(-123) == 100000
    assert lib.packed_probe(-122) == 0
    lib.ordered_sum.argtypes = [ct.c_void_p, ct.c_int64, ct.c_int64]
    lib.mixed_sum.argtypes = [ct.c_void_p, ct.c_void_p, ct.c_int64]
    lib.mixed_sum.restype = lib.ordered_sum.restype = ct.c_int64

rng = random.Random(1711)
a = [rng.randrange(-2**31, 2**31) for _ in range(1024)]
b = [rng.randrange(-2**63, 2**63) for _ in range(1024)]
values = [1e20, -1e20, 1.0, 2.0, -2.0, -0.0, -1.0, 0.5] * 128
def data(fmt, items):
    return ct.create_string_buffer(b'!' + struct.pack('=' + fmt * len(items), *items))

x, y, p = data('i', a), data('q', b), data('f', values)
expected = 0
fp = -0.0
for n in range(1025):
    if n:
        expected = ct.c_int64(expected + a[n-1] + b[n-1]).value
        fp = ct.c_float(fp + ct.c_float(values[n-1]).value).value
    bits, = struct.unpack('=I', struct.pack('=f', fp))
    for lib in libs:
        assert lib.mixed_sum(ct.addressof(x)+1, ct.addressof(y)+1, n) == expected, (lib, n)
        assert lib.ordered_sum(ct.addressof(p)+1, n, 0x80000000) == bits, (lib, n)
print('Packed record and 1025 mixed and ordered lengths passed in three modes')
