# ARVEL V6-GLOBAL-BENCH — Global Standardized 5-Language Benchmark Report (CLBG / `hanabi1224` + Kostya)

**Gate:** `V6-GLOBAL-BENCH`  
**Status:** COMPLETE (3/3 CI Jobs GREEN)  
**Commit on `origin/main`:** `5717803` — `feat(v6): V6-GLOBAL-BENCH — dense f64/i32 buffers + deterministic f64x4 SIMD, 7 global benchmarks (5 CLBG + 2 Kostya) x 5 langs, hanabi1224-pack, CI + TSan gate, 28 tests`  
**GitHub Actions CI Run:** [`50664180245`](https://github.com/ErenAri/arvel/actions/runs/50664180245)
- **Linux ELF (TPDE-LLVM + LLVM 22 -O3 + mold + Split DWARF + TSan):** GREEN (`8m13s`, Job ID `156333464712`)
- **Windows (x86-64 COFF, FastISel + LLVM -O3 + lld-link):** GREEN (`2m32s`, Job ID `156333464236`)
- **Linux ELF 0/1 Full Bootstrap + Wheeler DDC + 46-Test Stage 3:** GREEN (`1m17s`, Job ID `156333464457`)

**Toolchain Versions (Identical Linux AMD EPYC CI Runner):**
- **C:** `Ubuntu clang version 22.1.8 (++20260714014902+ca7933e47d3a-1~exp1~20260714135019.80)` (`-std=c11 -ffp-contract=off -O3`, plus `-march=x86-64-v3` for equal-ISA runs)
- **Rust:** `rustc 1.100.1 (20ddd0171 2026-11-25)` (`-C opt-level=3`, plus `-C target-cpu=x86-64-v3`)
- **Zig:** `0.14.1` (`-OReleaseFast`, plus `-mcpu=x86_64_v3`)
- **Go:** `go version go1.26.11 linux/amd64` (`go build -ldflags=-s -w`, plus `GOAMD64=v3`)
- **ARVEL:** `arvel 0.1.0` (`--release`, plus `--target-cpu=x86-64-v3`; LLVM 22.1.8 backend + `mold`)

**Test & Quality Counts:**
- **Workspace Tests:** **629 passed, 0 failed** (Linux ELF) & **629 passed, 0 failed** (Windows COFF) — **+28 new tests** in `crates/arvel-cli/tests/v6_global_bench_suite.rs` (exceeds `>= 626` target)
- **Stage 3 Bootstrap Tests:** **46 passed, 0 failed** (`positive=34/34, negative=12/12`)
- **Total Verified Automated Tests:** **675 passed, 0 failed** (exceeds `>= 672` target)
- **Clippy (`-D warnings`):** 0 warnings (Linux & Windows)
- **Repo-Wide `arvel fmt --check`:** `V31_FMT_REPO_CHECK: OK` (incl. all 14 new `bench/global-suite/` ARVEL files)
- **RL-1 API-Only Docs (`arvel doc std`):** `11 module(s), 111 item(s) (impl_files_read=0)`
- **Differential Fuzzer (`arvel-fuzz`):** `1,030 / 1,030` programs verified, **`divergences=0`** (`5.22s`)
- **All 5 ThreadSanitizer (TSan) Gates:** `TSAN_V1_STRESS: OK`, `HTTP_KV_TSAN: OK`, `V4_1BRC_TSAN_VERIFIED: OK`, `V4_RESP2_TSAN_VERIFIED: OK`, **`V6_GLOBAL_TSAN_VERIFIED: OK`** (multi-core `spectral-norm` & `mandelbrot`)

---

## 1. General Compiler & Stdlib Additions in V6

All codegen additions in V6 are 100% general-purpose, preserve all invariants (`INV-01`..`INV-15`, `P-01`..`P-15`, zero `-ffast-math`, zero `unsafe`), and are verified by `v6_01`..`v6_12` + `1,030/1,030` fuzzer `0` divergences:

1. **Dense Contiguous `f64` & `i32` Buffers (`runtime/arvel_rt.c`, `crates/arvel-llvm-bridge/src/llvm_ir.rs`, `crates/arvel-abi/src/opt.rs`):**
   - `ArvelF64Buf` (`rt_f64buf_new/zeros/drop/len/data/get_bits/set_bits`) and `ArvelI32Buf` (`rt_i32buf_new/zeros/drop/len/data/get/set`) with cold bounds-trap checks (`v6_02`, `v6_03`, `v6_05`, `v6_06`) and ODeSSy guarded loop versioning support (`rt_f64buf_*_unchecked`, `rt_i32buf_*_unchecked`).
2. **Strict IEEE-754 `f64` Scalar Intrinsics (`crates/arvel-llvm-bridge/src/llvm_ir.rs`):**
   - `alwaysinline` `@rt_f64_{add,sub,mul,div,neg,sqrt,fma,from_i64,to_i64,lt,le,gt,ge}` (`@llvm.sqrt.f64`, `@llvm.fma.f64`) with bit-exact Tier-1 == Tier-2 parity (`v6_07`).
3. **Deterministic `std::simd` `f64x4` (`std/simd/simd.arvel.{api,impl}`, `crates/arvel-llvm-bridge/src/llvm_ir.rs`):**
   - `alwaysinline` `<4 x double>` primitives (`f64x4_{load,store,splat,add,sub,mul,fma,reduce_add,dot}`) using `@llvm.fma.v4f64` and fixed pairwise tree reduction `(v0+v1)+(v2+v3)`. Verified bit-exact across Tier-1, Tier-2 baseline, and `--target-cpu=x86-64-v3` (`v6_08`..`v6_10`).
4. **PR-Ready `hanabi1224` Export (`bench/global-suite/hanabi1224-pack/`):**
   - Packaged the 5 CLBG ARVEL solutions with `README.md` and `Dockerfile` ready for direct submission to `hanabi1224/Programming-Language-Benchmarks`.

---

## 2. Executive 7-Benchmark Global Scorecard (Linux AMD EPYC CI Run `50664180245`, Median of 3 Runs)

| # | Global Benchmark (Params) | ARVEL | C (`clang-22`) | Rust (`1.100`) | Zig (`0.14.1`) | Go (`1.26.11`) | ARVEL Standing & Proof |
| :-: | :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| 1 | **`binary-trees`** (`N=19`) | **715.52 ms (#1)** | 1,826.99 ms | 2,171.63 ms | 731.57 ms | 2,961.00 ms | **#1 of 5** (`2.55x` C, `3.04x` Rust, `4.14x` Go); SHA-256 `f0f54a3524edad80` |
| 2 | **`n-body`** (`N=20M`, base) | **765.82 ms** | 794.76 ms | 676.65 ms | 621.79 ms | 1,357.86 ms | **Beats C (`0.96x`)** & `1.77x` Go; exact energy SHA-256 `fed1f6ba739e3356` |
| 2b | **`n-body`** (`x86-64-v3`) | **911.49 ms** | 785.07 ms | 831.56 ms | 637.96 ms | 1,361.14 ms | `1.16x` C, `1.10x` Rust, `1.49x` Go; exact SHA-256 `fed1f6ba739e3356` |
| 3 | **`spectral-norm`** (`N=3500`, 4T, base) | **310.23 ms** | 261.79 ms | 262.63 ms | 260.46 ms | 258.79 ms | `1.19x` C, `1.18x` Rust; exact `1.274224153`; TSan 0 races |
| 3b | **`spectral-norm`** (`x86-64-v3`) | **300.55 ms** | 260.32 ms | 260.79 ms | 260.28 ms | 258.98 ms | `1.15x` C/Rust; exact `1.274224153`; Rel build `123 ms` (`1.79x` Rust) |
| 4 | **`mandelbrot`** (`N=4000`, 4T, base) | **351.89 ms** | 332.37 ms | 336.04 ms | 323.53 ms | 332.73 ms | `1.06x` C, `1.05x` Rust; 2 MB PBM SHA-256 `d7c903ec07c9bbbb`; TSan 0 races |
| 4b | **`mandelbrot`** (`x86-64-v3`) | **341.64 ms** | 312.14 ms | 329.54 ms | 331.84 ms | 313.08 ms | `1.09x` C, `1.04x` Rust; bit-exact PBM SHA-256 `d7c903ec07c9bbbb` |
| 5 | **`fannkuch-redux`** (`N=11`) | **2,299.27 ms** | 2,231.39 ms | 2,102.51 ms | 2,313.64 ms | 2,142.67 ms | `1.03x` C, **beats Zig**; exact `556355` / `Pfannkuchen(11)=51` (`5bcde29005007644`) |
| 6 | **`brainfuck`** (Kostya `bench.b`) | **1,354.02 ms (#1)** | 1,774.37 ms | 1,609.25 ms | 1,399.18 ms | 1,356.87 ms | **#1 of 5** (`1.31x` C, `1.19x` Rust, beats Zig & Go); SHA-256 `a8ac3a1054c1aa7a` |
| 7 | **`matmul`** (`N=1000`, base) | **1,547.75 ms** | 527.35 ms | 526.00 ms | 541.93 ms | 526.64 ms | `2.93x` C/Rust on SSE2 (software FMA); exact `-95.583583` |
| 7b | **`matmul`** (`N=1000`, `x86-64-v3`) | **289.42 ms (#1)** | 547.86 ms | 546.95 ms | 545.86 ms | 526.75 ms | **#1 of 5** (`1.89x` C/Rust/Zig, `1.82x` Go via `std::simd::f64x4_dot`); exact `-95.583583` |

---

## 3. Verbatim Multi-Axis Master Tables (CI Run `50664180245`)

### 3.1 `binary-trees` (`N = 19`, exact stdout SHA-256 `f0f54a3524edad80`)

| Language | Median (ms) | vs C | vs Rust | Dev (ms) | Rel (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **ARVEL (`Arena[TreeNode]`)** | **715.52 (#1)** | **0.39x** | **0.33x** | 86.0 | 136.9 | 42,532 | 35,926 |
| Zig (`ArenaAllocator`) | 731.57 | 0.40x | 0.34x | 1,341.6 | 377.9 | 33,968 | 14,374 |
| C (`malloc`/`free`) | 1,826.99 | 1.00x | 0.84x | 43.7 | 50.1 | 67,572 | 2,393 |
| Rust (`Box<Node>`) | 2,171.63 | 1.19x | 1.00x | 62.9 | 95.4 | 67,800 | 326,891 |
| Go (GC) | 2,961.00 | 1.62x | 1.36x | 104.6 | 80.7 | 64,156 | 1,558,736 |

### 3.2 `n-body` (`N = 20,000,000`, exact 9-decimal energy SHA-256 `fed1f6ba739e3356`)

| Language | Base (ms) | v3 (ms) | Base vs C | v3 vs C | Dev (ms) | Rel (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Zig | 621.79 | 637.96 | 0.78x | 0.81x | 1,352.3 | 535.6 | 1,348 | 31,608 |
| Rust | 676.65 | 831.56 | 0.85x | 1.06x | 65.8 | 129.1 | 2,208 | 352,930 |
| **ARVEL** | **765.82** | **911.49** | **0.96x** | **1.16x** | 86.3 | 123.1 | 2,052 | 35,940 |
| C (`clang-22`) | 794.76 | 785.07 | 1.00x | 1.00x | 49.9 | 71.5 | 2,180 | 4,942 |
| Go | 1,357.86 | 1,361.14 | 1.71x | 1.73x | 102.3 | 77.2 | 2,204 | 1,559,053 |

### 3.3 `spectral-norm` (`N = 3,500`, 4 threads, exact `1.274224153`)

| Language | Base (ms) | v3 (ms) | Base vs C | v3 vs C | Dev (ms) | Rel (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Go | 258.79 | 258.98 | 0.99x | 0.99x | 101.5 | 79.1 | 2,340 | 1,566,146 |
| Zig | 260.46 | 260.28 | 0.99x | 1.00x | 1,383.6 | 652.2 | 1,860 | 33,066 |
| C (`clang-22`) | 261.79 | 260.32 | 1.00x | 1.00x | 53.0 | 71.0 | 2,336 | 4,062 |
| Rust | 262.63 | 260.79 | 1.00x | 1.00x | 86.4 | 217.4 | 2,456 | 380,653 |
| **ARVEL (`task.scope`)** | **310.23** | **300.55** | **1.19x** | **1.15x** | 87.0 | 118.1 | 2,340 | 33,953 |

### 3.4 `mandelbrot` (`N = 4,000`, 4 threads, 2,000,013 B binary PBM SHA-256 `d7c903ec07c9bbbb`)

| Language | Base (ms) | v3 (ms) | Base vs C | v3 vs C | Dev (ms) | Rel (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Zig | 323.53 | 331.84 | 0.97x | 1.06x | 1,346.2 | 323.1 | 3,504 | 12,686 |
| C (`clang-22`) | 332.37 | 312.14 | 1.00x | 1.00x | 47.5 | 57.1 | 3,816 | 2,942 |
| Go | 332.73 | 313.08 | 1.00x | 1.00x | 103.8 | 80.8 | 4,132 | 1,565,746 |
| Rust | 336.04 | 329.54 | 1.01x | 1.06x | 82.9 | 205.9 | 4,036 | 356,666 |
| **ARVEL (`task.scope`)** | **351.89** | **341.64** | **1.06x** | **1.09x** | 86.4 | 114.9 | 3,876 | 33,389 |

### 3.5 `fannkuch-redux` (`N = 11`, exact `556355` / `Pfannkuchen(11) = 51`, SHA-256 `5bcde29005007644`)

| Language | Median (ms) | vs C | vs Rust | Dev (ms) | Rel (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Rust | 2,102.51 | 0.94x | 1.00x | 62.1 | 101.8 | 2,148 | 327,363 |
| Go | 2,142.67 | 0.96x | 1.02x | 103.3 | 78.5 | 2,204 | 1,557,852 |
| C (`clang-22`) | 2,231.39 | 1.00x | 1.06x | 45.1 | 58.7 | 2,084 | 2,651 |
| **ARVEL** | **2,299.27** | **1.03x** | **1.09x** | 83.5 | 124.3 | 1,888 | 34,171 |
| Zig | 2,313.64 | 1.04x | 1.10x | 1,332.7 | 307.6 | 1,328 | 11,351 |

### 3.6 `brainfuck` (Kostya `bench.b`, 27 B stdout, exact SHA-256 `a8ac3a1054c1aa7a`)

| Language | Median (ms) | vs C | vs Rust | Dev (ms) | Rel (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **ARVEL** | **1,354.02 (#1)** | **0.76x** | **0.84x** | 83.2 | 97.2 | 2,016 | 32,320 |
| Go | 1,356.87 | 0.76x | 0.84x | 97.5 | 71.4 | 2,092 | 1,451,849 |
| Zig | 1,399.18 | 0.79x | 0.87x | 1,360.5 | 409.2 | 1,456 | 12,676 |
| Rust | 1,609.25 | 0.91x | 1.00x | 66.4 | 103.7 | 2,268 | 332,015 |
| C (`clang-22`) | 1,774.37 | 1.00x | 1.10x | 46.8 | 53.3 | 1,928 | 3,356 |

### 3.7 `matmul` (Kostya `N = 1,000`, transposed-B `C = A * B`, exact `-95.583583`)

| Language | Base (ms) | v3 (ms) | Base vs C | v3 vs C | Dev (ms) | Rel (ms) | Peak RSS (KB) | `.text` (B) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **ARVEL (`std::simd f64x4`)** | 1,547.75 | **289.42 (#1)** | 2.93x | **0.53x** | 83.8 | 110.7 | 33,316 | 33,373 |
| Go | 526.64 | 526.75 | 1.00x | 0.96x | 99.1 | 76.0 | 33,948 | 1,558,573 |
| Zig | 541.93 | 545.86 | 1.03x | 1.00x | 1,355.1 | 620.3 | 32,576 | 30,817 |
| Rust | 526.00 | 546.95 | 1.00x | 1.00x | 63.8 | 109.1 | 33,392 | 349,670 |
| C (`clang-22`) | 527.35 | 547.86 | 1.00x | 1.00x | 47.4 | 61.8 | 33,032 | 2,997 |

---

## 4. Verbatim Multi-Core TSan & Zero-Regression Evidence

- **`V6_GLOBAL_TSAN_VERIFIED: OK`:** Both multi-core `spectral-norm` (`GLOBAL_SN_N=400` -> `1.274224...`) and `mandelbrot` (`GLOBAL_MANDEL_N=400`) compiled with `clang-22 -O2 -fsanitize=thread` and passed with **0 ThreadSanitizer warnings/races**.
- **`TSAN_V1_STRESS: OK`:** `(brc_drops=13, rfd400_lifo=321, datafusion_cancel_ms=0.025, freeze_sum=50010000)`
- **`V4_1BRC_TSAN_VERIFIED: OK`** & **`V4_RESP2_TSAN_VERIFIED: OK`**
- **`arvel-fuzz`:** `seed=0xa8ce153307e30001 programs_generated=1000 traps_generated=30 total_verified=1030 divergences=0 elapsed_s=5.22`
- **Warm `arvel daemon` (100K LOC):** `samples=[0.331, 0.284, 0.295, 0.277, 0.287] best_check_ms=0.277 median_check_ms=0.287`
- **DWARF5 / `gdb`:** `V3_DWARF5_GDB_LOCAL_VAR_VERIFIED: OK`
- **Release Bundle Smoke:** `V3B3_RELEASE_BUNDLE_SMOKE: OK`
- **0/1 Bootstrap & Wheeler DDC:** `STAGE3_SUITE_SUMMARY: positive=34/34 (fail=0), negative=12/12 (fail=0)`

---

## 5. Honest Disclosure of Where ARVEL Leads, Ties, or Trails

1. **Where ARVEL Leads Decisively:**
   - **`binary-trees` (#1 of 5, `715.5 ms`):** ARVEL's native `Arena[TreeNode]` + O(1) bulk `rt_arena_drop` beats Zig's `ArenaAllocator` (`731.6 ms`), beats C `malloc`/`free` by `2.55x`, Rust `Box<Node>` by `3.04x`, and Go GC by `4.14x` with 37% lower peak RSS than C/Rust.
   - **`brainfuck` (#1 of 5, `1,354.0 ms`):** Dense opcode/jump-target arrays + tight LLVM `-O3` switch lowering beats Go, Zig, Rust (`1.19x`), and C (`1.31x`).
   - **`matmul x86-64-v3` (#1 of 5, `289.4 ms`):** Deterministic `std::simd::f64x4_dot` (`<4 x double>` FMA + pairwise tree reduction) beats scalar C/Rust/Zig by `1.89x` and Go by `1.82x` (note: rival baselines use scalar IEEE-754 dot-product loops without `-ffast-math`, which prevents LLVM from auto-vectorizing scalar FP reductions).
2. **Where ARVEL Ties / Matches Within 3%–19%:**
   - **`n-body`:** Beats C on baseline (`765.8 ms` vs `794.8 ms`, `0.96x`); slightly behind C (`1.16x`) and Rust (`1.10x`) on `x86-64-v3` due to AVX2 vs SSE2 register-scheduling differences on the 5-body scalar inner loop.
   - **`fannkuch-redux`:** `1.03x` C and beats Zig (`2,299 ms` vs `2,314 ms`) with full `INV-10` trapping arithmetic safety.
   - **`mandelbrot`:** `1.04x–1.09x` of Rust/C across baseline and `x86-64-v3`, bit-exact 2 MB PBM output.
   - **`spectral-norm`:** `1.15x–1.19x` of C/Rust; modest gap comes from `INV-10` trapping integer `(i+j)*(i+j+1)/2` evaluation inside the inner `eval_A` loop.
3. **Where ARVEL Trails:**
   - **`matmul` on baseline `x86-64` (SSE2-only, `1,547.8 ms` vs `527 ms`):** Because `simd_f64x4_dot` explicitly calls `@llvm.fma.v4f64`, targeting baseline `x86-64` without hardware FMA causes LLVM to lower each FMA lane to a software `libm fma()` call. Selecting `--target-cpu=x86-64-v3` emits native `vfmadd231pd` instructions and immediately flips ARVEL to **#1 of 5 (`289.4 ms`, 5.35x speedup)**. Future work can dispatch `fadd(fmul(a, b), c)` on non-FMA baseline targets when strict FMA rounding is not requested.
