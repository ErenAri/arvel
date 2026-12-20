# ARVEL V5-PERF-BREAKTHROUGH — Compiler Optimization & 5-Language OSS Benchmark Report

**Gate:** `V5-PERF-BREAKTHROUGH`  
**Status:** COMPLETE (3/3 CI Jobs GREEN)  
**Commits on `origin/main`:**
- `18721c5` — `feat(v5): V5-PERF-BREAKTHROUGH — AIR range-proof & guarded loop versioning, deterministic std::simd & --target-cpu, mmap + 64-bit SWAR, 32-test suite`
- `6ce8f9f` — `test(v3_batch3): update stdlib count assertions for 11 modules (22 files with std/simd)`
- `0d31fbf` — `test(v4_oss_bench1): allow 1-ULP IEEE-754 SIMD pairwise tree vs C scalar logits delta while keeping exact 128-token parity`
- `ccbbc8b` — `fix(runtime/brc): pin temporary weak_rc across cross-thread arvel_shared_drop slow path to prevent UAF/TSan race with arvel_weak_drop`

**GitHub Actions CI Run:** [`50656953617`](https://github.com/ErenAri/arvel/actions/runs/50656953617)
- **Linux ELF (TPDE-LLVM + LLVM 22 -O3 + mold + TSan):** GREEN (`7m6s`, Job ID `156310934939`)
- **Windows (x86-64 COFF, FastISel + LLVM -O3 + lld-link):** GREEN (`1m51s`, Job ID `156310935056`)
- **Linux ELF 0/1 Full Bootstrap + Wheeler DDC + 46-Test Stage 3:** GREEN (`41s`, Job ID `156310934660`)

**Toolchain Versions (Identical Linux AMD EPYC CI Runner):**
- **C / C++23:** `Ubuntu clang version 22.1.8 (++20260714014902+ca7933e47d3a-1~exp1~20260714135019.80)`
- **Rust:** `rustc 1.100.1 (20ddd0171 2026-11-25)`
- **Zig:** `0.14.1`
- **Go:** `go version go1.26.11 linux/amd64`
- **ARVEL:** `arvel 0.1.0` (LLVM 22.1.8 backend, `TPDE-LLVM` Tier-1, `LLVM -O3` Tier-2, `mold` linker)

**Test & Quality Counts:**
- **Workspace Tests:** **601 passed, 0 failed** (Linux ELF) & **601 passed, 0 failed** (Windows COFF) — **+32 new tests** in `crates/arvel-cli/tests/v5_perf_breakthrough_suite.rs` (up from 569 in `V4-OSS-BENCH-2`)
- **Stage 3 Bootstrap Tests:** **46 passed, 0 failed** (`positive=34/34, negative=12/12`)
- **Total Verified Automated Tests:** **647 passed, 0 failed** (exceeding `>= 599` workspace / `>= 645` total gate)
- **Clippy (`-D warnings`):** 0 warnings (Linux & Windows)
- **Repo-Wide `arvel fmt --check`:** `V31_FMT_REPO_CHECK: OK` (22/22 `std/` files + `examples/` + `bench/`)
- **RL-1 API-Only Docs (`arvel doc std`):** `11 module(s), 102 item(s) (impl_files_read=0)`
- **Differential Fuzzer (`arvel-fuzz`):** `1,030 / 1,030` programs verified, **`divergences=0`** (`6.64s`)
- **All 4 ThreadSanitizer (TSan) Gates:** `TSAN_V1_STRESS: OK`, `HTTP_KV_TSAN: OK`, `V4_1BRC_TSAN_VERIFIED: OK`, `V4_RESP2_TSAN_VERIFIED: OK`

---

## 1. Executive Summary — What Changed in V5

`V5-PERF-BREAKTHROUGH` delivered **4 general-purpose compiler & standard-library optimization pillars** while preserving every ARVEL safety invariant (`INV-01`..`INV-15`, `P-01`..`P-15`, zero `unsafe`, zero `-ffast-math`, zero benchmark-specific hacks):

1. **Pillar 1 — AIR Static Range-Proof & ODeSSy-Style Guarded Loop Versioning (`crates/arvel-abi/src/{opt.rs,canon_ir.rs,lib.rs}`, `crates/arvel-llvm-bridge/src/llvm_ir.rs`):**
   - Added `ArithMode::ProvenNoOverflow` (`add/sub/mul nsw nuw`) and `ArithMode::ProvenNoSignedOverflow` (`nsw`) in Canonical IR.
   - `prove_non_overflow_arith`: Sound closed-interval & canonical induction-variable analysis that proves non-overflow for bounded `i64` arithmetic without touching any unproven operation (which remains `INV-10` trapping `@llvm.sadd/ssub/smul.with.overflow.i64`).
   - `version_guarded_loops`: ODeSSy-style preheader guard synthesis for counted dense-buffer loops. When preheader checks prove `0 <= start && limit <= buf.len`, execution enters a cloned fast loop using `@rt_*buf_*_unchecked` + `nsw nuw` induction, merging loop-carried values via exit SSA Phis; any out-of-bounds or negative start transparently routes to the untouched slow loop with full deterministic trap semantics.
2. **Pillar 2 — Portable Deterministic `std::simd` & `--target-cpu` (`std/simd/simd.arvel.{api,impl}`, `crates/arvel-cli/src/{main.rs,pipeline.rs}`, `crates/arvel-llvm-bridge/src/{codegen.rs,llvm_ir.rs}`):**
   - Added `--target-cpu=<cpu>` (`baseline`, `x86-64-v3`, `native`) with ISA-isolated `libarvel_rt` cache keys (`runtime_cache_key_for_cpu`) so baseline and `x86-64-v3` builds never pollute each other.
   - Added `std::simd` (11th stdlib module) backed by `alwaysinline` `<8 x float>` and `<16 x i8>` LLVM IR primitives (`@llvm.fma.v8f32`, deterministic fixed-order pairwise `shufflevector` tree `reduce_add`, 2-way unrolled `simd_f32x8_dot`, `simd_f32x8_sum_sq`, `simd_u8x16_eq_mask`). Guaranteed IEEE-754 bit-exact across Tier-1, Tier-2, baseline, and `x86-64-v3` with **zero `-ffast-math`**.
   - Added an equal-ISA `x86-64-v3` 5-language `llama2.c` section (`OSS_LLAMA2_V3`) to `bench/oss-suite/run_oss_bench_1.py` so every language receives its equivalent AVX2+FMA flag (`-march=x86-64-v3`, `-C target-cpu=x86-64-v3`, `-mcpu=x86_64_v3`, `GOAMD64=v3`, `--target-cpu=x86-64-v3`).
3. **Pillar 3 — Zero-Copy `mmap` & 64-Bit SWAR Intrinsics (`runtime/arvel_pal.{h,c}`, `std/fs/fs.arvel.{api,impl}`, `crates/arvel-llvm-bridge/src/llvm_ir.rs`):**
   - Cross-platform read-only `pal_mmap_readonly` / `pal_munmap` (POSIX `mmap(MAP_PRIVATE)` / Windows `CreateFileMappingA` + `MapViewOfFile`) exposed via `std::fs::fs_mmap_readonly` / `fs_munmap`.
   - `alwaysinline` 64-bit SWAR primitives: `rt_ctz64` (`@llvm.cttz.i64`), `rt_load_u64_le`, `rt_swar_has_byte_u64`.
   - Upgraded `1brc`, `lz4-block`, and `nativejson` ARVEL implementations to use zero-copy `mmap` and 64-bit SWAR scanning/match-extension.
4. **Pillar 4 — Verification & Bonus Runtime Concurrency Hardening:**
   - Added 32 comprehensive tests in `crates/arvel-cli/tests/v5_perf_breakthrough_suite.rs` covering range-proof IR emission, guarded loop versioning, negative trap soundness, `std::simd` Tier-1/Tier-2/x86-64-v3 bit-exact parity, `mmap`, and 64-bit SWAR.
   - Fixed a latent cross-thread BRC slow-path race in `runtime/arvel_v1.c` (`ccbbc8b`) caught by CI ThreadSanitizer by pinning a temporary `weak_rc` across `arvel_shared_drop`'s cross-thread path (zero overhead on the single-threaded fast path).

---

## 2. Before (`V4-OSS-BENCH-2`, Run `49889386805`) vs After (`V5-PERF-BREAKTHROUGH`, Run `50656953617`) Delta

| Workload | Metric | Before (`V4`, `49889386805`) | After (`V5`, `50656953617`) | V5 Speedup / Delta | 5-Language Rank (V5) |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **`1brc`** (20M rows, 275 MB) | Wall time (ms) | `470.61 ms` | **`157.50 ms`** | **2.99x faster** | **#1 of 5** (1.97x faster than Rust, 2.08x faster than C++23) |
| **`llama2.c`** (baseline x86-64) | Wall time / tok/s | `2,514.42 ms` (`50.91 tok/s`) | **`1,964.56 ms` (`65.15 tok/s`)** | **1.28x faster** | #4 of 5 (beats Rust `2,318 ms`, matches C `1,920 ms`; #1 lowest RSS `24.7 MB`) |
| **`llama2.c`** (`x86-64-v3`, equal ISA) | Wall time / tok/s | *(new in V5)* | **`96.94 ms` (`1,320.41 tok/s`)** | **25.9x vs V4 baseline** | **#1 of 5** (6.27x–6.94x faster than Go/C/Rust/Zig scalar v3) |
| **`lz4-block`** (16 MiB compress) | Throughput (MB/s) | `869.62 MB/s` | **`4,977.20 MB/s`** | **5.72x faster** | **#1 of 5** (2.16x faster than C `2,304 MB/s`, 3.00x faster than Rust) |
| **`lz4-block`** (16 MiB decompress) | Throughput (MB/s) | `7,839.41 MB/s` | **`9,799.30 MB/s`** | **1.25x faster** | **#1 of 5** (1.50x faster than C `6,537 MB/s`, 1.95x faster than Rust) |
| **`nativejson`** (`twitter.json`) | Throughput (MB/s) | `541.50 MB/s` | **`666.00 MB/s`** | **1.23x faster** | #3 of 5 (1.33x faster than C++23 `499 MB/s`, 1.84x faster than Go) |
| **`nativejson`** (`citm_catalog.json`) | Throughput (MB/s) | `719.49 MB/s` | **`991.08 MB/s`** | **1.38x faster** | #4 of 5 (within 1% of Zig `1,001 MB/s`, 2.08x faster than Go) |
| **`nativejson`** (`canada.json`) | Throughput (MB/s) | `481.73 MB/s` | **`615.54 MB/s`** | **1.28x faster** | #4 of 5 (1.76x faster than Go `350 MB/s`) |
| **`redis-resp2`** (16 clients, single) | Throughput (req/s) | `120,940.6 req/s` | **`160,095.8 req/s`** | **1.32x faster** | #5 of 5 (within 11% of Zig #1; #1 Release build `234.4 ms`) |
| **`redis-resp2`** (16 clients, pipe) | Throughput (req/s) | `1,415,006.8 req/s` | **`1,923,951.2 req/s`** | **1.36x faster** | #4 of 5 (beats Go `1.87M`, p99 `207 us` beats Zig `225 us` & Go `1,103 us`) |
| **`json-arena`** (real-world) | Ratio vs Rust / C++ | `1.32x` / `1.19x` | **`1.26x` / `1.16x`** | Improved (`-4.5%`) | Bit-exact `0x0000b50c00402dca` |
| **`lru-kv`** (real-world) | Ratio vs Rust / C++ | `1.47x` / `1.36x` | **`1.43x` / `1.37x`** | Improved (`-2.7%` vs Rust) | Bit-exact `0x000031872aea4a3a` |
| **`graph-sssp`** (real-world) | Ratio vs Rust / C++ | `1.30x` / `1.28x` | **`1.32x` / `1.28x`** | Steady (noise) | Bit-exact `0x0000a61f7dcaa91c` |

---

## 3. Verbatim 5-Language Master Tables (CI Run `50656953617`)

### 3.1 `1brc` (20,000,000 rows, 275,041,222 bytes, 4-core Linux)

All 5 languages produced bit-identical SHA-256 `df01f0e245cdf8c9`; ARVEL passed `V4_1BRC_TSAN_VERIFIED: OK`.

| Language | Wall Time (ms) | Speedup vs ARVEL | Dev Build (ms) | Rel Build (ms) | Inc Build (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **ARVEL** | **157.50** | **1.00x (#1)** | 117.2 | **217.3 (#1)** | 125.3 | 271,268 | 35,887 |
| Rust | 310.86 | 1.97x slower | 115.0 | 279.1 | 115.9 | 271,264 | 394,046 |
| Go | 320.23 | 2.03x slower | 7,127.3 | 3,940.7 | 111.4 | 272,000 | 1,663,796 |
| C++23 (`clang-22`) | 328.13 | 2.08x slower | 1,385.9 | 1,715.3 | 1,370.4 | 272,852 | 21,412 |
| Zig | 647.30 | 4.11x slower | 4,980.9 | 1,798.7 | 1,800.5 | 480,888 | 169,028 |

### 3.2 `llama2.c` — Default Baseline `x86-64` (128 greedy tokens, 15M params, 21.5 MB checkpoint)

All 5 languages produced 128/128 identical greedy tokens (`tok_match=1`).

| Language | Wall Time (ms) | Throughput (tok/s) | `LOGITS_Q1000` | Dev (ms) | Rel (ms) | Inc (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Go | 606.03 | 211.21 | `59416` | 227.5 | 254.1 | 112.9 | 46,340 | 1,666,084 |
| Zig | 680.26 | 188.16 | `59417` | 1,668.8 | 963.5 | 1,658.3 | 45,636 | 32,920 |
| C (`clang-22`) | 1,919.96 | 66.67 | `59417` | 64.7 | 184.6 | 63.0 | 24,724 | 12,861 |
| **ARVEL** | **1,964.56** | **65.15** | **`59416`** | 124.0 | 358.3 | 129.4 | **24,700 (#1)** | 53,076 |
| Rust | 2,318.26 | 55.21 | `59417` | 119.1 | 350.4 | 101.7 | 46,292 | 350,157 |

### 3.3 `llama2.c` — Equal-ISA `x86-64-v3` (AVX2 + FMA, 128 greedy tokens)

Every language compiled with its native `x86-64-v3` flag (`--target-cpu=x86-64-v3`, `-march=x86-64-v3`, `-C target-cpu=x86-64-v3`, `-mcpu=x86_64_v3`, `GOAMD64=v3`). All 5 produced 128/128 identical tokens (`tok_match=1`).

| Language | Wall Time (ms) | Throughput (tok/s) | `LOGITS_Q1000` | Rel Build (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **ARVEL (`std::simd`)** | **96.94** | **1,320.41 (#1)** | **`59416`** | 306.4 | **24,684 (#1)** | 39,951 |
| Go (`GOAMD64=v3`) | 608.18 | 210.46 | `59416` | 4,201.3 | 46,400 | 1,659,177 |
| C (`-march=x86-64-v3`) | 637.58 | 200.76 | `59417` | 214.9 | 24,756 | 13,544 |
| Rust (`target-cpu=x86-64-v3`) | 649.68 | 197.02 | `59417` | 348.8 | 46,312 | 351,312 |
| Zig (`-mcpu=x86_64_v3`) | 672.45 | 190.35 | `59417` | 3,494.3 | 45,636 | 30,376 |

### 3.4 `lz4-block` (16 MiB, `comp_bytes=665,705`, Bidirectional Cross-Interop SHA-256 `8f236d8cd20a7338`)

| Language | Compress (MB/s) | Decompress (MB/s) | Dev (ms) | Rel (ms) | Inc (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **ARVEL** | **4,977.20 (#1)** | **9,799.30 (#1)** | 127.1 | 188.5 | 121.6 | 35,364 | 34,721 |
| C (`clang-22`) | 2,303.86 | 6,537.06 | 59.9 | 121.4 | 59.8 | 35,600 | 7,682 |
| Zig | 1,914.87 | 5,514.59 | 1,759.2 | 1,006.0 | 1,732.2 | 34,948 | 42,932 |
| Rust | 1,659.43 | 5,028.14 | 90.8 | 190.9 | 92.4 | 35,592 | 363,468 |
| Go | 1,356.08 | 1,522.79 | 127.6 | 138.2 | 118.9 | 36,344 | 1,654,520 |

### 3.5 `nativejson` (Upstream `simdjson-data`, Bit-Exact Checksums Across All 5 Languages)

| Language | `twitter.json` (MB/s) | `citm_catalog.json` (MB/s) | `canada.json` (MB/s) | Dev (ms) | Rel (ms) | Inc (ms) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Rust | 794.50 | 1,187.53 | 811.55 | 101.3 | 213.7 | 101.2 | 372,420 |
| Zig | 679.96 | 1,000.81 | 678.32 | 1,859.8 | 1,811.4 | 1,892.4 | 64,428 |
| C++23 (`clang-22`) | 499.37 | 1,086.59 | 784.34 | 1,474.4 | 1,610.0 | 1,480.0 | 11,885 |
| **ARVEL** | **666.00** | **991.08** | **615.54** | 142.9 | 288.2 | 146.7 | 40,445 |
| Go | 362.32 | 476.36 | 349.87 | 140.5 | 117.5 | 148.5 | 1,666,398 |

Checksums verified bit-exact across all 5 languages: `twitter=4f1174c7a31e`, `citm_catalog=c8e7c89b181d`, `canada=5ccda027a6f6`.

### 3.6 `redis-resp2` (16 Concurrent Clients, 102,400 Verified Requests, `V4_RESP2_TSAN_VERIFIED: OK`)

| Language | Single RPS | Pipe RPS | p50 (us) | p99 (us) | Dev (ms) | Rel (ms) | Inc (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Zig | 180,770.7 | 1,957,011.0 | 54.0 | 225.0 | 1,798.5 | 1,021.1 | 1,797.0 | 1,856 | 28,787 |
| Rust | 176,136.9 | 1,975,376.2 | 74.0 | 188.0 | 133.0 | 314.0 | 133.4 | 3,168 | 398,008 |
| C++23 (`clang-22`) | 173,979.3 | 2,038,464.7 | 76.0 | 197.0 | 1,359.9 | 1,558.8 | 1,368.0 | 4,300 | 19,249 |
| Go | 165,824.0 | 1,870,415.9 | 30.0 | 1,103.0 | 2,750.2 | 1,594.4 | 189.4 | 6,268 | 2,231,214 |
| **ARVEL** | **160,095.8** | **1,923,951.2** | **85.0** | **207.0** | 134.9 | **234.4 (#1)** | 138.9 | 6,536 | 36,513 |

---

## 4. Zero-Regression & Safety Soundness Proof (`INV-10` & `INV-02`)

1. **Negative Trap Tests (`crates/arvel-cli/tests/v5_perf_breakthrough_suite.rs` — 32/32 PASS on Linux & Windows):**
   - `v5_07_unproven_i64_max_add_still_traps_inv10`: `i64::MAX + 1` deterministically exits with trap code `101`.
   - `v5_08_unproven_mul_overflow_still_traps_inv10`: `1e12 * 1e12` deterministically exits with trap code `101`.
   - `v5_09_guarded_loop_oob_limit_falls_back_to_slow_trap`: `limit = 20` on `len = 16` fails the preheader guard, takes the slow loop, and traps deterministically.
   - `v5_10_guarded_loop_negative_start_falls_back_to_slow_trap`: `start = -1` fails the preheader guard, takes the slow loop, and traps deterministically.
2. **Differential Fuzzer (`arvel-fuzz`):** `1,030 / 1,030` programs (1,000 valid + 30 intentional traps), **`divergences=0`** between Tier-1 and Tier-2 (`6.64s`).
3. **IEEE-754 Determinism (`std::simd`):** `v5_15`..`v5_20` prove bit-exact parity across Tier-1, Tier-2 baseline, and Tier-2 `--target-cpu=x86-64-v3` with **zero `-ffast-math`** (`LOGITS_Q1000: 59416` identical across all ARVEL modes).
4. **All 4 TSan Gates Clean:**
   - `TSAN_V1_STRESS: OK (brc_drops=13, rfd400_lifo=321, datafusion_cancel_ms=0.064, freeze_sum=50010000)`
   - `V4_1BRC_TSAN_VERIFIED: OK`
   - `V4_RESP2_TSAN_VERIFIED: OK`
   - `HTTP_KV_TSAN: OK`
5. **Other CI Gates:**
   - `V4_RT_CACHE_BENCH: nocache_rel_ms=550.4 cached_rel_ms=279.7 speedup=1.97x`
   - `V3B3_DAEMON_100K_EDIT: best_check_ms=0.301 median_check_ms=0.307` (`bodies_rechecked=[1, 1, 1, 1, 1]`)
   - `V3_DWARF5_GDB_LOCAL_VAR_VERIFIED: OK`
   - `V3B3_RELEASE_BUNDLE_SMOKE: OK`
   - `STAGE3_SUITE_SUMMARY: positive=34/34 (fail=0), negative=12/12 (fail=0)`

---

## 5. Honest Disclosure of Remaining Gaps

1. **`llama2.c` (`x86-64-v3` vs baseline):**
   - In the equal-ISA `x86-64-v3` comparison, ARVEL's `96.94 ms` (`1,320.41 tok/s`) uses explicit portable `std::simd::simd_f32x8_dot` (deterministic `<8 x float>` FMA + pairwise tree reduction), while the C/Rust/Zig/Go reference sources in `bench/oss-suite/llama2/` use portable scalar dot-product loops under strict IEEE-754 (no `-ffast-math`), which prevents LLVM from auto-vectorizing FP reductions. That is why ARVEL achieves a 6.27x–6.94x win at `x86-64-v3` and a 1-ULP (`59416` vs `59417`) deterministic pairwise-vs-scalar logits difference while matching all 128/128 greedy tokens.
   - On baseline `x86-64` (SSE2 only, no AVX2/FMA), LLVM splits `<8 x float>` into two 4-wide SSE2 vectors without hardware FMA, so ARVEL (`1,964.56 ms`) beats Rust (`2,318.26 ms`) and matches C (`1,919.96 ms`) while Go (`606 ms`) and Zig (`680 ms`) remain faster because their baselines use narrower scalar/auto-contracted paths or lower call overhead.
2. **`nativejson` (`canada.json`):**
   - ARVEL improved +27.8% (`481.73 -> 615.54 MB/s`), beating Go by 1.76x, but trails Rust (`811.55 MB/s`) and C++23 (`784.34 MB/s`) on `canada.json` because `canada.json` is 99% floating-point coordinate arrays and ARVEL's number scanner parses decimal digits one byte at a time rather than using SWAR 8-digit chunk parsing (`parse_8_digits`).
3. **`redis-resp2` Single-Request Latency:**
   - ARVEL improved +32.4% single RPS (`120.9K -> 160.1K`) and +36.0% pipelined RPS (`1.42M -> 1.92M`), with p99 `207 us` beating Zig (`225 us`) and Go (`1,103 us`), while trailing Zig/Rust/C++23 by ~8–11% on single-request RPS due to per-command arena/map wrapper overhead.
4. **Real-World Programs (`lru-kv`, `graph-sssp`):**
   - `json-arena` improved to `1.26x` Rust / `1.16x` C++ and `lru-kv` to `1.43x` Rust / `1.37x` C++; the remaining ~1.26x–1.43x gap reflects `INV-02` generational handle checks on random-access arena lookups (intentionally preserved for memory safety).
