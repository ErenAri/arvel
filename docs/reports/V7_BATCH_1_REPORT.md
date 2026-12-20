# ARVEL V7-BATCH-1 Report: Core Language, Compiler & Runtime Foundations for Data-Oriented Engines

**Date:** 2026-12-20  
**Batch:** `V7-BATCH-1` (Active Turn: `TURN-045` -> Submission: `TURN-046`)  
**Strategic Category:** Embedded & In-Memory Data-Oriented Engines  
**Commits:** `3853943` (implementation), `84984e5` (Rust 1.100 clippy + Linux `syscall()` under `-std=c11`), `04854a1` (multi-CGU TSan link loop)  
**GitHub Actions CI Run:** `50691445150` — **3/3 JOBS GREEN** (`Linux ELF` 7m 18s, `Windows` 2m 33s, `Linux ELF 0/1 Full Bootstrap` 1m 02s)  
**Test Counts:** **665** workspace tests (Linux ELF & Windows, 0 failed; +36 new V7 tests in `crates/arvel-cli/tests/v7_batch1_data_engine_suite.rs`) + **46** Stage 3 Bootstrap tests = **711 total passing tests** (gates: >= 664 workspace / >= 710 total).  
**Clippy / Formatting / Fuzzer / Docs:** `cargo clippy --workspace --all-targets -- -D warnings` = **0 warnings**, repo-wide `arvel fmt --check` = **clean**, `arvel-fuzz` = **1,030/1,030 (0 divergences, 5.27 s)**, `arvel doc std` = **12 module(s), 127 item(s) (`impl_files_read=0`, RL-1)**.

---

## 1. Pillar 1 (P0): Native `f32`/`f64` Operators, Generic `Vec[T]`/`Slice[T]`, Idiomatic `matmul` & SSE2 Non-FMA Fix

### Implemented Capabilities
- **Native IEEE-754 `f32` & `f64` arithmetic and casts (`INV-10`, zero `-ffast-math`):**
  - Added `AirOp::{FSqrt, FNeg, Sitofp, Fptosi, FpExt, FpTrunc, BitcastToI64, BitcastFromI64}` and matching `CanonOp` variants in `arvel-air`, `arvel-abi`, and `arvel-llvm-bridge`.
  - Full infix operators (`+`, `-`, `*`, `/`, `<`, `<=`, `>`, `>=`, `==`, `!=`), unary `-`, compound assignments (`+=`, `-=`, `*=`), explicit casts (`as f64`, `as f32`, `as i64`), explicit `fma(a, b, c)` / `sqrt(x)`, and `var_prim_ty` propagation across unsealed Braun SSA loop `Phi`s.
  - Native `f32`/`f64` function parameter and return types wired through `crates/arvel-cli/src/pipeline.rs` and `CanonFn`.
- **Zero-cost generic `Vec[T]` & `Slice[T]` (`u8`, `i32`, `i64`, `f32`, `f64`):**
  - Type-directed `vec_zeros` / `vec_new`, bounds-checked `v[i]` / `v[i] = x` / `s[i]`, `.len()`, `.push(x)`, `.data()`, `.drop()`, and ODeSSy guarded loop versioning (`rt_slice_get_*_unchecked` + `!invariant.load !0` on frozen column data).
- **Target-aware SSE2 `matmul` fix:**
  - `emit_llvm_ir_with_options(module, debug_source_file, target_cpu)` dispatches `@simd_f64x4_dot` to vectorized `@simd_f64x4_dot_nofma` (`fmul <4 x double>` + `fadd <4 x double>`) on `baseline` SSE2 (eliminating the software `libm fma()` fallback!) and to hardware `@simd_f64x4_dot_fma` (`@llvm.fma.v4f64`) on `x86-64-v3` / `native`. Explicit `f64x4_dot_fma` remains available in `std::simd` for strict cross-ISA bit-exact FMA parity.

### Refactored Idiomatic `bench/global-suite/matmul/arvel/main.arvel.impl` Snippet
```arvel
priv fn fill_matgen(let a: Vec[f64], let n: i64) -> i64 {
    let nf = n as f64;
    let tmp = (1.0 / nf) / nf;
    var i = 0;
    while i < n {
        let row = i * n;
        var j = 0;
        while j < n {
            a[row + j] = tmp * ((i - j) as f64) * ((i + j) as f64);
            j = j + 1;
        }
        i = i + 1;
    }
    return 0;
}
```
Zero `rt_f64_add(` or `rt_f64buf_*` boilerplate remains in `matmul`.

### Before / After Linux AMD EPYC CI `matmul` Results (CI Run `50691445150`, N=1000, iters=3)

