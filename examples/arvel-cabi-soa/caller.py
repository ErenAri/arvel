import ctypes
import math
import sys

def main():
    if len(sys.argv) < 2:
        print("usage: python caller.py <path-to-shared-lib>", file=sys.stderr)
        sys.exit(2)
    lib = ctypes.CDLL(sys.argv[1])
    lib.arvel_soa_weighted_sum.argtypes = [ctypes.c_int64, ctypes.c_double]
    lib.arvel_soa_weighted_sum.restype = ctypes.c_double
    lib.arvel_soa_checksum.argtypes = [ctypes.c_int64]
    lib.arvel_soa_checksum.restype = ctypes.c_int64

    n = 1024
    scale = 0.5
    got_sum = lib.arvel_soa_weighted_sum(n, scale)
    got_chk = lib.arvel_soa_checksum(n)

    exp_sum = sum(float((i % 7) + 1) * (float((i % 13) + 1) * scale) for i in range(n))
    exp_chk = n * (n + 1) // 2

    assert math.isclose(got_sum, exp_sum, rel_tol=1e-9, abs_tol=1e-6), f"sum mismatch: {got_sum} != {exp_sum}"
    assert got_chk == exp_chk, f"checksum mismatch: {got_chk} != {exp_chk}"
    print(f"V7_CABI_PYTHON_EMBED_VERIFIED: OK (sum={got_sum:.6f}, checksum={got_chk})")

if __name__ == "__main__":
    main()
