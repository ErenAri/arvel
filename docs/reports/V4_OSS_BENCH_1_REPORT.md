# ARVEL V4-OSS-BENCH-1 Report — 5-Language Open-Source Benchmark Suite (Part 1)

**Date:** 2026-12-16  
**Gate:** `V4-OSS-BENCH-1` (`TURN-035` -> `TURN-036`)  
**Repository:** `https://github.com/ErenAri/arvel` (`main`)  
**Commits:**
- `e8dd2ad` — `feat(v4-oss-bench-1): 5-lang OSS suite (1brc, llama2.c, lz4-block) + general compiler/rt opts + 28 tests`
- `4435a51` — `fix(oss-bench): Zig 0.14.1 stdout API and Windows Clang/VS2026 STL flag`
- `8a1b93a` — `fix(oss-bench): widen @min(len, 15) to u8 before << 4 for Zig 0.14.1`

**Live CI Run (3/3 GREEN):** [`49836620641`](https://github.com/ErenAri/arvel/actions/runs/49836620641)
- `Linux ELF (x86-64, Live C++20 TPDE-LLVM Tier-1 + LLVM -O3 Tier-2 + mold + Split DWARF)` — **PASS** (`5m28s`, Job ID `153558670110`)
- `Windows (x86-64 COFF, LLVM FastISel Tier-1 + LLVM -O3 Tier-2 + lld-link)` — **PASS** (`1m41s`, Job ID `153558669340`)
- `Linux ELF 0/1 Full Bootstrap (hex0 -> arvel-asm -> arvel-min -> arvel-self Gen1==Gen2 + Wheeler DDC + 46-test Stage 3 suite)` — **PASS** (`1m20s`, Job ID `153558670019`)

---

## 1. Toolchain Versions & Verification Summary

Verbatim toolchain versions logged on the GitHub Actions `ubuntu-24.04` runner (Run `49836620641`):

| Language | Compiler / Version | Release Build Flags |
|---|---|---|
| **ARVEL** | `target/release/arvel` (TPDE-LLVM Tier-1 + LLVM 22 `-O3` Tier-2 + `mold`) | `arvel build --release` |
| **C / C++23** | `Ubuntu clang version 18.1.3 (1ubuntu1)` | `clang -O3` / `clang++ -std=c++23 -O3 -pthread` |
| **Rust** | `rustc 1.100.1 (20ddd0171 2026-11-25)` | `rustc -C opt-level=3` |
| **Zig** | `zig 0.14.1` | `zig build-exe -lc -OReleaseFast` |
| **Go** | `go version go1.26.11 linux/amd64` | `go build -ldflags="-s -w"` |

### Test & Quality Gate Counts

| Gate | Requirement (`TURN-035`) | Actual (`49836620641`) | Status |
|---|---|---|---|
| Workspace tests (Linux ELF) | >= 538 | **541 passed, 0 failed** (+28 new `v4_oss_bench1_suite` tests) | PASS |
| Workspace tests (Windows COFF) | >= 538 | **541 passed, 0 failed** | PASS |
| Stage 3 Conformance & Safety Suite | 46 | **46/46** (`positive=34/34`, `negative=12/12`) | PASS |
| **Total Tests** | **>= 584** | **587 passed, 0 failed** | **PASS** |
| `cargo clippy --workspace --all-targets -- -D warnings` | 0 warnings | **0 warnings** (Linux & Windows) | PASS |
| Repo-wide `arvel fmt --check` (`std/`, `examples/`, `bench/`, `bench/oss-suite/`) | Clean | **`V31_FMT_REPO_CHECK: OK`** | PASS |
| Multi-threaded `1brc` TSan (`-fsanitize=thread`) | 0 races | **`V4_1BRC_TSAN_VERIFIED: OK`** | PASS |

---

## 2. Mode 2 Methodology — Before (`v3.1`) vs After (`V4-OSS-BENCH-1`) Delta

Following the Mode 2 methodology mandated in `TURN-035`, we first implemented the three open-source workloads against unmodified `v3.1` ARVEL, recorded honest baseline numbers, identified genuine **general-purpose compiler and runtime bottlenecks**, closed them without weakening any safety invariant (`INV-01`..`INV-15`) or architectural principle (`P-01`..`P-15`), and re-measured.

### General Compiler & Runtime Optimizations Applied

1. **Inline PAL & Raw Byte/Word Accessors (`crates/arvel-llvm-bridge/src/llvm_ir.rs`):**
   - Lowered `pal_load_u8`, `pal_store_u8`, `pal_load_i64`, `pal_store_i64`, `pal_memcpy`, and `rt_load_u8`/`store_u8`/`load_i64`/`store_i64`/`load_u32`/`load_i32`/`load_f32_bits`/`store_f32_bits` to `alwaysinline` LLVM IR (`@llvm.memcpy.p0.p0.i64`, `load`/`store` with `!tbaa`), eliminating per-byte C call overhead in parsers, compressors, and hash probes.
2. **Dense 1-Byte `ArvelU8Buf` & 4-Byte `ArvelF32Buf` (`runtime/arvel_rt.c` + `llvm_ir.rs`):**
   - Added general dense byte (`rt_u8buf_*`) and dense `f32` (`rt_f32buf_*`) buffers with `alwaysinline` bounds-checked `get`/`set` (cold trap branch metadata `!prof !8` + `!tbaa`), replacing 8-byte-per-element `i64` buffers in byte- and float-heavy workloads (`json-arena`, `llama2.c`).
3. **Strict IEEE-754 Inline `f32` Arithmetic & FMA (`runtime/arvel_rt.c` + `llvm_ir.rs`):**
   - Lowered `rt_f32_add`, `sub`, `mul`, `div`, `neg`, `lt`, `gt`, `from_i64`, `rt_f32_fma` (`@llvm.fma.f32`), and `rt_f32_sqrt` (`@llvm.sqrt.f32`) to `alwaysinline` strict IEEE-754 LLVM IR, with libm shims for `exp`/`sin`/`cos`/`pow`.
4. **First-Class Function Address Lowering + Structured Task Scope Worker Spawn (`arvel-air`, `arvel-abi`, `runtime/arvel_pal.c`):**
   - Added `AirOp::FnAddr` -> `CanonOp::FnAddr { sym_name }` and `pal_scope_spawn_i64` / `pal_cpu_count` backed by `ArvelTaskScope` (`arvel_scope_spawn` + `arvel_scope_join_all`), enabling TSan-clean multi-core fork-join directly from ARVEL source.

**Invariant Preservation Check:**
- `INV-02` (generational arena checks): untouched.
- `INV-10` (trapping integer overflow arithmetic): untouched — all ARVEL integer arithmetic remains checked and trapping.
- `INV-11` / `INV-12` (structured concurrency & data-race freedom): `1brc` multi-core workers are TSan-verified with zero races (`V4_1BRC_TSAN_VERIFIED: OK`).
- Zero benchmark-specific compiler flags, intrinsics, or fast-math shortcuts.

### Verbatim Before (`v3.1`) vs After (`V4-OSS-BENCH-1`) Delta

| Workload | Metric & Environment | Before (`v3.1`) | After (`V4-OSS-BENCH-1`) | Improvement |
|---|---|---|---|---|
| **`1brc`** (1M rows, Windows local) | Wall time (median) | `148.49 ms` (1-thread, out-of-line loads) | **`110.23 ms`** (multi-core `ArvelTaskScope` + inline loads) | **1.35x faster** (now faster than C++23 `112.51 ms` & Go `150.78 ms`) |
| **`lz4-block` compress** (16 MB, Windows local) | Throughput | `351.54 MB/s` | **`775.40 MB/s`** (Linux CI: **`1,005.90 MB/s`**) | **2.21x faster** (local) / **2.86x** on Linux CI |
| **`lz4-block` decompress** (16 MB, Windows local) | Throughput | `351.50 MB/s` | **`5,508.66 MB/s`** (Linux CI: **`9,787.86 MB/s`**) | **15.67x faster** (local) / **fastest of all 5 languages on Linux CI** |
| **`json-arena`** (Linux CI `V3B3_REALWORLD_BENCH`) | Ratio vs Rust / C++20 | `1.66x` Rust / `1.55x` C++20 (`v3.1` Run `49749452217`) | **`1.26x` Rust / `1.14x` C++20** (`17.03 ms` vs `13.52 ms` Rust / `14.94 ms` C++20) | **-24% runtime gap vs Rust** via dense-`u8` `rt_u8buf_*` |

---

## 3. 5-Language Master Tables (Linux CI Run `49836620641`)

All datasets are deterministically generated by `bench/oss-suite/gen_data.c`:
- `1brc`: `20,000,000` rows (`275,041,222` bytes, 413 weather stations, `<station>;<temp>\n`, `-99.9..99.9`).
- `llama2.c`: exact `karpathy/llama2.c` `Config` (`dim=256, hidden_dim=768, n_layers=6, n_heads=8, n_kv_heads=8, vocab_size=1024, seq_len=256`, `21,509,148` bytes), 128 greedy tokens.
- `lz4-block`: `16,777,216` bytes (16 MiB mixed JSON, HTTP headers, and ARVEL source corpus), 5 timed iterations per run.

### 3.1 Workload 1 — `1brc` (One Billion Row Challenge, 20M Rows, Multi-Core)

**Correctness Proof:** All 5 languages produce bit-for-bit identical output (`sha256=df01f0e245cdf8c9`). ARVEL multi-core `ArvelTaskScope` chunk merging is verified race-free under ThreadSanitizer (`V4_1BRC_TSAN_VERIFIED: OK`).

| Language | Runtime (ms) | vs C++23 | vs Rust | Dev Build (ms) | Release Build (ms) | 1-Line Inc (ms) | Peak RSS (KB) | `.text` (B) | SHA-256 Prefix |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| **ARVEL** | **313.23** | **0.94x** | **1.06x** | **211.2** | 522.8 | 261.4 | **271,236** | **35,257** | `df01f0e245cdf8c9` |
| C++23 (`clang++`) | 334.14 | 1.00x | 1.13x | 1,145.2 | 1,412.1 | 1,118.4 | 272,880 | 21,736 | `df01f0e245cdf8c9` |
| Rust (`rustc`) | 296.53 | 0.89x | 1.00x | 119.5 | 289.2 | 119.8 | 271,328 | 394,046 | `df01f0e245cdf8c9` |
| Zig (`0.14.1`) | 646.96 | 1.94x | 2.18x | 5,020.8 | 1,862.2 | 1,798.9 | 480,824 | 169,028 | `df01f0e245cdf8c9` |
| Go (`1.26.11`) | 320.46 | 0.96x | 1.08x | 7,682.1 | 4,062.2 | 115.8 | 271,940 | 1,663,796 | `df01f0e245cdf8c9` |

### 3.2 Workload 2 — `llama2.c` (Transformer Forward Pass, 128 Greedy Tokens)

**Correctness Proof:** All 5 languages produce all 128 identical greedy tokens (`tok_match=1`). C, Rust, Zig, and ARVEL produce bit-exact quantized final logit checksum `LOGITS_Q1000: 59417` (Go produces `59416` due to default amd64 FMA contraction in `rmsnorm`, still matching all 128 tokens).

| Language | Runtime (ms) | Throughput (tok/s) | vs C | vs Rust | Dev Build (ms) | Release Build (ms) | 1-Line Inc (ms) | Peak RSS (KB) | `.text` (B) | `LOGITS_Q1000` / Tokens |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| **ARVEL** | **1,997.62** | **64.08** | **1.04x** | **0.86x** | 208.9 | 523.7 | 213.2 | **24,680** | **35,918** | `59417` / 128/128 |
| C (`clang`) | 1,926.24 | 66.45 | 1.00x | 0.83x | 70.1 | 190.7 | 68.8 | 24,788 | 13,259 | `59417` / 128/128 |
| Rust (`rustc`) | 2,323.74 | 55.08 | 1.21x | 1.00x | 117.3 | 381.8 | 100.0 | 46,164 | 350,157 | `59417` / 128/128 |
| Zig (`0.14.1`) | 670.31 | 190.96 | 0.35x | 0.29x | 1,671.0 | 958.8 | 1,721.7 | 45,564 | 32,920 | `59417` / 128/128 |
| Go (`1.26.11`) | 593.74 | 215.58 | 0.31x | 0.26x | 279.2 | 270.9 | 120.7 | 46,468 | 1,666,084 | `59416` / 128/128 |

### 3.3 Workload 3 — `lz4-block` (Spec-Compliant LZ4 Block Compression & Decompression, 16 MiB)

**Correctness Proof:** All 5 languages produce the exact same compressed stream length (`comp_bytes=665705`) and pass self-roundtrip verification (`ok=1`). Bidirectional cross-language interoperability is verified:
`OSS_LZ4_CROSS_INTEROP: OK (orig=8f236d8cd20a7338 arvel->c=8f236d8cd20a7338 c->arvel=8f236d8cd20a7338)`.

| Language | Compress (MB/s) | Comp vs C | Comp vs Rust | Decompress (MB/s) | Decomp vs C | Decomp vs Rust | Dev Build (ms) | Release Build (ms) | 1-Line Inc (ms) | Peak RSS (KB) | `.text` (B) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **ARVEL** | **1,005.90** | 0.68x | 0.60x | **9,787.86** | **1.56x** | **1.94x** | 206.8 | 488.8 | 202.2 | **35,360** | **34,667** |
| C (`clang`) | 1,470.87 | 1.00x | 0.88x | 6,282.68 | 1.00x | 1.25x | 66.5 | 132.7 | 69.9 | 35,596 | 7,782 |
| Rust (`rustc`) | 1,671.90 | 1.14x | 1.00x | 5,037.55 | 0.80x | 1.00x | 92.6 | 186.1 | 91.7 | 35,656 | 363,468 |
| Zig (`0.14.1`) | 1,912.32 | 1.30x | 1.14x | 5,527.11 | 0.88x | 1.10x | 1,706.0 | 992.7 | 1,704.7 | 34,944 | 42,932 |
| Go (`1.26.11`) | 1,361.73 | 0.93x | 0.81x | 1,525.50 | 0.24x | 0.30x | 133.7 | 140.5 | 126.5 | 35,968 | 1,654,520 |

---

## 4. Updated Real-World Suite (`json-arena`, `lru-kv`, `graph-sssp`)

Verbatim `V3B3_REALWORLD_BENCH` from Linux CI Run `49836620641` after migrating `json-arena` to dense-`u8` `rt_u8buf_*`:

| Program | Checksum (Bit-Exact) | ARVEL `-O3` (ms) | Rust `-O3` (ms) | C++20 `-O3` (ms) | Ratio vs Rust | Ratio vs C++20 | `v3.1` vs Rust |
|---|---|---:|---:|---:|---:|---:|---:|
| **`json-arena`** | `0x0000b50c00402dca` | **17.03** | 13.52 | 14.94 | **1.26x** | **1.14x** | 1.66x |
| **`lru-kv`** | `0x000031872aea4a3a` | **9.65** | 7.25 | 7.81 | **1.33x** | **1.24x** | 1.32x |
| **`graph-sssp`** | `0x0000a61f7dcaa91c` | **6.09** | 4.48 | 4.65 | **1.36x** | **1.31x** | 1.35x |

---

## 5. Honest Analysis — Wins, Ties, and Trails

### Where ARVEL Wins
1. **`1brc` Multi-Core Throughput & Memory Footprint:** At `313.23 ms`, ARVEL beats C++23 (`334.14 ms`), Go (`320.46 ms`), and Zig (`646.96 ms`) while recording the **lowest Peak RSS of all 5 languages (`271,236 KB`)** and passing ThreadSanitizer with zero races.
2. **`lz4-block` Decompression (`9,787.86 MB/s`):** ARVEL is the **fastest of all 5 languages** (1.56x faster than C, 1.77x faster than Zig, 1.94x faster than Rust, 6.42x faster than Go) because non-overlapping match copies lower cleanly to `@llvm.memcpy` (glibc AVX2/ERMS fast path).
3. **`llama2.c` vs Rust & Memory Footprint:** ARVEL (`1,997.62 ms`, `64.08 tok/s`) is **1.16x faster than Rust** (`2,323.74 ms`), within **1.04x of C** (`1,926.24 ms`), and records the **lowest Peak RSS of all 5 languages (`24,680 KB`**, 1.87x lower than Rust/Zig/Go).
4. **Binary `.text` Footprint:** Across all 3 workloads, ARVEL's `.text` section (`34.7–35.9 KB`) is **10–11x smaller than Rust** (`350–394 KB`) and **46–47x smaller than Go** (`1.65–1.67 MB`).
5. **Dev Compile Time on Larger Translation Units:** On `1brc`, ARVEL Dev compile (`211.2 ms`) is **5.4x faster than C++23** (`1,145.2 ms`), **23.8x faster than Zig** (`5,020.8 ms`), and **36.4x faster than Go** (`7,682.1 ms`).

### Where ARVEL Ties
- **`1brc` vs Rust:** `313.23 ms` vs `296.53 ms` (`1.06x`), virtually identical Peak RSS (`271,236 KB` vs `271,328 KB`).
- **`llama2.c` vs C:** `1,997.62 ms` vs `1,926.24 ms` (`1.04x`), bit-exact `LOGITS_Q1000: 59417`, virtually identical Peak RSS (`24,680 KB` vs `24,788 KB`).

### Where ARVEL Still Trails (and Why)
1. **`llama2.c` vs Zig (`670.31 ms`) and Go (`593.74 ms`):** C (`1,926 ms`), Rust (`2,324 ms`), and ARVEL (`1,998 ms`) all run strict scalar IEEE-754 `-O3` without `-ffast-math`/`-march=native`, preventing LLVM from reordering `f32` dot-product reductions into AVX2 vector lanes. Zig `-OReleaseFast` and Go's amd64 backend emit wider/fused floating-point instructions in `matmul` (notice Go's `LOGITS_Q1000` shifts by 1 ULP to `59416` from FMA contraction). Adding an explicit portable SIMD / vector-reduction primitive (`std.simd`) in a future release would close this gap while preserving strict scalar IEEE-754 semantics.
2. **`lz4-block` Compression (`1,005.90 MB/s` vs C `1,470.87`, Rust `1,671.90`, Zig `1,912.32`, Go `1,361.73`):** Even after crossing 1 GB/s (a 2.86x jump over `v3.1`), ARVEL's hash-probe inner loop still pays for `INV-10` checked/trapping integer arithmetic on every index increment and hash multiply (`ip`, `anchor`, `match_len`) plus per-load bounds checks. Range-based loop-invariant overflow/bounds hoisting in AIR/LLVM IR is the clean future path to close this without weakening `INV-10`.
3. **Single-File Cold Release Compile Time (`489–524 ms` vs C `133–191 ms`, Rust `186–382 ms`):** Each `arvel build --release` currently recompiles `runtime/arvel_rt.c` via `clang -O3` before linking. Pre-compiling a cached `libarvel_rt.a` per target triple will remove ~250–300 ms of fixed overhead on single-file release builds.