| Target ISA | Language | Runtime (ms) | vs C | vs Rust | Output | Match | Peak RSS (KB) | `.text` (B) |
|---|---|---:|---:|---:|---|---:|---:|---:|
| Baseline SSE2 | **ARVEL (V6 Before)** | 1,547.75 | 1.79x | 1.79x | -95.583583 | 1 | — | — |
| Baseline SSE2 | **ARVEL (V7 After)** | **142.24** | **0.32x** | **0.31x** | -95.583583 | 1 | 33,324 | 40,697 |
| Baseline SSE2 | C (`clang-22 -O3`) | 446.25 | 1.00x | 0.97x | -95.583583 | 1 | 33,032 | 2,997 |
| Baseline SSE2 | Rust (`rustc -O`) | 462.06 | 1.04x | 1.00x | -95.583583 | 1 | 33,408 | 349,670 |
| Baseline SSE2 | Zig (`0.14.1`) | 452.21 | 1.01x | 0.98x | -95.583583 | 1 | 32,580 | 32,405 |
| Baseline SSE2 | Go (`1.26.11`) | 465.84 | 1.04x | 1.01x | -95.583583 | 1 | 34,076 | 1,558,573 |
| `x86-64-v3` | **ARVEL (V7 After)** | **124.54** | **0.27x** | **0.27x** | -95.583583 | 1 | 33,324 | 42,003 |
| `x86-64-v3` | C (`clang-22 -O3`) | 462.73 | 1.00x | 1.00x | -95.583583 | 1 | 33,032 | 4,998 |
| `x86-64-v3` | Rust (`rustc -O`) | 464.88 | 1.00x | 1.00x | -95.583583 | 1 | 33,300 | 349,822 |
| `x86-64-v3` | Zig (`0.14.1`) | 468.65 | 1.01x | 1.01x | -95.583583 | 1 | 32,576 | 30,133 |
| `x86-64-v3` | Go (`1.26.11`) | 488.20 | 1.06x | 1.05x | -95.583583 | 1 | 33,820 | 1,552,600 |

- **Gate Check:** Baseline SSE2 `142.24 ms <= 550 ms` (**10.88x faster than V6**, **3.1x faster than C/Rust/Zig/Go**), `x86-64-v3` `124.54 ms <= 295 ms` (**3.7x faster than C/Rust/Zig/Go**). *(Disclosure: ARVEL uses explicit `std::simd` `f64x4_dot`; rival baselines use scalar IEEE-754 loops under strict `-ffp-contract=off`.)*

---

## 2. Pillar 2 (P0): First-Class `@soa struct`, `SoaArena[T]` & `freeze` Columnar Projections

### Implemented Capabilities
- **Zero new keywords (`RL-2`):** Added `@soa` attribute (`flags::HAS_SOA = 1 << 13`) in `arvel-syntax`; `soa` remains a valid identifier (verified by `v7_12_soa_struct_zero_new_keywords_rl2`).
- **32-byte SIMD-aligned generational `SoaArena[T]` (`INV-02`):** Implemented `ArvelSoaArena` in `runtime/arvel_rt.c` (`rt_soa_arena_new/insert/remove/get/len/col_slice/drop`) with 32-byte aligned contiguous column buffers (`posix_memalign(32)` / `_aligned_malloc(32)`), 64-bit `(gen << 32) | slot` handles, and deterministic exit code `103` on stale/ABA access (verified by `v7_14_soa_arena_remove_and_aba_generation_trap_103` and `v7_15_soa_arena_32byte_simd_alignment_verified`).
- **`freeze (rows as ro)` columnar `Slice[T]` projections & static safety:**
  - `ro.col_<field>()` yields a Skolem-branded `Slice[T]` view (`!invariant.load !0` on frozen column element loads + ODeSSy unchecked loop versioning).
  - Static rejection of mutation (`rows.insert`, `rows.drop`) while frozen (`E-MEM-008`, verified by `v7_18`, `v7_19`).
  - Static rejection of frozen column slice escape outside `freeze` via `find_escaping_skolem` (`E-MEM-008`, verified by `v7_20`).

### Verbatim Linux CI `@soa` + `freeze` + `task.scope` TSan Log (Run `50691445150`)
```text
1834953.000000
0x00000000001bffc9
1834953.000000
V7_SOA_FREEZE_TSAN_VERIFIED: OK
```
65,536-row parallel SIMD dot-product across `task.scope` workers inside `freeze (rows as ro)` verified bit-exact (`1834953.000000`) with **0 TSan data races**.

---

## 3. Pillar 3 (P1): `sink`-Leased, `CancelToken`-Safe Zero-Copy `io_uring`

