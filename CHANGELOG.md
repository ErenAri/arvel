# Changelog

All notable releases and milestones for **ARVEL** (*Arenas, Regions, Value Exclusivity, and Leaf-compilation*).

## [1.0.0] — 2026-12-22

Official **`v1.0.0`** production release completing all 25/25 verified engineering gates (`V0 -> V9`), verified on GitHub Actions CI Run [`51052536497`](https://github.com/ErenAri/arvel/actions/runs/51052536497) (**3/3 Jobs GREEN**: Linux ELF TPDE-LLVM + LLVM 22 + `mold`, Windows COFF FastISel + `lld-link`, and Linux ELF 0/1 Bootstrap + Wheeler DDC).

### Verified `v1.0.0` Highlights (Zero-Asterisk Equal `x86-64-v3`, `0 unsafe` in ARVEL)
- **Uncontested 3-for-3 `#1` Sweep Across All 5 Languages (C++23, Rust, Zig, Go):**
  - **Columnar OLAP (10M rows, TPC-H Q6+Q1, 4T, `0x00000001a7355d48`):** **`24.09 ms`** (`415.2 Mrows/s`, `0 unsafe`) — `1.69x` faster than Go (`40.73 ms`), `1.83x` faster than Zig (`44.08 ms`), `1.87x` faster than C++23 (`45.08 ms`), and `2.69x` faster than Rust (`64.72 ms`, `2 unsafe`).
  - **Warm Steady-State Hybrid AI RAG (`1,024Q`, equal persistent 4T pools, `0x000011cbd1f7e140`):** **`14.04 ms`** (`72,920 QPS`, `0.88 ms/batch`, `0 unsafe`) — `1.28x` faster than C++23 (`18.00 ms`), `1.75x` faster than Rust (`24.60 ms`, `3 unsafe`), `1.77x` faster than Zig (`24.83 ms`), and `2.74x` faster than Go (`38.41 ms`).
  - **4-Shard Thread-per-Core `QD=16` Async Page Store (`C3-MT`, `32,768 x 4 KB` + `fsync`, `0x00000f417cd43600`):** **`59.24 ms`** (`553,119 IOPS` / `2,161 MB/s`, `0 unsafe`, `2.3 MB` RSS) — beats Zig (`59.36 ms`), C++23 (`69.47 ms`), Rust (`69.84 ms`, `6 unsafe`), and Go (`78.99 ms`), while retaining `#1` of all 4 `io_uring` engines on `C3-1T` (`116.94 ms`).
- **First-Class SIMD Bitmasks, Masked FMA & Prefetch (`std::simd`):** Added `i64x4_{eq,ge,lt}_bitmask`, `f64x4_{ge,le,lt}_bitmask`, `i32x8_{eq,ge}_bitmask`, `f64x4_masked_fma_acc`, `ctz64`, and safe bounds-checked `prefetch_read` with `align 32` + `!invariant.load` on frozen `@soa` columns (zero `-ffast-math`, Tier-1 == Tier-2 bit-exact).
- **Kernel `IORING_REGISTER_FILES` + `IORING_REGISTER_BUFFERS` + `DEFER_TASKRUN` (`std::uring`):** Verified live on Linux CI (`V8_URING_FIXED_BUFS_ACTIVE: OK`, `V9_URING_FIXED_FILES_ACTIVE: OK`) with zero-copy `sink`-leased buffers and `CancelToken` CQE drain.
- **Verification, Safety & Supply-Chain Integrity:**
  - **823 total passing tests** (`777` workspace tests on Linux & Windows + `46` Stage 3 bootstrap tests), `0` clippy warnings (`-D warnings`), `1,030/1,030` differential fuzzer `0` divergences.
  - **All 8/8 Linux ThreadSanitizer (TSan) 0-race gates GREEN** (including 4-shard mid-flight `CancelToken` abort `V9_URING_SHARDED_TSAN_VERIFIED: OK`, `leased_bufs == 0`).
  - **0/1 Trusting-Trust Bootstrap & Wheeler DDC Cryptographic Digests:**
    - `hex0` (256 B fixed-point): `e4782a058855395070f016730b675432771983743dbfd7aebad951517bb09be4`
    - `arvel_self` (101,213 B direct ELF64, `Gen1 == Gen2 == Wheeler DDC`): `990bd14ec87686e27095d52d08073477a21989ca98a4b35d40f85c8f3ffe829b`
- **Reproducible `v1.0.0` Release Packaging:** Added native Linux (`x86_64-unknown-linux-gnu.tar.gz`), Windows (`x86_64-pc-windows-msvc.zip`), and 0/1 Bootstrap (`bootstrap-01-source.tar.gz`) release archives with `SHA256SUMS.txt` and `arvel --version` / `arvel-lsp --version` reporting `1.0.0`.

## [V8.1-CLOSURE]

### Performance & Storage Closure (`V8.1`)
- **Opt-In `IORING_REGISTER_BUFFERS` (`std::uring` / `runtime/arvel_pal_uring.{h,c}`):** Removed unconditional upfront page-pinning from `pal_uring_new`, added explicit `pal_uring_register_buffers` / `uring_register_buffers` and batched `pal_uring_submit_and_wait` / `uring_submit_and_wait`. Closes the C1 cold-start WAL-KV regression while keeping `WRITE_FIXED`/`READ_FIXED` + `IOSQE_IO_LINK` active for sustained rings.
- **Vectorized Columnar Selection-Vector Filtering (`std::simd`):** Added composable 4-wide AVX2/SIMD primitives (`i64x4_eq_mask`, `i64x4_and_eq_mask`, `i64x4_and_ge_mask`, `mask_pack_indices` with 8-byte zero-skip) and warm steady-state B2 RAG benchmarking (`V7_RAG_REPS`) with equal persistent thread pools across all 5 languages.
- **Workload C3 (`QD=16` Async Page Store):** Added `bench/v7-arvel-db/async-pages/` across ARVEL, C++23, Rust, Zig, and Go (`4,096 x 4 KB` paged store, `16,384` reads + `16,384` writes at `QD=16` + durable `fsync`), plus Linux TSan `QD=16` mid-flight `CancelToken` drain verification (`V81_URING_QD16_TSAN_VERIFIED: OK`).

## [V8 — Engine Dominance]
- **Persistent Elastic `task.scope` Worker Pool (`runtime/arvel_v1.c`):** `4.22 us` warm 4-task dispatch on Linux CI, elastic `busy_workers` expansion up to 64 workers, same-scope LIFO work-helping, inline nested `task.scope`, Oxide RFD 400 & Apache DataFusion intact, `0` TSan races.
- **4-Accumulator Deterministic `simd_f32x8_dot`:** Strict IEEE-754 `llvm.fma.v8f32` (`loop32`) with deterministic pairwise tree reduction; Tier-1 == Tier-2 bit-exact, zero `-ffast-math`.
- **Zero-Copy Python Buffer Protocol Embedding:** `arvel_db_rag_create` / `arvel_db_rag_query_raw` / `arvel_db_rag_drop` over `.arvel.api`-only C-ABI (`impl_files_read=0`), verified with Python `array.array('f')` raw pointers (`V8_PYTHON_ZEROCOPY_VERIFIED: OK`).
- **Sustained WAL-KV (C2) & SQLite3 Reference:** `17.84x` faster than SQLite3 WAL (`PRAGMA journal_mode=WAL; synchronous=FULL;`) with bit-exact checksum parity.

## [V7 — Data-Oriented Core & Flagship `arvel-db`]
- Native `f32`/`f64` infix operators, casts, `fma`, `sqrt`, and type-directed zero-cost `Vec[T]`/`Slice[T]` with ODeSSy guarded loop versioning.
- First-class `@soa struct` (zero new keywords), 32-byte SIMD-aligned generational `SoaArena[T]` (`INV-02` trap 103), and `freeze` columnar `Slice[T]` projections (`E-MEM-008` static mutation/escape rejection).
- Direct Linux `io_uring` PAL (`std::uring`) with `sink`-leased buffers (`E-MEM-001`) and `CancelToken` CQE drain.
- `.arvel.api`-only C99/C++20 header generation (`arvel build --lib --crate-type=cdylib|staticlib --emit-c-header`, `impl_files_read=0`) and flagship `examples/arvel-db/`.

## [V0–V6 — Language Core, Dual-Tier Backend, 0/1 Bootstrap & Global Benchmarks]
- 16-crate Rust compiler workspace, Salsa Red-Green leaf compilation (`0.28 ms` warm 1-line `.arvel.impl` edit on 100K LOC), `TPDE-LLVM` Tier-1 (`14.98x` faster than LLVM `-O0`) + LLVM 22 `-O3` Tier-2 + `mold` + Split DWARF5/`gdb`.
- Pure-ARVEL 12-module `std/`, `arvel fmt`, `arvel doc`, `arvel-lsp`, VS Code extension, 6-chapter language book, `1,030/1,030` differential fuzzer (`0` divergences), and 256-byte `hex0` -> `arvel_self` fixed-point + Wheeler DDC (`Gen1 == Gen2 == DDC`).
