# Changelog

All notable milestones for **ARVEL** (*Arenas, Regions, Value Exclusivity, and Leaf-compilation*) leading to `v1.0.0` readiness.

## [Unreleased — Pre-`v1.0.0` (`V9-APEX-DOMINANCE`)]

### Uncontested #1 Sweep Across All 5 Languages (`V9`)
- **First-Class SIMD Bitmask Extraction, Masked FMA & Software Prefetch (`std::simd`):** Added `i64x4_{eq,ge,lt}_bitmask`, `f64x4_{ge,le,lt}_bitmask`, `i32x8_{eq,ge}_bitmask`, `f64x4_masked_fma_acc`, `ctz64`, and safe bounds-checked `prefetch_read` with `align 32` + `!invariant.load` on frozen `@soa` columns (zero `-ffast-math`, Tier-1 == Tier-2 bit-exact).
- **Columnar OLAP (#1 OF ALL 5):** `24.09 ms` (`415.2 Mrows/s`, `0 unsafe`) — `1.69x` faster than Go (`40.73 ms`), `1.83x` faster than Zig (`44.08 ms`), `1.87x` faster than C++23 (`45.08 ms`), and `2.69x` faster than Rust (`64.72 ms`).
- **Warm Steady-State Hybrid AI RAG (#1 OF ALL 5):** Fused `movemask` + `ctz64` + `prefetch_read` + 4-acc `simd_f32x8_dot` achieved `14.04 ms` (`72,920 QPS`, `0.88 ms/batch`, `0 unsafe`) — `1.28x` faster than C++23 (`18.00 ms`), `1.75x` faster than Rust (`24.60 ms`), `1.77x` faster than Zig (`24.83 ms`), and `2.74x` faster than Go (`38.41 ms`).
- **Kernel Fixed Files (`IORING_REGISTER_FILES`), `DEFER_TASKRUN` & 4-Shard Thread-per-Core `std::uring` (`C3-MT` #1 OF ALL 5):** `59.24 ms` (`553,119 IOPS` / `2,161 MB/s`, `0 unsafe`) — beats Zig (`59.36 ms`), C++23 (`69.47 ms`), Rust (`69.84 ms`), and Go (`78.99 ms`), verified with `V9_URING_FIXED_FILES_ACTIVE: OK` and `V9_URING_SHARDED_TSAN_VERIFIED: OK` (`0` races, `leased_bufs == 0`).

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
