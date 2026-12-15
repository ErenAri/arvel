# Specification 05: Cancellation-Safe Structured Concurrency & V0 Implementation Roadmap

> **Status:** V0 Specification & Execution Plan (`GATE-5`)
> **Invariant Compliance:** Implements `INV-13` (design spec; V1+ runtime); integrates `INV-01`–`INV-15` into an executable V0 delivery and benchmark plan.
> **Prohibition Audit:** Zero violations of `P-01`–`P-15` (specifically enforces `P-14`, `P-15`).

---

## 1. Cancellation-Safe Structured Concurrency (`INV-13` — V1+ Runtime Specification)

> **V0 vs. V1+ Scope Note (`INV-13`, RL-5):** Structured concurrency (`task.scope`, `CancelToken`, cooperative task budgets) is fully specified here so V0's parser, `SyncRead` / `freeze` type rules, and calling convention stay 100% V1-compatible. Its **runtime implementation is explicitly deferred to V1+** per locked `GATE-0`.

Arvel's concurrency model eliminates the three structural failure modes of async Rust (silent future-drop corruption, cooperative scheduler starvation, and `async`/`Pin` virality) while preserving static data-race freedom.

### 1.1 Solving Async Rust's Production Failure Modes

#### (a) Eliminating Silent Future-Drop Corruption (Oxide RFD 400)
In async Rust, `select!`, `try_join!`, and parent cancellation drop in-flight `Future` state machines at arbitrary `.await` points without running asynchronous cleanup, leaving sockets, locks, or disk frames half-written.

**Arvel Rule (Mandatory Structured Join + Explicit `CancelToken`):**
- Tasks are **active structured executions** scoped to `task.scope(s) { ... }` — never passive, droppable state machines.
- **No Silent Drop:** A `task.scope` **cannot** exit (on normal return, `?` error propagation, or `select` winner completion) until every child task has run to completion or exited cooperatively and executed all LIFO `Block` destructors.
- **Explicit Cancellation Propagation:** Every scope owns an atomic `CancelToken`. Calling `s.cancel()` (or returning `Err` inside `task.try_scope`) sets the token's `cancelled` flag (`Ordering::Release`). Child tasks observe cancellation **only** at explicit cancellation points:
  1. `cancel.is_cancelled()` / `cancel.check()?` -> returns `Err(CancelError)`, unwinding cleanly via `?` and normal LIFO destructors.
  2. Cancellable I/O primitives (`read(inout buf, let cancel)?`, `sleep(dur, let cancel)?`), which abort cleanly at a protocol-safe boundary and return `Err(IoError::Cancelled)`.

```arvel
pub fn fetch_first(let urls: Slice[str], let parent_cancel: CancelToken) -> Result[Bytes, NetError] {
    task.scope(s) {
        s.link_cancel(let parent_cancel);
        let t1 = s.spawn(fn(let c: CancelToken) -> Result[Bytes, NetError] { http_get(let urls[0], let c) });
        let t2 = s.spawn(fn(let c: CancelToken) -> Result[Bytes, NetError] { http_get(let urls[1], let c) });
        let winner = s.race(sink t1, sink t2)?; // Triggers s.cancel() on loser AND waits for loser cleanup!
        Result::Ok(winner)
    } // Guaranteed: both t1 and t2 have fully exited and closed sockets before returning.
}
```

#### (b) Eliminating Cooperative Starvation & Uncancellable Compute Loops (Apache DataFusion)
Long-running CPU-bound loops (e.g., query execution, compression) starve cooperative schedulers and ignore cancellation when they contain no I/O points.

**Arvel Rule (Cooperative Task Budgets):**
- Every task maintains a fast task-local `budget: i32` counter (initialized to `1024` ticks per scheduling quantum).
- Compute loops call `task.poll_budget(let cancel)?` (or are annotated `@cancellable`, which inserts a back-edge decrement):
  ```text
  budget -= 1;
  if unlikely(budget <= 0) {
      budget = 1024;
      if cancel.is_cancelled() { return Err(CancelError); }
      task.yield_now();
  }
  ```