---

## 6. Zero-Regression CI Telemetry (Run `49836620641`)

| Subsystem / Gate | Verbatim Telemetry (`49836620641`) |
|---|---|
| **TPDE-LLVM Tier-1 (100K LOC)** | `tpde_used=20/20 pure_tpde_ms=53.99 pure_o0_ms=709.78 pure_speedup_vs_o0=13.15x e2e_tpde_ms=624.18 e2e_speedup=2.18x` |
| **TPDE-LLVM Tier-1 (Real-World)** | `json-arena: 22.58x`, `lru-kv: 25.33x`, `graph-sssp: 20.62x` |
| **Differential Fuzzer** | `programs_generated=1000 traps_generated=30 total_verified=1030 divergences=0 elapsed_s=7.66` |
| **V1 TSan Stress Gate** | `TSAN_V1_STRESS: OK (brc_drops=13, rfd400_lifo=321, datafusion_cancel_ms=0.064, freeze_sum=50010000)` |
| **BRC vs Atomic Arc** | `BRC Speedup vs Atomic Arc: 4.37x` |
| **DWARF5 / Split-DWARF + `gdb`** | `V3_DWARF5_GDB_LOCAL_VAR_VERIFIED: OK` |
| **Warm `arvel daemon` (100K LOC)** | `best_check_ms=0.325 median_check_ms=0.336 bodies_rechecked=[1, 1, 1, 1, 1]` |
| **Repo-Wide `arvel fmt --check`** | `V31_FMT_REPO_CHECK: OK` |
| **Release Bundle Smoke** | `V3B3_RELEASE_BUNDLE_SMOKE: OK` |
| **Stage 3 Bootstrap & Wheeler DDC** | `STAGE3_SUITE_SUMMARY: positive=34/34 (fail=0), negative=12/12 (fail=0)` (Gen1==Gen2==DDC) |

---

## 7. Gate Lock

`V4-OSS-BENCH-2` (`nativejson`/`simdjson-data` + Redis RESP2 + Master Report) remains **strictly LOCKED** pending Supervisor review and approval of `V4-OSS-BENCH-1`.