### Implemented Capabilities
- **Direct Linux `io_uring` syscalls (zero `liburing` dependency):** Implemented `runtime/arvel_pal_uring.{h,c}` + `std/uring/uring.arvel.{api,impl}` using `<linux/io_uring.h>` and direct `syscall(__NR_io_uring_setup / __NR_io_uring_enter / __NR_io_uring_register)` with `IORING_SETUP_COOP_TASKRUN | IORING_SETUP_SINGLE_ISSUER` and graceful portable fallback on seccomp-restricted kernels or Windows/macOS.
- **`sink` buffer ownership & deterministic `CancelToken` CQE drain:**
  - Use-after-`sink` on non-`Copy` `OwnedBuf` statically rejected with `E-MEM-001` (verified by `v7_26_uring_negative_use_after_sink_rejected_e_mem_001`).
  - `pal_uring_cancel_and_drain(ring, cancel_tok)` issues `IORING_OP_ASYNC_CANCEL` and drains all in-flight CQEs deterministically so `pal_uring_leased_count(ring) == 0` before returning or dropping.

### Verbatim Linux CI `io_uring` Kernel Probe & TSan Log (Run `50691445150`)
```text
0x00000000000003e9
V7_URING_KERNEL_ACTIVE: OK (real Linux io_uring syscalls active)
0x00000000000003e9
V7_URING_TSAN_VERIFIED: OK
```
Real Linux kernel `io_uring` syscalls were active on the GitHub Actions Ubuntu 24.04 runner (`0x3e9 = 1001`), executing batched write + fsync + read + multi-threaded `CancelToken` CQE drain with **0 TSan data races** and **0 leaked buffers**.

---

## 4. Pillar 4 (P1): `.arvel.api`-Only C-ABI Libraries (`cdylib`/`staticlib`) & Auto-Generated `.h`

### Implemented Capabilities
- Added `--lib`, `--crate-type=cdylib|staticlib`, and `--emit-c-header <path.h>` to `arvel build` (`crates/arvel-cli/src/{main.rs,pipeline.rs,c_header.rs}`, `crates/arvel-link/src/lib.rs`, `crates/arvel-llvm-bridge/src/codegen.rs`).
- **Strict `RL-1` enforcement:** `generate_c_header_from_api_only` reads ONLY `*.arvel.api` files (`impl_files_read=0`), emitting `#pragma once`, `#include <stdint.h>/<stdbool.h>/<stddef.h>`, `extern "C"`, `@soa`/`@stable_abi` C structs, and `pub fn` prototypes.
- Cross-platform library linking: `-fPIC` + `-shared` (`mold` `.so` on Linux, `lld-link` `-shared` + `/EXPORT:` `.dll` on Windows, `-dynamiclib` on macOS) and `llvm-ar rcs` for `.a`/`.lib` static archives.

### Verbatim Generated Header & Live Linux C + Python `ctypes` CI Output (Run `50691445150`)
```text
arvel emit-c-header: generated /tmp/arvel_v7_cabi/arvel_soa_engine.h (api_files_read=1, impl_files_read=0, structs=2, fns=2)
```
```c
typedef struct MetricRow /* @soa */ {
    int64_t key;
    double weight;
    double value;
} MetricRow;

typedef struct ScanResult /* @stable_abi */ {
    int64_t count;
    double weighted_sum;
} ScanResult;

double arvel_soa_weighted_sum(int64_t n, double scale);
int64_t arvel_soa_checksum(int64_t n);
```
```text
V7_CABI_PYTHON_EMBED_VERIFIED: OK (sum=14305.000000, checksum=524800)
V7_CABI_C_CALLER_OK: sum=14305.000000 checksum=524800
V7_CABI_LINUX_EMBED_VERIFIED: OK
```

---

## 5. Pillar 5: Zero-Regression V0–V6 Verification Summary (CI Run `50691445150`)

- **3/3 CI Jobs GREEN:**
  - `Linux ELF (TPDE-LLVM + mold + Split DWARF + TSan + V0–V7)`: GREEN (`7m 18s`)
  - `Windows (LLVM FastISel + lld-link + Clippy + 665 tests)`: GREEN (`2m 33s`)
  - `Linux ELF 0/1 Full Bootstrap (hex0 -> arvel-asm -> arvel-min -> arvel-self Gen1==Gen2 == Wheeler DDC + 46 tests)`: GREEN (`1m 02s`)
- **Workspace + Bootstrap Tests:** **665 + 46 = 711 passing tests (0 failed)**.
- **Differential Fuzzer:** `1,030/1,030` (`0` divergences, `5.27 s`).
- **Stdlib Documentation (`RL-1`):** `arvel doc std` -> `12 module(s), 127 item(s) (impl_files_read=0)`.
- **Release Bundle Smoke Test:** `V3B3_RELEASE_BUNDLE_SMOKE: OK`.

All `V7-BATCH-1` acceptance gates are met and verified. `V7-BATCH-2` (`arvel-db`) remains locked pending Supervisor approval.