- **Cost:** 1 register/TLS decrement + 1 predicted-not-taken branch per iteration (~0.2% overhead), bounding tail preemption and cancellation latency to microseconds even inside pure compute kernels.

#### (c) Zero Function Coloring & Zero `Pin`
- **One Calling Convention:** There is no `async fn` and no `.await` (`P-15`). Compute, blocking I/O, and concurrent tasks use the exact same `arvel_abi::legalize` calling convention.
- **No `Pin`:** Tasks execute on real stacks (**V0:** single-threaded execution with `SyncRead`/`freeze` statically verified; **V1+:** M:N growable/pooled fiber stacks + `io_uring`/`IOCP`/`kqueue` reactor behind the identical uncolored surface API). Stack locals never move while borrowed, so `Pin` is unnecessary.

### 1.2 Static Data-Race Freedom Across `task.scope`
Every `s.spawn(...)` boundary is checked purely function-locally ([Spec 02 Section 1.4](file:///c:/projects/arvel/docs/spec/02-memory-and-type-system.md#L68-L78)):

| Ownership Pattern | Cross-`task.scope` Legality | Synchronization Cost |
|---|---|---|
| `sink x: T` where `T: Send` | **Allowed** (caller loses access immediately; child owns exclusively). | **0%** (ownership transfer) |
| `let ro: FrozenArena[T]` inside `freeze (arena as ro)` | **Allowed** (`FrozenArena[T]: SyncRead`; scope joins before `freeze` ends). | **0%** (zero locks, zero atomics) |
| `let x: T` where `T: SyncRead` (immutable parent binding) | **Allowed** (parent cannot mutate `x` while `task.scope` is active). | **0%** |
| `sink s: Shared[T]` (`T: SyncRead`) | **Allowed** (BRC seamlessly switches to atomic slow path for non-owner thread). | Atomic RMW on cross-thread clone/drop only |
| `inout x` / mutable capture of parent `var` | **REJECTED (`E-MEM-006`)** (use `sink`, `Shared[Mutex[T]]`, or `Chan[T]`). | Prevented at compile time |

---

## 2. Host Compiler Language Selection & Repository Layout

### 2.1 Host Language Decision: Rust Core + Flat-POD C++20 Codegen Bridge

| Criterion | Pure C++20/23 | Pure Rust + LLVM C-API | **Chosen: Rust Core + Thin C++20 Bridge (~1.5K LOC)** |
|---|---|---|---|
| **In-Memory `TPDE-LLVM` & `PassBuilder`** | Direct native C++20. | **Blocked:** `TPDE-LLVM` has no C API; LLVM C-API lacks full `PassBuilder`/ThinLTO. | **Direct native C++20** inside `arvel-llvm-bridge` (1 `extern "C"` call per CGU). |
| **128-Shard `InternPool` & Parallel Frontend** | Manual thread-safety; high UB risk. | Compile-time `Send`/`Sync` safety + `rayon`. | **Compile-time `Send`/`Sync` safety** across 16–64 cores. |
| **SoA Ergonomics & Velocity** | Verbose boilerplate; slower CMake iteration. | `enum`/`match`, `cargo test`, `blake3`, rapid iteration. | **High velocity** for 90% of compiler (lexer, parser, Zcu, MVS, SSA, ABI). |
| **FFI Overhead** | 0 | High (per-instruction C-API calls). | **Near-zero:** passes flat pointer-free POD `CanonIrView*` once per CGU; C++20 builds `llvm::Module` in-process and hands `llvm::Module&` directly to `TPDE-LLVM`. |

**Decision:** Implement the V0 compiler frontend, incremental query engine, MVS/type checker, Braun SSA, and ABI legalizer in **Rust (edition 2024)**, linked statically against a thin (~1,500 LOC) **C++20** `arvel-llvm-bridge` library wrapping `LLVM` and `TPDE-LLVM` in-memory.

### 2.2 Repository Layout & Build System
Orchestrated via a single `Cargo.toml` workspace (with `crates/arvel-llvm-bridge/build.rs` invoking `cmake --build` for the C++20 bridge against a pinned LLVM + TPDE-LLVM checkout):

```text
arvel/
├── Cargo.toml                      # Rust workspace root
├── docs/
│   ├── ARCHITECTURE_INVARIANTS.md  # Locked constitution (INV-01..15, P-01..15)
│   └── spec/                       # Specifications 01..05
├── crates/
│   ├── arvel-base/                 # 32-bit index newtypes, 128-shard InternPool, BLAKE3, diagnostics
│   ├── arvel-syntax/               # Fused LL(1) flap-separable lexer+parser -> SoA Ast (13 B/node)
│   ├── arvel-zir/                  # Ast -> zero-copy readv/writev Zir (9 B/inst)
│   ├── arvel-query/                # 4-unit (Layout/Type/Value/Body) Salsa Red-Green engine + arveld
│   ├── arvel-sema/                 # .arvel.api/.arvel.impl resolver, orphan rules, ConstExpr, @derive, PLDI'25 infer, MVS
│   ├── arvel-air/                  # Single-pass Braun SSA, VWT/IWT witness generics, 120 B SpecificEntry
│   ├── arvel-abi/                  # CanonIr verifier, SysV/Win64/AAPCS64 ABI + SIMD vector legalization
│   ├── arvel-llvm-bridge/          # Thin Rust FFI + cpp/ (C++20: CanonIr -> llvm::Module -> TPDE / LLVM -O3)
│   ├── arvel-link/                 # LinkerDriver trait: mold / lld-link / ld-prime, Split DWARF, dev .so/.dll
│   └── arvel-cli/                  # Unified CLI: arvel build | check | test
├── runtime/                        # Minimal V0 runtime (Arena[T] & deterministic traps; Shared[T] BRC & task.scope in V1+)
├── tests/
│   ├── syntax/                     # Positive + negative grammar/module conformance suite
│   ├── memory/                     # MVS exclusivity, yield escape, Arena/freeze tests (BRC runtime in V1+)
│   ├── abi-matrix/                 # Cross-tier (Tier-1 <-> Tier-2) & C FFI abi-cafe matrix
│   ├── diff-fuzz/                  # Structure-aware Tier-1 vs Tier-2 differential fuzzer
│   └── concurrency/                # Tier-2 -O3 ARM64/x86-64 atomic CanonIr litmus tests (task.scope/BRC in V1+)
└── bench/
    └── synth-100k/                 # Multi-language (Arvel/Rust/C++/Go) 100K LOC benchmark generator
```

---

## 3. Executable V0 Milestone Plan (M1–M4)

### Milestone Summary & Quantitative Gates

| Milestone | Core Deliverables | Negative Test Floor | Measurable Performance Gate (8-Core Baseline) |
|---|---|---|---|
| **M1: Frontend & SoA Core** | `arvel-base` (128-shard `InternPool`), `arvel-syntax` (LL(1) `flap`-separable parser -> 13 B `Ast`), `arvel-zir` (9 B `Zir` + `readv`/`writev` cache), `.arvel.api`/`.arvel.impl` header checks. | **≥ 60** syntax/lexer/header negative tests (incl. Spec 01 Cases 1–16). | Lex + parse + ZIR on 100K LOC in **≤ 150 ms** (≥ 650K LOC/s); peak RSS **≤ 120 MB**; ≥ 6x parallel scaling (1->8 cores). |
| **M2: Incremental & Memory Safety** | `arvel-query` (4-unit Salsa Red-Green + `Body`-leaf panic assertion + `ModuleApiHash` + isolated `SpecBodyHash`), `arvel-sema` (orphan rules, `ConstExpr`, `@derive`, PLDI'25 local inference, MVS exclusivity + `yield` non-escape + `freeze` locks). | **≥ 120** memory/type/module negative tests (incl. Spec 02 `V-01`–`V-05` & `R-01`–`R-10`). | Clean 100K LOC `arvel check` **≤ 800 ms**; 1-line `.arvel.impl` `Body` edit triggers **0** `.arvel.api`/downstream invalidations and re-checks in **≤ 50 ms**. |
| **M3: SSA, Generics & Tier-2 LLVM** | `arvel-air` (single-pass Braun SSA, Debug `VWT`/`IWT` witness generics, Release `@specialize` 120 B overlays + budget reading cross-module bodies ONLY from `.arvel.api`), `arvel-abi` (`CanonIr` + SysV/Win64/AAPCS64 + SIMD legalization), `arvel-llvm-bridge` Tier-2 (`LLVM -O2/-O3`), minimal V0 `runtime/` (`Arena[T]` + trap handlers). | **≥ 40** `CanonIr` verifier, `@stable_abi`, and deterministic trap (`overflow`, `div-zero`, `arena-stale`) tests. | All Spec 02 `V-01`–`V-05` run natively; mutable `Arena[T]` check overhead **≤ 6%** vs unchecked indexing; `freeze` `PinnedHandle` overhead **0%**. |
| **M4: TPDE Tier-1, Linking & 100K Gate** | `TPDE-LLVM` in-memory Tier-1 (Linux ELF; parallel `LLVM -O0` FastISel fallback on Win64/macOS/full `-g`), `--debug=line` + per-module `-gsplit-dwarf`, `mold`/`lld-link`/`ld-prime` + dev dynamic components, 4-stage Anti-Divergence CI gate. | **0** Tier-1 vs Tier-2 divergences across 10,000+ fuzzed programs; 100% pass on 500+ cross-tier ABI matrix tests. | Linux ELF Tier-1 `TPDE-LLVM` codegen **≥ 8x** faster than `LLVM -O0`; clean 100K LOC Dev build **≤ 2.5 s**; 1-line `.arvel.impl` edit + relink **≤ 250 ms** (p95). |

### Brutally Minimal V0 Deferral List (Explicitly Out of Scope Until V1+)
To guarantee V0 reaches the 4 locked `GATE-0` Exit Gates without stalling in scope creep, the following are **strictly excluded from V0**:
- **`Shared[T]` (Biased Reference Counting) runtime implementation** (type/lint compatibility in V0; runtime deferred to V1+ per locked `GATE-0` RL-5).
- **`task.scope` structured concurrency runtime, `CancelToken`, cooperative task budgets**, M:N green-stack fiber scheduler, and `io_uring`/`IOCP`/`kqueue` async I/O reactor (syntax & `SyncRead`/`freeze` type compatibility in V0; runtime deferred to V1+ per locked `GATE-0` RL-5).
- Automated PGO profile collection/ingestion and PGO-driven generic specialization (V0 supports manual `@specialize` + witness-table default).
- Remote/distributed Cloud Shake build-cache server (V0 generates deterministic `BLAKE3` trace keys locally only).
- `wild` incremental linker integration (V0 uses `mold`/`lld-link`/`ld-prime` behind `LinkerDriver`).
- Native `TPDE-LLVM` COFF/PDB (Windows) and Mach-O (macOS) object writers (V0 uses parallel `LLVM -O0` FastISel fallback on Windows/macOS and explicit full `-g`).
- Full IDE LSP (`arvel-analyzer`), `arvel fmt`, `arvel doc`, package registry, hygienic declarative macros, WASM/RISC-V targets, and formal mechanized soundness proofs.

---

## 4. 100K LOC Synthetic Benchmark Harness (`bench/synth-100k/`)

To validate Arvel's compile-time and runtime claims against Rust, C++, and Go without toy empty-function bias, `synth-100k` deterministically generates semantically equivalent 100K LOC codebases (`--loc 100000 --seed 42 --lang {arvel,rust,cpp,go}`).

### 4.1 Realistic Codebase Topology
- **Structure:** 20 packages arranged in a 4-tier dependency DAG (`L0: core` [4 pkgs] -> `L1: data/graph` [6 pkgs] -> `L2: engine/sim` [6 pkgs] -> `L3: app` [4 pkgs]), totaling **250 modules** (~400 LOC/module = 100,000 LOC):
  - **Arvel:** 250 `.arvel.api` + 250 `.arvel.impl` files (20 dynamic dev components).
  - **Rust:** 20 workspace crates / 250 `.rs` files.
  - **C++20:** 250 `.hpp` + 250 `.cpp` files (Ninja build).
  - **Go:** 20 packages / 250 `.go` files.
- **Workload Mix (Per Module, Non-Trivial):**
  - **20% Nominal Data & ADTs:** `struct`s (4–12 fields), tagged `enum`s (4–8 variants), `@derive(Eq, Hash, Clone)` / Rust `#[derive]` / C++ `std::variant`.
  - **25% Generic Algorithms & Containers:** Generic `sort`, `bsearch`, `RingBuf[T]`, `MiniMap[K, V]` instantiated across 15–30 distinct concrete types per package (directly stressing witness-table Dev compilation vs. Rust/C++ monomorphization).
  - **20% Cyclic Graph & Arena Workloads:** `Arena[Node]`/`Handle[Node]` graph build + traversal + `freeze` read-only traversal with `PinnedHandle[T]` (Arvel; parallel `task.scope` reads added in V1+) vs. generational `SlotMap`/index pool (Rust/C++) vs. slice/pointer graph (Go).
  - **25% Branch-Heavy Logic & Error Paths:** Nested `match`, `Result`/`?`, cross-module `.arvel.api` calls, disjoint field `inout` mutations.
  - **10% Deterministic Verification Driver (`main`):** Invokes every package in the DAG and prints a 64-bit checksum — CI verifies all 4 language binaries produce the **exact same checksum**.

### 4.2 Benchmark Matrix & Reporting Protocol
Run on dedicated bare-metal Linux x86-64 (8-core & 32-core profiles, fixed CPU frequency governor, warm filesystem cache, 5 measured runs reporting median & p95):

| Metric | Measurement Method | Arvel V0 Target |
|---|---|---|
| **Clean Dev Build (s)** | Wall-clock from clean `target/` (`TPDE-LLVM` + `mold` vs `cargo build` + `mold`, `clang++ -O0` + Ninja + `mold`, `go build`). | **≤ 2.5 s** (8-core); **≥ 3x** faster than Rust, competitive with Go. |
| **Clean Release Build (s)** | Wall-clock (`LLVM -O3` + `@specialize` + ThinLTO vs `cargo build --release`, `clang++ -O3 -flto=thin`, `go build`). | **≥ 2x** faster than Rust `--release` (budgeted specialization vs unbounded monomorphization). |
| **1-Line `.arvel.impl` Body Edit (ms)** | Mutate 1 constant in a leaf function in `L0: core` and `L2: engine`; measure rebuild + relink to runnable binary. | **≤ 250 ms** (p95); **0** downstream modules recompiled. |
| **Peak Compiler RSS (MB)** | `/usr/bin/time -v` max resident set size during clean 100K LOC build. | **≤ 512 MB** (pointer-free SoA + 128-shard `InternPool`). |
| **Runtime Speed & `.text` Size** | Checksum workload wall-clock (Release) + stripped `.text` bytes. | Within **±5%** of Rust/C++ `-O3` (≤ 6% on mutable arena microbenchmarks, 0% on `freeze` `PinnedHandle` reads); **≤ 60%** of Rust `.text` size. |
