# ARVEL Architecture Invariants

> **Status:** LOCKED — Single Source of Truth
> **Language:** **ARVEL** (*Arenas, Regions, Value Exclusivity, and Leaf-compilation*)
> **CLI & File Extensions:** `arvel` toolchain; `.arvel.api` (interface) and `.arvel.impl` (implementation)
> **Target Domain:** GC-free, memory-safe systems programming for massive codebases (1M–10M+ LOC)
> **Authority:** Every subsequent specification (grammar, type system, memory model, IR, codegen, linker, runtime, standard library) **MUST** conform to `INV-01` through `INV-15` and the Hard Prohibitions below. Any design proposal that contradicts an invariant is rejected by default.

---

## 1. Core Architectural Invariants (`INV-01` – `INV-15`)

### Pillar I: Memory Model (Option A + Opt-In Escape Hatch)

#### `INV-01`: Mutable Value Semantics (MVS) & Second-Class Projections (0% Runtime Overhead Core)
All ordinary values in Arvel are governed by **Mutable Value Semantics (MVS)** with strict law-of-exclusivity checking and block-local lexical regions. Parameters and projections use four explicit, statically checked passing conventions:
- `let`: immutable, non-escaping read-only borrow.
- `inout`: exclusive, in-place mutable borrow (aliasing forbidden for the duration of the call/projection).
- `sink`: explicit ownership transfer (move/consume).
- `yield`: second-class, non-storable projection (e.g., subscript/accessor projection bound strictly to a lexical region).

- **Rationale:** MVS eliminates first-class lifetime annotations (`&'a T`), viral lifetime polymorphism, and borrow-checker graph complexity while preserving zero-cost, in-place mutation and deterministic destruction.
- **Verification Criteria:**
  1. No type in the type system may contain a first-class borrowed reference or lifetime parameter.
  2. Escape analysis rejects any attempt to store a `let`, `inout`, or `yield` projection in a struct field, heap allocation, global, or return value.
  3. Generated machine code for MVS value passing and `inout` mutation incurs **0% runtime overhead** (zero hidden allocations, zero refcount ops, zero runtime alias checks).

#### `INV-02`: First-Class Generational Arenas (`Arena[T]`, `Handle[T]`) & Zero-Cost `freeze`
Cyclic graphs, parent-child trees, ECS tables, and caches are modeled with first-class, type-safe 64-bit generational arenas (`Arena[T]`) and opaque generational indices (`Handle[T]`, packing index + generation counter). Arenas support explicit read-only region freezing (`freeze`), which statically forbids any `inout` or mutation of the arena inside the frozen scope and guarantees **0% synchronization/atomic overhead** for concurrent reads across threads. Pre-freeze `Handle[T]` values **still undergo generation validation** (unless validated once into a frozen-epoch handle/slice or iterated directly over live slots), preventing silent use-after-free on handles invalidated prior to `freeze`.

- **Rationale:** Decoupling graph topology from pointer lifetimes eliminates use-after-free and iterator invalidation without GC or lifetime annotations, confining runtime safety overhead to an explicit ~3–6% generation check on mutable arena dereferences and 0% synchronization overhead (plus 0% check overhead on validated frozen-epoch handles/live-slot iterators) during frozen read-only snapshots.
- **Verification Criteria:**
  1. `sizeof(Handle[T]) == 8` bytes (64-bit generation-tagged handle); dangling handle dereference deterministically traps or returns `Option[T]`/`Result` per the accessor API—never UB.
  2. Microbenchmarks on graph/tree traversal confirm mutable arena access overhead stays within the **~3–6%** target envelope relative to raw unchecked indexing.
  3. `freeze` statically prevents mutable `inout` access to the arena while frozen, enforces generation checks on unvalidated pre-freeze `Handle[T]`s (eliding checks only for frozen-epoch validated handles/slices or live-slot iteration), and permits lock-free, zero-atomic-overhead concurrent reads.

