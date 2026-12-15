# Specification 04: Canonical IR, Centralized ABI Lowering, Dual Back-End, and Linking

> **Status:** V0 Specification (`GATE-4`)
> **Invariant Compliance:** Implements `INV-10`, `INV-11`, `INV-12`, `INV-15`; interoperates with `INV-01`–`INV-03`, `INV-07`–`INV-09`, `INV-13`, `INV-14`.
> **Prohibition Audit:** Zero violations of `P-01`–`P-15` (specifically enforces `P-12`, `P-13`, `P-14`).

---

## 1. Strict Canonical IR Specification (Zero Implicit UB)

Before LLVM IR emission, every `AirBody` lowers to a verified **Canonical IR (`CanonIr`)** that eliminates all implicit Undefined Behavior and `undef` values (`INV-10`, `P-13`). Both Tier-1 (`TPDE-LLVM`) and Tier-2 (`LLVM -O2/-O3`) consume the **exact same LLVM IR** emitted from `CanonIr`.

### 1.1 Explicit Integer Arithmetic & Exact `nsw`/`nuw` Rules

| `CanonIr` Op | Surface Syntax | Semantics | Emitted LLVM IR |
|---|---|---|---|
| `add.wrap` / `sub.wrap` / `mul.wrap` | `+%`, `-%`, `*%` | Two's-complement modulo `2^W` | `add`/`sub`/`mul` (**NEVER** `nsw`/`nuw`) |
| `add.trap` / `sub.trap` / `mul.trap` | `+`, `-`, `*` | Deterministic trap on overflow | `@llvm.{s,u}{add,sub,mul}.with.overflow.iN` + cold branch to `@arvel_trap_overflow` |
| `add.sat` / `sub.sat` / `mul.sat` | `+\|`, `-\|`, `*\|` | Clamp to `[MIN, MAX]` | `@llvm.{s,u}{add,sub}.sat.iN`; `mul.sat` via widened overflow check + `select` clamp |
| `div.trap` / `rem.trap` | `/`, `%` | Trap on `rhs == 0` or signed `INT_MIN / -1` | Explicit guard branches to `@arvel_trap_div_zero` / `@arvel_trap_overflow`, then `{s,u}{div,rem}` |
| `shl.mask` / `shr.mask` | `<<`, `>>` | Shift count masked by `rhs & (W - 1)` | `and rhs, (W-1)` then `shl`/`lshr`/`ashr` (zero poison-on-overshift) |

**Strict `nsw`/`nuw` Emission Rule:**
LLVM `nsw` / `nuw` flags are **FORBIDDEN** by default and may **ONLY** be emitted when the `CanonIr` verifier has a dominating local proof that overflow cannot occur (e.g., `i + 1` inside a loop guarded by `i < len` where `len <= usize::MAX`). Speculative `nsw`/`nuw` on unguarded arithmetic is illegal.

