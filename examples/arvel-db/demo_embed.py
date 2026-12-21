import array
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
        ("arvel_db_rag_create", [ctypes.c_int64]),
        (
            "arvel_db_rag_query_raw",
            [
                ctypes.c_int64,
                ctypes.c_int64,
                ctypes.c_int64,
                ctypes.c_int64,
                ctypes.c_int64,
                ctypes.c_int64,
                ctypes.c_int64,
                ctypes.c_int64,
            ],
        ),
        ("arvel_db_rag_drop", [ctypes.c_int64]),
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

    # V8 Pillar 3: Zero-Copy Python Buffer Protocol (array('f') -> raw C-ABI pointer, 0 copies)
    n_docs = 4096
    db = lib.arvel_db_rag_create(n_docs)
    assert db != 0, "arvel_db_rag_create returned null"
    q_vec = array.array("f", [(((0 * 73 + d * 29) % 32) - 16) * 0.0625 for d in range(128)])
    out_ids = (ctypes.c_int64 * 10)()
    q_ptr, _q_len = q_vec.buffer_info()
    out_ptr = ctypes.addressof(out_ids)
    hits = lib.arvel_db_rag_query_raw(db, q_ptr, 128, 0, 0, 1700000000, out_ptr, 10)
    got_ids = [int(out_ids[i]) for i in range(hits)]
    dropped = lib.arvel_db_rag_drop(db)

    assert hits == 10, f"expected 10 zero-copy RAG hits, got {hits}"
    assert dropped == 1, f"expected arvel_db_rag_drop == 1, got {dropped}"
    # Verify exact Top-10 match against pure-Python reference
    scored = []
    for i in range(n_docs):
        if (i % 16) == 0 and ((i // 16) % 8) == 0 and (1700000000 + (i % 100000)) >= 1700000000:
            dot = sum(((((i * 131 + d * 17) % 64) - 32) * 0.03125) * q_vec[d] for d in range(128))
            sc = dot + (i % 17) * 0.015625
            scored.append((-sc, i))
    scored.sort()
    expected_ids = [doc_id for _, doc_id in scored[:10]]
    assert got_ids == expected_ids, f"zero-copy Top-10 mismatch: got {got_ids} != expected {expected_ids}"

    assert olap_chk > 0, f"unexpected olap_chk: {olap_chk}"
    assert rag_chk != 0, f"unexpected rag_chk: {rag_chk}"
    assert wal_chk > 0, f"unexpected wal_chk: {wal_chk}"
    assert torn_cnt == 3, f"expected 3 valid frames before torn tail, got {torn_cnt}"
    assert cancel_ok == 1, f"cancel stress failed: {cancel_ok}"
    print(f"V7_ARVEL_DB_PYTHON_DEMO_VERIFIED: OK (olap={olap_chk}, rag={rag_chk}, wal={wal_chk})")
    print("V7_ARVELDB_PYTHON_DEMO_VERIFIED: OK")
    print(f"V8_PYTHON_ZEROCOPY_VERIFIED: OK (top3={got_ids[:3]})")

if __name__ == "__main__":
    main()