#### `INV-03`: Opt-In Shared Ownership via Biased Reference Counting (`Shared[T]`)
Long-lived shared or cross-task data uses an explicit, opt-in `Shared[T]` container backed by **Biased Reference Counting (BRC)** (fast non-atomic operations on the owning thread, falling back to atomic operations only when shared across threads). Ordinary values never carry hidden reference counts.

- **Rationale:** Provides a clean escape hatch for genuinely shared, long-lived state without imposing global RC traffic (Perceus-everywhere) or tracing GC pauses on the 95% of code that is uniquely owned or arena-allocated.
- **Verification Criteria:**
  1. Compiler codegen emits zero RC instructions for any type that does not transitively contain `Shared[T]`.
  2. Single-threaded `Shared[T]` clone/drop paths execute without atomic `lock`/CAS instructions in the fast path (verified via disassembly/LLVM IR inspection).
  3. Function signatures fully specify ownership/borrowing effects; the compiler never synthesizes inter-procedural return-provenance summaries from function bodies.

---

### Pillar II: Syntax, Modules & Compilation Speed

#### `INV-04`: Context-Free, LL(1), `flap`-Separable Grammar with `[T]` Generics
Arvel's surface grammar is strictly **context-free**, deterministic with **single-token lookahead (LL(1))**, and satisfies **`flap` separability** so lexing and parsing can be fused into a single linear pass. Generic type arguments and parameters use square brackets `[T]`, never angle brackets `<T>`.

- **Rationale:** Eliminates lexer/parser feedback loops (e.g., C++ typedef-name ambiguity) and `<` vs. shift/comparison backtracking, enabling multi-million-LOC/sec front-end throughput and trivial parallel file parsing.
- **Verification Criteria:**
  1. Formal grammar specification passes an automated LL(1) / `flap`-separability conflict checker with **zero** shift/reduce, reduce/reduce, or lookahead > 1 conflicts.
  2. The lexer requires zero symbol-table or type-checker feedback.
  3. Parsing throughput scales linearly with file size and CPU cores with zero speculative backtracking.

#### `INV-05`: Explicit `.arvel.api` / `.arvel.impl` File Split & Hermetic Module Boundaries
Every module is explicitly partitioned into a public interface file (`.arvel.api`) and one or more implementation files (`.arvel.impl`), following the Carbon model. **`.arvel.impl` files cannot import other `.arvel.impl` files**—all cross-module dependencies must traverse `.arvel.api` boundaries. Any `@specialize` generic function intended to specialize across module boundaries **MUST** declare its body in `.arvel.api` as an opt-in inlineable API kernel; `.arvel.impl` files are **NEVER** read by downstream callers even in Release builds. Trait/interface implementations obey strict orphan rules (coherence checked locally without whole-program search).

- **Rationale:** Enforces a strict 100% compilation firewall at the filesystem and dependency-graph level across both Debug and Release builds. Editing an `.arvel.impl` file can never trigger downstream re-typechecking or Release re-specialization of dependent modules.
- **Verification Criteria:**
  1. Module resolver rejects any import targeting an `.arvel.impl` file with a hard compile error.
  2. Modifying any `.arvel.impl` file without changing its `.arvel.api` file results in **zero** downstream `.arvel.api` or `.arvel.impl` re-analysis or re-specialization in both Debug and Release builds (verified by incremental build telemetry).
  3. Cross-module `@specialize` calls target only bodies explicitly declared in `.arvel.api`; `.arvel.impl` bodies are never exposed across module boundaries.
  4. Orphan-rule checker rejects any trait/interface implementation where neither the trait nor the primary target type is defined in the current package.