### 1.2 Zero `undef` & Explicit `freeze` Boundaries
- `CanonIr` has **no `undef` and no `poison` value**.
- Unreachable CFG points (e.g., Braun SSA unreachable cycles, exhausted `match` default) emit `call void @arvel_trap_unreachable(); unreachable`.
- Definite-initialization analysis ([Spec 02 Section 1.1](file:///c:/projects/arvel/docs/spec/02-memory-and-type-system.md#L11-L24)) guarantees safe code never reads uninitialized storage.
- For `unsafe` byte-level inspection of padding or `MaybeUninit[T]`, `CanonIr` exposes `canon.freeze_val(x)` -> LLVM `freeze T %x`. Padding bytes of `@stable_abi` structs passed across FFI or hashed byte-wise are explicitly zeroed or `freeze`-wrapped before escape.

### 1.3 Strict IEEE-754 Floating-Point Semantics
- **Zero Fast-Math Flags:** Emitted LLVM FP instructions (`fadd`, `fsub`, `fmul`, `fdiv`, `frem`, `fcmp`) **NEVER** carry `fast`, `nnan`, `ninf`, `nsz`, `arcp`, `contract`, or `reassoc`.
- **No Implicit Contraction:** `a * b + c` always lowers to separate `fmul` + `fadd` (`fp-contract=off`). Fused multiply-add is strictly explicit: `fma(a, b, c)` -> `@llvm.fma.f32` / `@llvm.fma.f64`.
- **IEEE 754-2018 `min`/`max`:** `min`/`max` lower to `@llvm.minimum.fN` / `@llvm.maximum.fN` (propagating NaN, ordering `-0.0 < +0.0`); `min_num`/`max_num` lower to `@llvm.minnum.fN` / `@llvm.maxnum.fN`.
- **Explicit NaN Canonicalization:** Hardware quiet-NaN payloads are preserved in hot arithmetic (0% overhead). At bit-observing boundaries (`to_bits_canonical()`, `@derive(Hash)` on floats, and differential CI mode), `CanonIr` emits `canon.nan(x)` (`f32` canonical qNaN = `0x7FC0_0000`, `f64` canonical qNaN = `0x7FF8_0000_0000_0000`):
  ```llvm
  %is_nan = fcmp uno float %x, %x
  %res    = select i1 %is_nan, float 0x7FF8000000000000, float %x
  ```
  guaranteeing bit-exact parity across x86-64, ARM64, and Tier-1/Tier-2 constant folding.

### 1.4 Explicit Atomic Memory Orderings & Fences
Every atomic op (`atomic.load`, `atomic.store`, `atomic.rmw`, `atomic.cmpxchg`, `atomic.fence`) carries an explicit ordering from `{Relaxed, Acquire, Release, AcqRel, SeqCst}`, mapped 1:1 to LLVM `{monotonic, acquire, release, acq_rel, seq_cst}`. The `CanonIr` verifier rejects invalid pairs (`Release`/`AcqRel` on load, `Acquire`/`AcqRel` on store, `failure_ord > success_ord` on `cmpxchg`, or `Relaxed` on `fence`) before LLVM emission.

---

## 2. Centralized Frontend ABI Lowering & Legalization

A single pre-codegen pass (`arvel_abi::legalize`) transforms `CanonIr` **before** LLVM IR emission so that Tier-1 and Tier-2 receive identical lowered signatures, layouts, and legal vector widths (`INV-10`, `INV-15`).

### 2.1 Struct Layout Engine (`@stable_abi` vs. Internal)
- **Internal Structs (Default):** Fields are sorted by descending alignment (tie-broken by ascending size, then declaration order) to minimize padding. Zero-sized types (ZSTs) occupy 0 bytes and are erased from ABI parameter lists. Non-zero niches (e.g., `bool` `2..255`, `Handle[T]` `tag == 0`, non-null pointers) pack `Option[T]`/`enum` discriminants.
- **`@stable_abi` Structs:** Exact C-compatible declaration order, zero reordering, zero niche packing. The verifier recursively requires every field to be `@stable_abi` (primitives, raw pointers, `Handle[T]`, `[T; N]`, or `@stable_abi` structs/C-repr enums). A `BLAKE3` ABI layout fingerprint is embedded in component headers and verified at dynamic load time.

### 2.2 Target Calling-Convention & `sret` Register Classification
Large aggregates are **never** passed or returned as raw LLVM struct values (preventing backend ABI divergence and TPDE aggregate-lowering pitfalls). `arvel_abi::legalize` explicitly classifies every parameter and return type:

| Target ABI | Small Aggregate Coercion (In Registers) | Large / Indirect Aggregate Lowering | MVS `let` / `inout` / `sink` Mapping |
|---|---|---|---|
| **SysV AMD64** *(Linux / macOS x86-64)* | `<= 16 B`: eightbyte classification (`INTEGER` -> `i64`/`{i64,i64}`, `SSE` -> `<2 x float>`/`double`, mixed -> `{i64, double}`) in `rdi`..`r9` / `xmm0`..`xmm7`. | `> 16 B` or unaligned: explicit `ptr sret(T) align(A)` hidden arg 0 (returns); `ptr byval(T)` or caller-stack pointer (params). | `inout T` -> `ptr noalias nonnull dereferenceable(S)`. `let T` -> reg if `Copy && <=16 B`, else `ptr readonly noalias`. `sink T` -> reg or caller-stack `ptr`. |
| **Win64** *(Windows x86-64)* | Exact sizes `{1, 2, 4, 8}` B -> `i8`/`i16`/`i32`/`i64` in `rcx`/`rdx`/`r8`/`r9` (`rax` return). | Sizes `{3, 5, 6, 7}` or `> 8 B`: caller-allocated stack `ptr` (params); explicit `ptr sret(T)` in `rcx` (returns, echoed in `rax`). | Same `noalias`/`readonly` pointer guarantees; `let T` by reg only for `Copy && size in {1,2,4,8}`. |
| **AAPCS64** *(Linux / macOS / Win ARM64)* | HFA (up to 4 `f32`/`f64`) -> `v0`–`v3`; other `<= 16 B` -> `i64` / `[2 x i64]` in `x0`–`x7`. | `> 16 B`: indirect `ptr` (params); explicit `ptr sret(T)` in `x8` (returns). | `let T` by reg if `Copy && (HFA \|\| <=16 B)`, else `ptr readonly noalias`. |

### 2.3 Pre-LLVM SIMD Vector Legalization (TPDE Illegal-Vector Constraint)
`TPDE-LLVM` only lowers target-native vector types (e.g., 128-bit SSE/NEON, 256-bit AVX2) and rejects arbitrary LLVM vector widths (`<3 x f32>`, `<7 x i16>`, `<16 x i64>`).
- `arvel_abi::legalize` runs **Vector Legalization** before LLVM emission:
  - Native widths (`<4 x f32>`, `<2 x f64>`, `<4 x i32>`, `<16 x i8>`, plus 256-bit on AVX2 targets) pass through directly.
  - Non-native widths are either padded to the next native width (with explicit lane masks for reductions/loads/stores) or scalarized into straight-line scalar ops with identical semantics.
  - Both Tier-1 and Tier-2 consume the identical legalized LLVM IR.

### 2.4 Zero-Boilerplate C / C++ FFI
Because `arvel_abi::legalize` implements exact SysV/Win64/AAPCS64 C ABI classification, `@stable_abi` MVS structs cross `extern "C"` boundaries directly with zero wrapper shims:
- `inout T` `<->` `T* restrict`
- `let T` (large) `<->` `const T* restrict`
- `sink T` (or small `Copy` `let T`) `<->` by-value `T`

---

## 3. Dual Back-End Pipeline & Platform Reality

### 3.1 In-Memory Single-IR Emission Pipeline
```text
AirBody -> CanonIr -> arvel_abi::legalize -> In-Memory llvm::Module* (NO .ll/.bc disk I/O)
                                                    |
                         +--------------------------+--------------------------+
                         v                                                     v
           Tier-1 (Dev / Debug)                                  Tier-2 (Release)
     TPDE-LLVM (Linux ELF: in-memory)                    LLVM PassBuilder (-O2/-O3)
     LLVM FastISel -O0 (Win/macOS V0)                  + ThinLTO Summary Bitcode (.o)
                         |                                                     |
                         v                                                     v
              Object Buffer -> .o                               Parallel ThinLTO -> Binary
```
- Bypassing textual/bitcode serialization in Tier-1 eliminates ~15–25% of frontend-to-backend overhead on large builds.

### 3.2 Honest TPDE-LLVM Platform & Feature Matrix (V0 vs. V1)

`TPDE-LLVM` is currently an **ELF-only** fast backend with **line-table debug info** and **+43–49% code-size overhead** relative to `LLVM -O2`. Arvel does not pretend TPDE natively supports COFF/PDB or Mach-O; V0 handles every gap explicitly over the **exact same legalized `llvm::Module`**:

| Target / Feature | `TPDE-LLVM` Native Status | Arvel V0 Concrete Strategy | V1 Roadmap |
|---|---|---|---|
| **Linux x86-64 & ARM64 (ELF)** | **Supported natively** (8–24x faster than `LLVM -O0`). | **Default Tier-1:** In-memory `llvm::Module` -> `TPDE-LLVM` -> ELF `.o`. | Keep as primary; upstream SIMD/DWARF improvements. |
| **Windows x86-64 (COFF / PDB)** | **NOT supported** (no COFF writer, no CodeView/PDB, incomplete Win64 SEH unwind). | **Honest V0 Fallback:** Same legalized `llvm::Module` -> **parallel per-CGU `LLVM -O0` (FastISel)** -> COFF `.o` + `lld-link` (`/DEBUG:FASTLINK`). | Add COFF/Win64 unwind backend to TPDE-LLVM (or ELF-to-COFF object converter). |
| **macOS ARM64 & x86-64 (Mach-O)** | **NOT supported** (no Mach-O writer or Apple compact unwind). | **Honest V0 Fallback:** Same legalized `llvm::Module` -> **parallel per-CGU `LLVM -O0` (GlobalISel/FastISel)** -> Mach-O `.o` + `ld-prime`. | Add Mach-O emitter to TPDE-LLVM. |
| **Debug Info (DWARF)** | Fast **line tables (`-gline-tables-only`)** + CFA unwind; lacks full variable-location `DW_OP_*` expressions. | **V0 Dev Default (`--debug=line`):** Full TPDE speed with exact file:line stack traces & breakpoints. **Per-module `--debug=full`:** Routes *only* the requested debugged module's CGUs to `LLVM -O0 -gsplit-dwarf` while keeping all other packages on TPDE-LLVM! | Expand TPDE variable-location DWARF emission. |
| **Code Size (+43–49%)** | Expected single-pass overhead vs. `LLVM -O2`. | **Explicitly accepted in Dev** (offset by Split DWARF + component dynamic linking + `mold`). Never shipped in Release (`LLVM -O2/-O3`). | N/A (inherent speed/size tradeoff). |
| **Unsupported Intrinsics** | Rejects rare intrinsics / C++ `landingpad` EH. | Arvel has **zero** exceptions (`Result`/`?`), pre-legalizes vectors, and runs a **TPDE-Subset Verifier** in CI. Any unexpected intrinsic triggers a per-function fallback to `LLVM -O0` + CI alert (never a user crash). | Expand TPDE intrinsic coverage. |

---

## 4. Linking & Edit-Compile-Run Architecture

### 4.1 Split DWARF & Platform-Native Fast Linkers (`INV-12`)
- **Split DWARF (`-gsplit-dwarf`):** Whenever full debug symbols are emitted, DWARF payload writes directly to `.dwo` sidecar files. Object files (`.o`) contain only skeleton DIEs, cutting linker disk I/O by 5–10x on 1M–10M LOC builds.
- **Native Linker Selection (Zero Custom Linker in V0 — `P-14`):**
  - **Linux:** `mold` (default), fallback `lld`.
  - **Windows:** `lld-link` (`/INCREMENTAL` + `/OPT:NOREF` in Dev; `/OPT:REF,ICF` + ThinLTO in Release).
  - **macOS:** `ld-prime` (`-ld_new`, `-no_deduplicate` in Dev).

### 4.2 Dev-Profile Component Dynamic Linking
In `dev` profile, each workspace package compiles to a dynamic component (`lib<pkg>.so` / `<pkg>.dll` / `lib<pkg>.dylib`) with compiler-hash-verified ABI boundaries:
- Editing 1 function `Body` in package `foo`:
  1. Incremental `arveld` re-runs `Body(fn)` + `Codegen(fn)` (1 CGU, ~1–5 ms via TPDE).
  2. Relinks **only** `libfoo.so` via `mold` (~20–60 ms).
  3. All other workspace `.so` components and the main driver executable are untouched (0 relink).
- In `release` profile, all packages link statically with **ThinLTO** (`-flto=thin`).

### 4.3 Clean Linker Abstraction Seam (Future V1 `wild` Incremental Drop-In)
```text
interface LinkerDriver {
    fn link_full(let self: Self, let plan: LinkPlan) -> Result[LinkOutput, LinkError];
    fn supports_incremental_delta(let self: Self) -> bool;
    fn link_delta(let self: Self, let delta: LinkDelta) -> Result[LinkOutput, LinkError];
}
```
- **V0 Implementations:** `MoldDriver`, `LldLinkDriver`, `LdPrimeDriver` (`supports_incremental_delta() == false`; passes `@response.rsp` files to avoid OS argv limits on 10M LOC builds).
- **V1 Drop-In:** `WildIncrementalDriver` (`supports_incremental_delta() == true`) patches changed CGUs directly into the output ELF binary via `arveld` without modifying `CanonIr`, `arvel_abi`, or `TPDE-LLVM`.

---

## 5. Anti-Divergence CI Verification Gate

Every compiler PR touching `AirBody`, `CanonIr`, `arvel_abi`, or codegen MUST pass all 4 mandatory CI gates:

1. **Cross-Tier & FFI ABI Matrix (`abi-cafe`-style):**
   - Synthesizes 500+ test signatures spanning primitives, ZSTs, 1..64 B structs, nested `@stable_abi` vs. internal structs, HFAs, `sret`, `let`/`inout`/`sink`, witness-table polymorphic calls, and `extern "C"` structs.
   - Compiles Caller with **Tier-1** and Callee with **Tier-2** (and reversed: Tier-2 Caller ↔ Tier-1 Callee, plus Arvel ↔ Clang C/C++), linking them together and asserting bit-exact argument and return values on Linux x86-64, Linux ARM64, Win64, and macOS ARM64.
2. **Structure-Aware Differential Fuzzer (Tier-1 vs. Tier-2 Bit-Exactness):**
   - Generates well-typed Arvel programs exercising `add.wrap`/`trap`/`sat`, `div.trap`, `shl.mask`, strict IEEE-754 + `fma` + `canon.nan`, `Arena`/`Handle` + `freeze`, `match`, and `@specialize` vs. polymorphic generics.
   - Runs every generated program under Tier-1 and Tier-2 and asserts **bit-for-bit identical stdout, memory checksum, exit code, and trap code** (`@arvel_trap_*`). Any mismatch fails CI as a P0 regression.
3. **Weak-Memory-Model Concurrency Gate (Forced Tier-2 `-O3` + ARM64):**
   - In V0, stress-tests `CanonIr` atomic primitives (`atomic.load`/`store`/`rmw`/`cmpxchg`/`fence`) **forced onto Tier-2 `-O3`** on both **x86-64 (TSO)** and **ARM64 (weakly ordered)** runners (plus ThreadSanitizer). In V1+, extends to `Shared[T]` BRC handoff, `task.scope` join visibility, `CancelToken`, and `freeze` concurrent reads. Prevents missing `Acquire`/`Release` fences from hiding behind Tier-1's unoptimized instruction ordering.
4. **Bounded Alive2 Formal Verification on Custom IR Passes:**
   - Runs **Alive2** on bounded bitwidths (`i8`, `i16`, `i32`) over every custom `CanonIr` -> LLVM optimization/lowering rule (`add.trap` range-proven `nsw`/`nuw`, `PinnedHandle` check elision, `freeze` `!invariant.load` tagging) to mathematically prove zero introduced `poison`/`undef` and exact semantic refinement.
