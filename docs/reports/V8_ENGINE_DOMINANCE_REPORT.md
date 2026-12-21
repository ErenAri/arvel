# ARVEL V8-ENGINE-DOMINANCE Verification Report

- **Phase / Gate:** `V8-ENGINE-DOMINANCE` (Persistent Worker Pool, 4-Accumulator Deterministic SIMD, Registered Fixed-Buffer + Linked-SQE `io_uring`, Workload C2 + SQLite3 Reference, Zero-Copy Python Buffer Protocol)
- **Commits:** `a50ee14`, `35331a1`, `56c5f97` (verified on `origin/main`)
- **GitHub Actions CI Run:** [`50857443863`](https://github.com/ErenAri/arvel/actions/runs/50857443863) — **3/3 Jobs GREEN**
  - **Linux ELF (TPDE-LLVM + LLVM 22 + mold + TSan):** GREEN (`14m23s`, Job `156970025522`)
  - **Windows (COFF + FastISel + lld-link):** GREEN (`3m03s`, Job `156970025324`)
  - **Linux ELF 0/1 Full Bootstrap + Wheeler DDC:** GREEN (`1m20s`, Job `156970025782`, `SHA256(gen1) == SHA256(gen2) == SHA256(ddc)`)
- **Total Passing Tests:** **729** workspace tests + **46** Stage 3 bootstrap tests = **775 total** (`+32` new tests in `crates/arvel-cli/tests/v8_engine_dominance_suite.rs`), **0** clippy warnings (`-D warnings`), **1,030/1,030** differential fuzzer `0` divergences.

---

## 1. Pillar-by-Pillar Engineering Summary

### Pillar 1: Persistent Elastic `task.scope` Worker Pool & 4-Accumulator Deterministic `simd_f32x8_dot`
- **Runtime (`runtime/arvel_v1.c`):** Replaced per-spawn `pthread_create`/`CreateThread` in `arvel_scope_spawn` with a lazily initialized persistent elastic worker pool (`pthread_once` on POSIX, `InitOnceExecuteOnce` on Windows) tracking `busy_workers` under mutex:
  - Steady-state warm 4-task `task.scope` dispatch measured on Linux CI: **`4.22 us`** (`4.223430 us`, `4.7x` faster than the `< 20 us` target; `51.75 us` even under TSan instrumentation).
  - Elastic expansion up to `ARVEL_POOL_MAX_WORKERS = 64` when `(busy_workers + q_count) > num_workers`, preventing starvation deadlocks when blocking I/O servers (e.g., `kv_tsan_bench` with 1 accept + 8 workers + 8 clients) exceed core count.
  - Same-scope LIFO work-helping (`arvel_pool_try_pop_for_scope`) eliminates cross-scope blocking and guarantees 100% UAF-free slot ownership before `arvel_scope_drop`.
  - Nested `task.scope` inside a pool worker executes inline (`g_arvel_in_pool_worker`) for zero pool deadlock, while preserving Oxide RFD 400 LIFO cleanup and Apache DataFusion cooperative cancellation (`1024`-tick budget).
- **LLVM Codegen (`crates/arvel-llvm-bridge/src/llvm_ir.rs`):** Upgraded `@simd_f32x8_dot` (`alwaysinline`) to 4 independent `<8 x float>` FMA accumulators (`loop32`, 32 floats/iteration via `llvm.fma.v8f32`) with deterministic tree reduction `((a0 + a1) + (a2 + a3))` -> `loop16` -> `body8` -> `tail` -> `__arvel_f32x8_tree_sum`. Zero `-ffast-math`; Tier-1 == Tier-2 bit-exact.

### Pillar 2: Kernel Registered Fixed Buffers (`IORING_REGISTER_BUFFERS`) & Linked SQE (`IOSQE_IO_LINK`)
- **PAL (`runtime/arvel_pal_uring.{h,c}`) & Stdlib (`std/uring/uring.arvel.{api,impl}`):**
  - Switched `uring_enqueue_op` READ/WRITE to `IORING_OP_READ_FIXED` / `IORING_OP_WRITE_FIXED` (`buf_index`) when `IORING_REGISTER_BUFFERS` succeeds (`pal_uring_fixed_bufs_active(ring) == 1`).
  - Added `pal_uring_submit_write_fsync_linked` / `uring_submit_write_fsync_linked` submitting `WRITE_FIXED` (`IOSQE_IO_LINK`) -> `FSYNC` in a single `io_uring_enter(ring_fd, 2, 2, IORING_ENTER_GETEVENTS)` syscall.
  - Fused pending submissions into `pal_uring_wait_one` (`io_uring_enter(to_sub, 1, IORING_ENTER_GETEVENTS)`) to halve read-path syscalls.
  - Verified live on Linux CI: `V8_URING_FIXED_BUFS_ACTIVE: OK (IORING_REGISTER_BUFFERS + WRITE_FIXED + IOSQE_IO_LINK active)` and `V8_URING_FIXED_TSAN_VERIFIED: OK`.
- **Equal Fairness Across All 5 Languages:** Updated `bench/v7-arvel-db/wal-kv/{cpp,rust,zig,go}` alongside `arvel` to support both `IOSQE_IO_LINK` (C++23, Rust, Zig) and `V7_WAL_PREINIT=1` (Workload C2 sustained pre-initialized ring/file mode).

### Pillar 3: Zero-Copy Python Buffer Protocol Embedding & Informational SQLite3 WAL Reference
- **Zero-Copy Python RAG (`examples/arvel-db/src/arvel_db.arvel.{api,impl}`, `demo_embed.py`):**
  - Added `arvel_db_rag_create(n_docs)`, `arvel_db_rag_query_raw(db, query_f32_ptr, dim, tenant, cat, min_ts, out_ids_ptr, k)`, and `arvel_db_rag_drop(db)` to the `.arvel.api`-only C-ABI surface (`api_files_read=1, impl_files_read=0, structs=4, fns=9`).
  - `demo_embed.py` passes Python's built-in Buffer Protocol `array.array('f', ...).buffer_info()[0]` raw pointer directly into ARVEL's 4-accumulator AVX2+FMA `f32x8_dot` with zero copies, verifies exact Top-10 doc IDs against a pure-Python reference, and emits `V8_PYTHON_ZEROCOPY_VERIFIED: OK (top3=[1920, 1664, 3840])`.
- **SQLite3 WAL Reference (`bench/v7-arvel-db/run_v7_bench.py --with-c2 --with-sqlite`):** Added an informational `sqlite3` (`PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;`) baseline executing the exact same 256 x 512 framed mutations + 250,000 point lookups and verifying bit-exact checksum parity (`chk=0x000003672f209a0c match=1`).

---

## 2. Verbatim Linux AMD EPYC CI Benchmarks (Run `50857443863`, Equal `x86-64-v3`)

Toolchains: `clang++ 22.1.8`, `rustc 1.100.1 (--edition=2024)`, `zig 0.14.1`, `go 1.26.11 (GOAMD64=v3)`, `arvel` (Tier-2 LLVM 22 `-O3`, `--target-cpu=x86-64-v3`). Median of 3 iterations; 100% bit-exact checksum parity (`match=1`) across all 5 languages + SQLite3.

### Workload A: Columnar OLAP (10M rows, TPC-H Q6 + Q1, 4T, `chk=0x00000001a7355d48`)
| Language | Query Time | Throughput | vs C++23 | vs Rust | Dev / Rel Build | Peak RSS | `unsafe` |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **ARVEL** | **30.18 ms (#1)** | **331.4 Mrows/s** | **0.69x (1.44x faster)** | **0.64x (1.55x faster)** | **141.0 / 246.9 ms** | 509.9 MB | **0** |
| Go | 33.28 ms | 300.5 Mrows/s | 0.77x | 0.71x | 131.3 / 137.9 ms | 472.0 MB | 0 (GC) |
| Zig | 39.29 ms | 254.5 Mrows/s | 0.90x | 0.84x | 2,189.3 / 1,038.3 ms | 470.5 MB | unguarded |
| C++23 | 43.46 ms | 230.1 Mrows/s | 1.00x | 0.93x | 2,660.8 / 2,750.3 ms | 472.5 MB | unguarded |
| Rust | 46.91 ms | 213.2 Mrows/s | 1.08x | 1.00x | 142.6 / 310.8 ms | 471.0 MB | 2 |

### Workload B: Hybrid AI Vector + Columnar Metadata RAG (65,536 x 128D, 64Q, 4T, `chk=0x000011cbd1f7e140`)
| Language | Query Time | Throughput | vs C++23 | vs Rust | Dev / Rel Build | Peak RSS | `unsafe` |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| C++23 | 1.93 ms | 33,213 QPS | 1.00x | 0.80x | 2,667.9 / 2,864.4 ms | 38.2 MB | unguarded |
| Zig | 2.19 ms | 29,236 QPS | 1.14x | 0.90x | 2,197.1 / 1,140.1 ms | 36.3 MB | unguarded |
| Rust | 2.42 ms | 26,437 QPS | 1.26x | 1.00x | 134.8 / 377.0 ms | 36.8 MB | 3 |
| **ARVEL** | **2.47 ms** | **25,875 QPS** | **1.28x** | **1.02x** | **137.1 / 257.1 ms** | **37.0 MB** | **0** |
| Go | 3.90 ms | 16,416 QPS | 2.02x | 1.61x | 138.0 / 135.3 ms | 36.9 MB | 0 (GC) |

*Honest Analysis:* V8 improved ARVEL RAG from `2.64 ms` (V7) to **`2.47 ms`** (within `0.05 ms` / `2%` of Rust with `0 unsafe` vs `3 unsafe`, and `1.58x` faster than Go). Because `rag` executes a single cold-start process (`~2 ms` total), `t0` includes the one-time `pthread_once` pool initialization (`~0.6 ms`); once warm, the persistent pool dispatches 4 tasks in **`4.22 us`**.

### Workload C1: Cold-Start Durable `io_uring` WAL-KV (64 x 256 + `fsync` + replay + 100K lookups, `chk=0x000000219470d6b2`)
| Language | Total Time | Throughput | vs C++23 | vs Rust | Dev / Rel Build | Peak RSS | `unsafe` |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Rust | 18.53 ms | 6.28M ops/s | 0.92x | 1.00x | 118.7 / 200.1 ms | 2.6 MB | 6 |
| Zig | 18.90 ms | 6.16M ops/s | 0.94x | 1.02x | 2,202.8 / 1,238.9 ms | 1.9 MB | unguarded |
| Go | 19.09 ms | 6.10M ops/s | 0.95x | 1.03x | 136.6 / 138.7 ms | 2.7 MB | 0 (GC) |
| C++23 | 20.19 ms | 5.76M ops/s | 1.00x | 1.09x | 2,021.3 / 2,097.8 ms | 4.2 MB | unguarded |
| **ARVEL** | **24.95 ms** | **4.67M ops/s** | **1.24x** | **1.35x** | **138.3 / 192.6 ms** | **2.8 MB** | **0** |

### Workload C2: Sustained Engine WAL-KV (Pre-Initialized Ring/File, 256 x 512 = 131,072 records + `fsync` + replay + 250K lookups, `chk=0x000003672f209a0c`)
| Language / Engine | Total Time | Throughput | vs C++23 | vs Rust | `unsafe` |
| :--- | :---: | :---: | :---: | :---: | :---: |
| Go (`pwrite`+`fsync`) | 68.13 ms | 5.59M ops/s | 0.91x | 0.93x | 0 (GC) |
| Rust (`io_uring` + `IOSQE_IO_LINK`) | 73.34 ms | 5.20M ops/s | 0.98x | 1.00x | 6 |
| **ARVEL (`WRITE_FIXED` + `IOSQE_IO_LINK`)** | **74.15 ms (beats C++23 & Zig)** | **5.14M ops/s** | **0.99x** | **1.01x** | **0** |
| C++23 (`io_uring` + `IOSQE_IO_LINK`) | 75.15 ms | 5.07M ops/s | 1.00x | 1.02x | unguarded |
| Zig (`io_uring` + `IOSQE_IO_LINK`) | 77.07 ms | 4.94M ops/s | 1.03x | 1.05x | unguarded |
| **SQLite3 WAL** (`PRAGMA synchronous=FULL`, informational) | **1,322.88 ms** | **288,063 ops/s** | — | **ARVEL is `17.84x` faster** | C library |

*Honest Analysis:* On Workload C2, kernel `fsync` latency dominates (~85% of wall time across all 5 languages). Among all four `io_uring` + `IOSQE_IO_LINK` engines, **ARVEL (`74.15 ms`, `0 unsafe`) beats both C++23 (`75.15 ms`) and Zig (`77.07 ms`) and matches Rust (`73.34 ms`, `6 unsafe`) within `1.1%`**, while outperforming SQLite3 WAL (`1,322.88 ms`) by **`17.84x`** on the exact same durable mutation + lookup checksum.

---

## 3. Verbatim CI Safety & Verification Gates (Run `50857443863`)

- `V8_URING_FIXED_BUFS_ACTIVE: OK (IORING_REGISTER_BUFFERS + WRITE_FIXED + IOSQE_IO_LINK active)`
- `V8_THREADPOOL_TSAN_VERIFIED: OK` (`4.223430 us` warm 4-task dispatch; `51.747005 us` under TSan; `0` races)
- `V8_URING_FIXED_TSAN_VERIFIED: OK` (`0` races)
- `V7_ARVELDB_OLAP_TSAN_VERIFIED: OK` (`0` races)
- `V7_ARVELDB_WAL_TSAN_VERIFIED: OK` (`0` races)
- `V7_ARVEL_DB_TSAN_VERIFIED: OK` (`0` races)
- `arvel emit-c-header: generated /tmp/arvel_v7_db_embed/arvel_db.h (api_files_read=1, impl_files_read=0, structs=4, fns=9)`
- `V8_PYTHON_ZEROCOPY_VERIFIED: OK (top3=[1920, 1664, 3840])`
- `arvel doc: generated 12 module(s), 133 item(s) (impl_files_read=0)`
- `arvel fmt --check`: 100% clean repo-wide (`std/`, `examples/`, `bench/`).