#### `INV-06`: Four-Unit Incremental Analysis (`Layout`, `Type`, `Value`, `Body`) & Leaf-Only Function Bodies
Semantic analysis is decomposed into four Zig `Zcu`-style incremental units: `Layout`, `Type`, `Value`, and `Body`. **Function `Body` units MUST be strict leaf nodes in the compiler dependency graph**—no `Layout`, `Type`, or `Value` unit (and no other function's `Body`) may ever depend on the contents of a function `Body`. In V0, `const` evaluation in `Value` and `Layout` units is restricted to a pure, acyclic `ConstExpr` sub-grammar (forbidding calls to arbitrary `fn` bodies). All top-level declarations require mandatory explicit type signatures; local bidirectional level-based type inference (PLDI 2025) operates strictly inside function bodies.

- **Rationale:** Guarantees that editing a function body invalidates only that single function's `Body` unit and codegen, never cascading through the type graph, even in a 10M+ LOC monorepo.
- **Verification Criteria:**
  1. The query engine enforces a runtime assertion (and static query-layer typing) that `Layout`, `Type`, and `Value` queries cannot invoke any `Body` query.
  2. `ConstExpr` parser/evaluator rejects any call to an arbitrary `fn` body inside `Value`/`Layout` contexts.
  3. Top-level functions, constants, globals, and struct/enum fields without explicit type annotations are rejected during parsing/name resolution.
  4. Bidirectional level-based inference completes in near-linear time per function body without global constraint-graph unification across functions.

---

### Pillar III: Data-Oriented Compiler & Hybrid Generics

#### `INV-07`: Pointer-Free 32-Bit SoA IRs, Global `InternPool` & Single-Pass Braun SSA
All compiler intermediate representations (AST, SemIR, AIR) are stored as **pointer-free, 32-bit indexed Structure-of-Arrays (SoA)** tables backed by a global `InternPool` for types, constants, symbols, and canonical values. All hashing is strictly deterministic (`FxHasher` for in-memory tables; `BLAKE3` for content-addressed fingerprints/caching). SSA construction uses **single-pass Braun et al. construction** directly from SemIR/AIR, with no dominance-frontier pass.

- **Rationale:** Maximizes CPU cache locality, halves memory footprint relative to 64-bit pointer-heavy ASTs, guarantees byte-for-byte reproducible builds, and eliminates redundant CFG/dominance-tree passes.
- **Verification Criteria:**
  1. Zero heap-allocated AST/SemIR/AIR node pointers (`*Node` / `Box<Node>`) exist in the core IR data structures; all node references are typed 32-bit indices (`u32` newtypes).
  2. Two consecutive clean builds on different machines/OS threads produce identical `BLAKE3` hashes for every `InternPool` entry and emitted IR unit.
  3. SSA builder constructs valid pruned SSA in a single pass without computing dominance frontiers.

#### `INV-08`: Long-Lived Incremental Query Engine (Salsa Red-Green + Cloud Shake Traces)
The compiler is architected as a long-lived incremental query engine combining **Salsa Red-Green verification** (early-cutoff backdating + durability tiers: low/medium/high) with **Cloud Shake constructive traces** for hermetic remote/shared build caching.

- **Rationale:** Ensures sub-second edit-compile-test loops in multi-million-LOC workspaces and enables team-wide artifact sharing without rebuilding unchanged subgraphs.
- **Verification Criteria:**
  1. Re-running a query whose inputs changed semantically-equivalently (e.g., whitespace/comment edit or `.arvel.impl`-only change) backdates its revision and triggers **0** downstream recomputations.
  2. Every query records exact read dependencies sufficient to emit a deterministic constructive trace key (`BLAKE3`) for cache lookup.
  3. Durability tiers separate stdlib/third-party `.arvel.api` files from actively edited workspace `.arvel.impl` files so unchanged dependencies are skipped in O(1).

#### `INV-09`: Definition-Site Checked Hybrid Generics (Witness-Table Debug / Budgeted Overlay Release)
Generics are **definition-site type-checked** against explicit interface/trait constraints.
- **Debug/Dev builds:** Compile generic functions polymorphically once via **witness tables** (zero monomorphization; compile time scales linearly with source size, independent of instantiation count).
- **Release builds:** Default to polymorphic compilation and specialize **ONLY** `@specialize`-annotated hot kernels or PGO-selected call sites, represented via Carbon-style `<InstId, SpecificId>` overlays and bounded by a hard I-cache / code-size budget. Any `@specialize` generic intended for **cross-module** specialization MUST declare its body in `.arvel.api` (opt-in inlineable API kernel); `.arvel.impl` files are never read by downstream modules even in Release builds.

- **Rationale:** Eliminates Rust/C++'s primary compile-time and binary-bloat bottleneck (unbounded monomorphization) while retaining full C/Rust-class peak performance on hot inner loops without breaching the `.arvel.impl` compilation firewall (`INV-05`).
- **Verification Criteria:**
  1. Generic definitions with type errors are rejected even when never instantiated.
  2. Instantiating a generic function 1,000 times with distinct concrete types in a dev build emits exactly **1** compiled function body (plus witness table metadata).
  3. Release builds enforce a configurable specialization budget; exceeding the budget falls back cleanly to the polymorphic witness-table body rather than exploding compile time or I-cache footprint.
  4. Cross-module specialization never reads any `.arvel.impl` file.

---

### Pillar IV: Dual Back-End, Canonical IR & Linking

#### `INV-10`: Strict Single Canonical IR with Zero Implicit UB & No `undef`
Before lowering to LLVM IR, all code passes through a single strict **Canonical IR** with **zero implicit Undefined Behavior** and **no `undef` value**:
- Integer arithmetic is explicit: `add.wrap`, `add.trap`, `add.sat` (and equivalents for sub/mul/div/shift).
- Floating-point operations obey strict IEEE-754 semantics with explicit `fma` (no silent contraction or fast-math reassociation).
- Target ABI lowering (struct passing/return conventions, sret, alignment) and SIMD legalization are centralized in the frontend lowering pass—never duplicated across backends.

- **Rationale:** Guarantees semantic equivalence between Debug and Release builds, prevents silent miscompilations from LLVM `undef`/UB assumptions, and eliminates ABI mismatch bugs.
- **Verification Criteria:**
  1. Canonical IR verifier rejects any uninitialized/`undef` operand or untagged arithmetic op.
  2. Differential test suite running identical programs under Tier-1 (Debug) and Tier-2 (Release) produces bit-for-bit identical outputs on all defined inputs and identical traps on arithmetic overflow/OOB.
  3. Target ABI lowering is implemented in a single module consumed identically by both codegen tiers.

#### `INV-11`: Dual-Tier Codegen Over One LLVM IR (`TPDE-LLVM` Debug / `LLVM -O2/-O3` + ThinLTO Release)
Both compilation tiers consume the **exact same legalized LLVM IR**:
- **Tier-1 (Debug/Dev):**
  - **Linux x86-64 / AArch64 (ELF):** Native `TPDE-LLVM` single-pass machine-code backend targeting 8–24x faster codegen than `LLVM -O0` (default `--debug=line`).
  - **Windows (COFF/PDB), macOS (Mach-O), and explicit full-variable `-g` DWARF debug builds (V0):** Route the **exact same legalized LLVM IR** through parallel per-CGU `LLVM -O0` FastISel until native COFF/Mach-O/full-DWARF emitters land in `TPDE-LLVM` (V1).
- **Tier-2 (Release):** Standard `LLVM -O2/-O3` optimization pipeline with **ThinLTO**.

- **Rationale:** Delivers near-instant debug codegen on Linux ELF without paying the engineering and correctness tax of maintaining a second divergent IR (e.g., Cranelift CLIF), while remaining honest and divergence-free on Windows/macOS and full-variable debug builds in V0.
- **Verification Criteria:**
  1. Both Tier-1 (TPDE-LLVM and V0 FastISel fallback) and Tier-2 take the exact same legalized LLVM IR module/bitcode interface as input (zero backend-specific frontend lowering forks).
  2. Tier-1 native `TPDE-LLVM` on Linux x86-64/AArch64 ELF achieves **≥8x** faster codegen throughput than `LLVM -O0` on the 100K LOC benchmark suite.
  3. Tier-2 (`LLVM -O2/-O3` + ThinLTO) passes the full conformance and performance benchmark suites.

#### `INV-12`: Split DWARF & Platform-Native Fast Linking
Debug builds emit **Split DWARF** (`-gsplit-dwarf` / `.dwo` files) to keep linker I/O minimal, use platform-native fast linkers (**`mold`** on Linux, **`lld-link`** on Windows, **`ld-prime`** on macOS), and support **dev-profile component dynamic linking** to avoid relinking unchanged libraries. Incremental linking via `wild` is tracked as a V1 optimization.

- **Rationale:** Link time and debug-info I/O dominate incremental rebuild latency in 1M–10M+ LOC projects; leveraging battle-tested native linkers avoids the multi-year maintenance burden of a custom linker in V0.
- **Verification Criteria:**
  1. Debug builds emit split debug info by default so object/link bandwidth excludes full DWARF payload.
  2. Toolchain auto-selects `mold` / `lld-link` / `ld-prime` per host target and supports dynamic component linking in dev profiles.
  3. Zero custom binary-format/DWARF linker code exists in the V0 codebase.

---

### Pillar V: Concurrency & Retained Systems Ergonomics

#### `INV-13`: Structured Concurrency (`task.scope`) with Explicit Cancellation & Cooperative Budgets
Concurrency is **structured and colorless** via `task.scope`: every spawned task is lexically bounded by its enclosing scope and joined before the scope exits. Cancellation is **explicit and cooperative** via `CancelToken` and explicit cooperative task budgets (preemption/yield points). There is no colored `async`/`await`, no `Pin`, and no silent cancellation on future drop.

- **Rationale:** Eliminates function coloring (sync vs. async ecosystem split), self-referential `Pin` complexity, and the notorious Rust footgun of silent partial-state corruption when a future is dropped mid-execution.
- **Verification Criteria:**
  1. No task can outlive its creating `task.scope`; scope exit waits for all child tasks to reach completion or cooperative cancellation.
  2. Functions are uncolored—blocking/suspending I/O and compute share one calling convention and stack/scheduler model.
  3. Cancellation is observable only through explicit `CancelToken` checks/hooks and never silently unwinds arbitrary mid-function state.

#### `INV-14`: Algebraic Data Types, Explicit Error Propagation & Narrowly Scoped `unsafe`
Arvel retains Rust's highest-leverage correctness primitives:
- Tagged algebraic `enum` types with compiler-enforced **exhaustive `match`**.
- Standard `Result[T, E]` and `Option[T]` with `?` early-return error propagation (no exceptions).
- Narrowly scoped `unsafe { ... }` blocks for FFI, raw pointer arithmetic, and low-level runtime primitives, isolated so safe code maintains full memory safety guarantees.

- **Rationale:** Provides expressive domain modeling and explicit, zero-cost error handling while keeping the trusted computing base (TCB) auditable and localized.
- **Verification Criteria:**
  1. Non-exhaustive `match` expressions are hard compile errors.
  2. `?` operator desugars cleanly within MVS without hidden allocations or unwinding tables.
  3. Safe modules contain zero raw pointer dereferences or unchecked casts; `unsafe` blocks are statically trackable per module/package.

#### `INV-15`: Opt-In `@stable_abi` Boundaries & Unified Toolchain UX
By default, the compiler is free to reorder struct fields and optimize internal layouts. Any type or function crossing FFI, plugin, or dynamic-component ABI boundaries may opt into **`@stable_abi`**, which locks layout, alignment, and calling convention to a verified, deterministic ABI contract. Developer experience is delivered through a single unified toolchain CLI (`arvel build`, `test`, `check`, `fmt`, `doc`).

- **Rationale:** Preserves maximal layout optimization for internal code while making C FFI, dynamic dev-linking, and plugin ecosystems first-class without fragile manual `#[repr(C)]` boilerplate.
- **Verification Criteria:**
  1. `@stable_abi` types are statically verified to contain only ABI-stable fields (rejecting opaque generics or unstable layouts at compile time).
  2. Layout hash of `@stable_abi` definitions is checked across dynamic component boundaries.
  3. All core workflows (build, test, check, format, doc) operate through one consistent CLI and manifest format.

---

## 2. Hard Prohibitions

The following features, patterns, and architectural shortcuts are **permanently forbidden** (or explicitly banned in V0 where noted). Any RFC or implementation introducing them violates this constitution.

| # | Hard Prohibition | Violated Invariant(s) | What Breaks If Violated |
|---|---|---|---|
| **P-01** | **First-class lifetime-annotated references (`&'a T`)** | `INV-01`, `INV-06` | Reintroduces viral lifetime polymorphism across APIs, breaks MVS simplicity, explodes type-checker complexity, and pushes borrow-checking costs into cross-module signatures. |
| **P-02** | **Global tracing Garbage Collection (GC)** | `INV-01`, `INV-03` | Destroys deterministic latency and memory footprint guarantees, requires write barriers / safepoints / runtime metadata everywhere, and disqualifies Arvel for hard-realtime/OS/embedded systems. |
| **P-03** | **Default global reference counting (Perceus-everywhere)** | `INV-01`, `INV-03` | Injects hidden retain/release traffic into hot loops, degrades cache locality, forces atomic/sync overhead on shared graphs, and violates the 0%-overhead MVS core. |
| **P-04** | **Body-derived return-provenance summaries (Vx-style)** | `INV-03`, `INV-05`, `INV-06` | Forces callers to depend on callee function bodies to know aliasing/provenance, destroying `Body`-leaf isolation and breaking separate compilation across `.arvel.api`/`.arvel.impl` boundaries. |
| **P-05** | **Angle-bracket generics (`<T>`) or context-sensitive parsing** | `INV-04` | Breaks LL(1) determinism and `flap` separability due to `<`/`>` vs. comparison/shift ambiguity, requiring speculative backtracking or parser-to-sema feedback. |
| **P-06** | **Textual `#include` / preprocessor header inclusion** | `INV-05`, `INV-08` | Causes $O(N^2)$ re-parsing of headers, breaks hermetic module caching, destroys `.arvel.api`/`.arvel.impl` boundaries, and makes incremental invalidation coarse and fragile. |
| **P-07** | **Wildcard / scope injection (`usingnamespace`)** | `INV-05`, `INV-06` | Destroys local name-resolution determinism, creates hidden cross-module invalidation edges, and makes incremental dependency tracking brittle at 1M–10M+ LOC scale. |
| **P-08** | **Arbitrary token-stream procedural macros** | `INV-04`, `INV-06`, `INV-08` | Executes untrusted arbitrary code during parsing/expansion, breaks hermetic caching and constructive traces, destroys IDE/incremental predictability, and explodes compile times. |
| **P-09** | **Retroactive / orphan trait or interface implementations** | `INV-05`, `INV-09` | Breaks modular coherence, forces whole-program impl lookup, invalidates separate compilation of `.arvel.api` units, and creates silent diamond-dependency conflicts. |
| **P-10** | **Cross-`.arvel.impl` imports or `Body` -> non-`Body` dependency edges** | `INV-05`, `INV-06` | Turns local implementation edits into transitive rebuild cascades across the entire codebase, collapsing incremental compilation speed at 1M–10M+ LOC. |
| **P-11** | **Unbounded monomorphization (any in Debug; unbudgeted in Release)** | `INV-09` | Causes quadratic/exponential IR bloat, destroys linear debug compile times, thrashes CPU instruction caches, and bloats linker inputs. |
| **P-12** | **Maintaining a second divergent backend IR (e.g., Cranelift CLIF)** | `INV-10`, `INV-11` | Doubles lowering/ABI/SIMD maintenance surface, introduces Debug-vs-Release semantic divergence bugs, and wastes engineering budget better spent on one Canonical IR -> LLVM IR pipeline. |
| **P-13** | **Implicit UB or `undef` values in Canonical IR** | `INV-10` | Enables silent miscompilations between Tier-1 (`TPDE-LLVM`) and Tier-2 (`LLVM -O3`), undermines memory/arithmetic safety guarantees, and makes debugging optimization bugs intractable. |
| **P-14** | **Custom Zig-style `MappedFile` / custom-DWARF linker in V0** | `INV-12` | Consumes multi-year systems engineering effort across ELF/PE/Mach-O + DWARF/PDB formats before the language itself is proven, delaying V0 with zero safety benefit. |
| **P-15** | **Colored `async`/`await`, `Pin`, or silent future-drop cancellation** | `INV-13` | Splits the entire standard library and ecosystem into sync/async halves, inflicts self-referential pinning ergonomics on users, and causes silent data corruption when tasks are dropped mid-operation. |

---

## 3. V0 vs. V1 Scope Boundary

**V0 North Star:** Prove strictly (a) **end-to-end memory safety** of the core model (MVS `let`/`inout`/`sink`/`yield` + lexical regions + 64-bit `Arena[T]`/`Handle[T]` + `freeze` static mutation prevention) and (b) **100K LOC compilation speed** (clean + incremental edit-compile-link) with a clean, self-consistent vertical slice. Both `Shared[T]` (BRC) runtime and `task.scope` / `CancelToken` / cooperative-budget concurrency runtime remain **fully specified** in `INV-03`, `INV-13`, and Specs 02/05 so V0 IR/types stay V1-compatible, while their **runtime implementations are explicitly deferred to V1+**.

| Subsystem | V0 Scope (Must Ship to Prove Core Safety + 100K LOC Speed) | V1+ Scope (Explicitly Deferred) |
|---|---|---|
| **Memory Model** | Full MVS (`let`, `inout`, `sink`, `yield`) + lexical regions; 64-bit `Arena[T]`/`Handle[T]` + `freeze` static mutation prevention & validated-handle read-only safety; compile-time exclusivity & escape checker. | **`Shared[T]` (Biased Reference Counting) runtime implementation**; advanced arena allocators/pooling strategies, custom allocator traits, formal mechanized soundness proof (e.g., Coq/Lean), optional arena compaction utilities. |
| **Syntax & Modules** | Complete LL(1) `flap`-separable parser with `[T]` generics; strict `.arvel.api`/`.arvel.impl` split (incl. opt-in `.arvel.api` bodies for cross-module `@specialize`); mandatory top-level type signatures; pure acyclic `ConstExpr`; local bidirectional level-based inference (PLDI 2025); strict orphan rules. | Declarative hygienic macro system (strictly hermetic, non-token-stream), advanced module visibility/re-export ergonomics, automated migration/refactoring tools. |
| **Compiler Architecture & Incrementality** | 32-bit SoA AST/SemIR/AIR + global `InternPool` + deterministic `FxHasher`/`BLAKE3`; single-pass Braun SSA; 4-unit `Zcu` (`Layout`/`Type`/`Value`/`Body` leaf); Salsa Red-Green query engine (local incremental cache) with trace-compatible keys. | Distributed/remote **Cloud Shake** build cache server & execution, persistent on-disk incremental daemon across cold restarts, full IDE/LSP semantic server (`arvel-analyzer`). |
| **Generics** | Definition-site type checking; polymorphic witness-table compilation for Debug/Dev; manual `@specialize` hot-kernel specialization via `<InstId, SpecificId>` overlays with static size budget (cross-module bodies in `.arvel.api`). | Automated **PGO-driven** call-site specialization, profile collection/ingestion pipeline, cross-module specialization budget autotuning. |
| **Canonical IR & Codegen** | Single strict Canonical IR (no UB, no `undef`, explicit `add.wrap`/`trap`/`sat`, strict IEEE-754 + `fma`, centralized x86-64/AArch64 ABI & SIMD legalization); single LLVM IR emitter; **Tier-1 `TPDE-LLVM` on Linux ELF** (with parallel `LLVM -O0` FastISel fallback on Windows COFF/PDB, macOS Mach-O, and explicit full-variable `-g`) + **Tier-2 `LLVM -O2/-O3`**. | Native `TPDE-LLVM` COFF/PDB & Mach-O writers, full **ThinLTO** cross-package tuning, expanded SIMD target matrix (WASM, RISC-V, embedded), sanitizer integrations. |
| **Linking & Debug Info** | Split DWARF (`-gsplit-dwarf`); platform-native linkers (`mold` on Linux, `lld-link` on Windows, `ld-prime` on macOS); dev-profile component dynamic linking. | **`wild` incremental linking** integration, PDB/CodeView deep optimization for Windows debuggers, dead-code/debug-info deduplication telemetry. |
| **Concurrency** | **Design & type-level compatibility locked** (`SyncRead` / `freeze` read-only safety rules verified in V0 type checker; single-threaded execution in V0). | **`task.scope` structured concurrency runtime, `CancelToken`, cooperative task budgets**, work-stealing M:N scheduler, `io_uring`/IOCP/`kqueue` async I/O reactor under uncolored APIs, concurrency tracing hooks. |
| **Language & Toolchain UX** | Algebraic `enum` + exhaustive `match`, `Result[T, E]`/`Option[T]` + `?`, narrowly scoped `unsafe`, opt-in `@stable_abi` for C FFI/dynamic components, unified CLI (`arvel build/check/test`). | `arvel fmt`, `arvel doc`, package manager/registry, cross-compilation SDK management, stability guarantees for standard library APIs. |

### V0 Exit Gate (Quantitative Success Criteria)
V0 is complete **only** when all four gates pass on a realistic **100K LOC** Arvel benchmark codebase:
1. **Safety Gate:** 100% pass rate on the V0 memory-safety conformance suite (MVS exclusivity violations, escaping `yield` projections, use-after-`sink`, dangling `Handle[T]` traps, and `freeze` static mutation-prevention & read-only safety).
2. **Clean Build Speed Gate:** Debug clean build on Linux x86-64/AArch64 ELF (native `TPDE-LLVM` + Split DWARF + `mold`) completes at **≥8x** faster codegen than `LLVM -O0` with linear scaling across generic instantiations (Windows/macOS and full-variable `-g` debug builds route the exact same legalized LLVM IR through parallel `LLVM -O0` FastISel in V0).
3. **Incremental Edit Gate:** Modifying a single function `Body` in an `.arvel.impl` file triggers **0** downstream `Layout`/`Type`/`Value` recomputations and completes incremental rebuild + relink in **sub-second** time.
4. **Semantic Equivalence Gate:** Tier-1 (`TPDE-LLVM` / `LLVM -O0`) and Tier-2 (`LLVM -O2/-O3`) produce bit-for-bit identical results across the entire differential test suite.

---

## 4. Governance & Amendment Protocol

1. **Citation Requirement:** Every subsequent specification document (`docs/spec/01-grammar-and-modules.md`, `docs/spec/02-memory-and-type-system.md`, `docs/spec/03-compiler-ir-and-generics.md`, `docs/spec/04-codegen-abi-and-linking.md`, and `docs/spec/05-concurrency-and-v0-roadmap.md`) must include an **"Invariant Compliance"** header listing the `INV-XX` invariants it implements and verifying zero violations of `P-01` through `P-15`.
2. **No Silent Drift:** If an implementation detail appears to require relaxing an invariant (e.g., adding a lookahead token, introducing a `Body` dependency, or adding a backend workaround), implementation **must stop** and escalate.
3. **Amendment Bar:** Modifying or waiving any `INV-XX` or `P-XX` rule requires a written Architecture Decision Record (ADR) demonstrating (a) why the invariant is mathematically or practically impossible as stated, (b) the exact impact on 10M LOC compile time and memory safety, and (c) explicit sign-off before any spec or code change.
