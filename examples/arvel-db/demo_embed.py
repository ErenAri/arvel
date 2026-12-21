import ctypes
import sys

def main():
    if len(sys.argv) < 2:
        print("usage: python demo_embed.py <path-to-libarvel_db>", file=sys.stderr)
        sys.exit(2)
    lib = ctypes.CDLL(sys.argv[1])
    for fn, args in [
        ("arvel_db_olap_run", [ctypes.c_int64, ctypes.c_int64]),
        ("arvel_db_rag_run", [ctypes.c_int64, ctypes.c_int64, ctypes.c_int64]),
        ("arvel_db_wal_kv_run", [ctypes.c_int64, ctypes.c_int64, ctypes.c_int64]),
        ("arvel_db_wal_torn_tail_test", []),
        ("arvel_db_wal_cancel_stress", []),
    ]:
        f = getattr(lib, fn)
        f.argtypes = args
        f.restype = ctypes.c_int64

    olap_chk = lib.arvel_db_olap_run(20000, 2)
    rag_chk = lib.arvel_db_rag_run(4096, 16, 2)
    wal_chk = lib.arvel_db_wal_kv_run(8, 64, 1000)
    torn_cnt = lib.arvel_db_wal_torn_tail_test()
    cancel_ok = lib.arvel_db_wal_cancel_stress()

    assert olap_chk > 0, f"unexpected olap_chk: {olap_chk}"
    assert rag_chk != 0, f"unexpected rag_chk: {rag_chk}"
    assert wal_chk > 0, f"unexpected wal_chk: {wal_chk}"
    assert torn_cnt == 3, f"expected 3 valid frames before torn tail, got {torn_cnt}"
    assert cancel_ok == 1, f"cancel stress failed: {cancel_ok}"
    print(f"V7_ARVEL_DB_PYTHON_DEMO_VERIFIED: OK (olap={olap_chk}, rag={rag_chk}, wal={wal_chk})")
    print("V7_ARVELDB_PYTHON_DEMO_VERIFIED: OK")

if __name__ == "__main__":
    main()
