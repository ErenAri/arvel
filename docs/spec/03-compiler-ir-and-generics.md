# Specification 03: Data-Oriented Compiler IR, Incremental Query Engine, SSA, and Hybrid Generics

> **Status:** V0 Specification (`GATE-3`)
> **Invariant Compliance:** Implements `INV-06`, `INV-07`, `INV-08`, `INV-09`; interoperates with `INV-01`–`INV-05`, `INV-10`–`INV-12`.
> **Prohibition Audit:** Zero violations of `P-01`–`P-15` (specifically enforces `P-08`, `P-10`, `P-11`).

---

## 1. Pointer-Free Data-Oriented Memory Layouts

All compiler IRs are strictly **pointer-free** (`INV-07`): zero heap-allocated AST/IR nodes, zero `Box<T>`/`Rc<T>`, zero 64-bit internal pointers. Every reference is a typed 32-bit index newtype into contiguous Structure-of-Arrays (SoA) tables.

### 1.1 Canonical 32-Bit Index Types & Sentinels
```text
type TokenId    = u32;  // Index into TokenList
type NodeId     = u32;  // Index into Ast SoA arrays
type ZirInstId  = u32;  // Index into per-file Zir SoA arrays
type AirInstId  = u32;  // Index into per-Body Air SoA arrays
type InternId   = u32;  // Bit 31: 0=Global [shard:7 | slot:24], 1=WorkerLocal [local:31]
type TypeId     = InternId;
type NameId     = InternId;
type ConstId    = InternId;
type DeclId     = u32;  // Module-scoped declaration index
type BlockId    = u32;  // Basic block index inside a Body
type SpecificId = u32;  // Index into Release specialization overlay table
type ExtraIdx   = u32;  // Offset into flat u32 overflow slab

const NONE:  u32 = 0xFFFF_FFFF; // Absent optional index
const ERROR: u32 = 0xFFFF_FFFE; // Poison index for non-cascading error recovery
```
Built-in primitives (`unit`, `bool`, `i8`..`i64`, `u8`..`u64`, `isize`, `usize`, `f32`, `f64`, `char`, `str`, `never`) occupy fixed pre-interned indices `0..31` in Shard `0`, enabling `O(1)` primitive checks (`id < 32`) with zero memory loads.

### 1.2 (a) SoA Parse Tree / AST (`MultiArrayList` Layout)
Per source file, allocated from a single arena slab and freed in `O(1)`:

```text
struct TokenList {              // Exact: 5 bytes / token
    tags:   []u8,               // 1 B: TokenTag enum
    starts: []u32,              // 4 B: UTF-8 byte offset in source buffer
}                               // (Token lengths recomputed lazily only on diagnostic/intern)

struct Ast {                    // Exact: 13 bytes / node (+ ~4 B avg extra_data)
    tags:        []u8,          // 1 B: AstNodeTag (<= 256 variants)
    main_tokens: []TokenId,     // 4 B: Primary token (span reconstructed lazily)
    lhs:         []u32,         // 4 B: Left NodeId or ExtraIdx start
    rhs:         []u32,         // 4 B: Right NodeId or ExtraIdx count/end
    extra_data:  []u32,         // Flat slab for variable-arity lists (params, fields, arms)
}
```
- **Cache Locality:** Scanning `Ast.tags` inspects **64 nodes per 64 B L1 cache line**. A 1,000-LOC file (~6,000 tokens, ~3,000 nodes) consumes ~30 KB (`TokenList`) + ~39 KB (`Ast`) + ~12 KB (`extra_data`) = **~81 KB**, fitting entirely inside a single CPU core's L2 cache (256 KB–1 MB).

### 1.3 (b) Thread-Safe Sharded `InternPool` (16–64 Core Scaling)
To prevent global lock contention while preserving bit-for-bit determinism (`INV-07`), `InternPool` uses a **two-tier worker-local + 128-shard lock-striped** design:

```text
Global InternId (32-bit, bit 31 == 0):
  [ 0 (1b) | shard_id (7b: 0..127) | slot_idx (24b: 0..16,777,215) ]
Worker-Local InternId (32-bit, bit 31 == 1):
  [ 1 (1b) | local_slot (31b) ]  // Exists only during parallel pass; remapped on commit
```

```text
struct InternShard {            // 64-byte cache-line padded (zero false sharing)
    write_lock:  Mutex,         // Acquired ONLY on cache miss / batch commit
    index:       OpenTable,     // (fx_hash64 -> slot_idx), linear probing, load <= 0.70
    len:         AtomicU32,     // Published slot count (Release store / Acquire load)
    // Append-only chunked pages (65,536 entries/chunk; max 256 chunks -> 16.7M/shard):
    // Readers NEVER acquire write_lock to dereference any committed InternId!
    tags:        [AtomicPtr<[u8; 65536]>; 256],     // 1 B / entry (InternTag)
    payload:     [AtomicPtr<[u32; 65536]>; 256],    // 4 B / entry (inline data or ExtraIdx)
    blake3_lo:   [AtomicPtr<[u64; 65536]>; 256],    // 8 B / entry (low 64b of structural BLAKE3)
    extra:       ChunkedSlab<u32>,                  // Variable-length type args / const bytes
    strings:     ChunkedSlab<u8>,                   // Deduplicated UTF-8 string bytes
}

struct InternPool {
    shards: [CachePadded<InternShard>; 128],        // Selected by (fx_hash64 >> 57) & 0x7F
}
```

**Synchronization & Determinism Protocol:**
1. **Lock-Free Reads:** Once `slot_idx < shard.len.load(Acquire)`, reading `tags`, `payload`, `extra`, and `strings` requires **zero locks** and **zero atomics** (chunks are immutable once populated and never reallocated/moved).
2. **Thread-Local Fast Path (`LocalInterner`):** During parallel `Zir` lowering and `Body` type checking, each worker thread interns new strings/types/constants into a private `LocalInterner` with **zero synchronization**.
3. **Batch Commit:** When a task finishes (or flushes), it groups new local entries by `shard_id = (fx_hash64 >> 57) & 0x7F` and acquires each touched shard's `write_lock` **once per batch** (amortizing lock cost over hundreds of entries across 128 independent shards).
4. **Order-Independent Reproducibility:** Because concurrent workers may assign different `slot_idx` values across runs, **no `BLAKE3` cache hash or `ModuleApiHash` ever hashes a raw `InternId` integer**. Hashes always combine structural tags and canonical `blake3_lo`/full-`BLAKE3` digests.

### 1.4 (c) Untyped Per-File IR (`Zir` — Zero-Copy `readv`/`writev`)
Lowered per `.arvel.api`/`.arvel.impl` file in parallel directly from `Ast` (no cross-module type lookup):

```text
struct ZirHeader {              // Exact: 64 bytes (8-byte aligned POD)
    magic:          [u8; 4],    // "ARVZ"
    format_version: u32,
    source_blake3:  [u8; 32],   // Input file content hash
    inst_count:     u32,
    extra_len:      u32,
    strings_len:    u32,
    src_map_len:    u32,
    body_blake3_lo: u64,        // Fast integrity/backdate digest
}

struct Zir {                    // Exact: 9 bytes / instruction (+ ~4 B avg extra)
    tags:    []u8,              // 1 B: ZirTag
    data:    []u64,             // 8 B: Packed (u32, u32) operands or inline literal
    extra:   []u32,             // Overflow operands & block instruction ranges
    strings: []u8,              // File-local string literals / identifiers
    src_map: []u32,             // Lazy token offsets (loaded only for diagnostics/DWARF)
}
```
- **Zero-Copy Persistence:** All 5 arrays are flat POD with relative `u32` indices. Saving to disk uses a single `writev()` scatter-gather syscall (`[header, tags, data, extra, strings, src_map]`). Loading uses `mmap()` or a single `readv()` — **0 bytes parsed, 0 pointer fixups**.

### 1.5 (d) Typed Per-Function IR (`SemIR` / `AIR`)
Produced strictly per `Body` leaf unit after bidirectional type inference, MVS exclusivity checking, and Braun SSA construction:

```text
struct AirBody {                // Exact: 16 bytes / instruction (4 insts / 64 B L1 line)
    tags:     []u8,             // 1 B: AirTag (add.wrap, add.trap, add.sat, fma, phi, call...)
    flags:    []u8,             // 1 B: OverflowMode | MemOrder | NoAlias | InvariantLoad
    aux:      []u16,            // 2 B: Small immediate / param index / field index
    types:    []TypeId,         // 4 B: Resolved InternPool TypeId
    op1:      []AirInstId,      // 4 B: First SSA operand or ExtraIdx
    op2:      []AirInstId,      // 4 B: Second SSA operand or count
    extra:    []u32,            // Call arg lists, phi (BlockId, AirInstId) pairs, switch cases
    blocks:   []AirBlock,       // 16 B/block: { start: u32, len: u32, pred_start: u32, pred_len: u32 }
}
```
- **Byte-Size Summary:**

| Representation | Bytes / Element | Elements / 64 B L1 Line (hot tag scan) | Lifetime |
|---|---|---|---|
| `TokenList` | **5 B** | 64 tags / 16 starts | Freed after `LowerZir` |
| `Ast` | **13 B** (+4 B extra) | 64 tags / 16 ids | Freed after `LowerZir` |
| `Zir` | **9 B** (+4 B extra) | 64 tags / 8 data | Zero-copy cached per file |
| `AirBody` | **16 B** (+4 B extra) | 64 tags / 16 types | Per-function leaf; freed after LLVM emit |

---

## 2. Four Analysis Units & Incremental Query Engine

### 2.1 Strict Dependency DAG (`Body` Leaf Partition)
```text
                  +-----------------------+     +------------------------+
                  | SourceFile(.arvel.api)|     | SourceFile(.arvel.impl)|
                  +-----------+-----------+     +-----------+------------+
                              |                             |
                       ParseAst / LowerZir           ParseAst / LowerZir
                              |                             |
            +-----------------+-----------------+           |
            v                 v                 v           |
      +-----------+     +-----------+     +-----------+     |
      |   Type    |<--->|   Value   |<--->|  Layout   |     | <-- .arvel.api units ONLY
      +-----+-----+     +-----+-----+     +-----+-----+     |     (DAG; cycles rejected)
            |                 |                 |           |
            +-----------------+-----------------+           |
                              |  (ModuleApiHash;            |
                              |   SpecBodyHash isolated     |
                              |   for Release @specialize)  |
                              v                             v
                  +-------------------------------------------+
                  |         Body(FnId)  [STRICT LEAF]         | <-- ZERO outgoing edges
                  +---------------------+---------------------+     to any Type/Layout/
                                        |                           Value/Body unit!
                                        v
                  +-------------------------------------------+
                  |    Codegen(FnId, SpecificId?) -> .o       |
                  +-------------------------------------------+
```
- **Hard Invariant Enforcement (`INV-06`):** The query engine maintains a thread-local `QueryKind` stack. Calling `query(Body(fn_id))` while any frame on the stack is `Type`, `Layout`, `Value`, or `Body` triggers an immediate internal compiler panic (`ICE: Body-leaf invariant violated`).
- **Isolated `SpecBodyHash(FnId)`:** Per locked [Spec 01 Section 3.2](file:///c:/projects/arvel/docs/spec/01-grammar-and-modules.md), opt-in `@specialize` bodies placed in `.arvel.api` are hashed separately into `SpecBodyHash(FnId)` (excluded from `ModuleApiHash`) and queried ONLY by Release-mode specialization codegen units.

### 2.2 Salsa Red-Green + Cloud Shake Constructive Traces (Long-Lived Daemon `arveld`)

Each memoized query cell in `arveld`:
```text
struct MemoCell<V> {
    value:        V,
    value_blake3: [u8; 32],         // Canonical structural hash (for backdating & traces)
    changed_at:   Revision,         // Last revision where value_blake3 actually changed
    verified_at:  Revision,         // Last revision where deps were confirmed clean
    durability:   Durability,       // Low (.arvel.impl) | Medium (workspace .arvel.api) | High (stdlib/deps)
    deps:         SmallVec<[DepEdge; 8]>, // Ordered (QueryKey, observed_blake3)
}
```

1. **Durability Short-Circuit (O(1) Skip):** `arveld` tracks `last_changed[Durability]` (3 monotonic `u64`s). Before walking `cell.deps`, if `cell.verified_at >= last_changed[cell.durability]`, `cell` is immediately **Green** in O(1) — skipping the entire stdlib and third-party dependency graph on every keystroke.
2. **Red-Green Verification & Backdating:**
   ```text
   verify_or_compute(key, curr_rev):
     cell = table.get(key)
     if cell.verified_at == curr_rev: return Green(cell)
     if cell.verified_at >= last_changed[cell.durability]:
         cell.verified_at = curr_rev; return Green(cell)
     dirty = false
     for (dep_key, _) in cell.deps:          // Strict recorded order (prevents phantom cycles)
         dep_cell = verify_or_compute(dep_key, curr_rev)
         if dep_cell.changed_at > cell.verified_at:
             dirty = true; break
     if !dirty:
         cell.verified_at = curr_rev; return Green(cell)
     // Recompute locally (or check Cloud Shake remote trace first)
     (new_val, new_deps, new_hash) = execute_or_fetch_trace(key)
     if new_hash == cell.value_blake3:       // EARLY-CUTOFF BACKDATING!
         cell.verified_at = curr_rev
         cell.deps = new_deps
         return Green(cell)                  // changed_at stays OLD! Downstream stays Green!
     cell.value = new_val; cell.value_blake3 = new_hash
     cell.changed_at = curr_rev; cell.verified_at = curr_rev
     cell.deps = new_deps
     return Red(cell)
   ```
3. **Cloud Shake Constructive Traces (Shared CI / Team Cache):**
   - For heavy queries (`LowerZir`, `Body`, `Codegen`), `arveld` records a **Constructive Trace**:
     `Trace = { primary_key: BLAKE3(query_kind || canonical_symbol), dep_checks: [(DepKey, DepValueBlake3)], artifact_hash: BLAKE3(output) }`.
   - On a local cache miss (e.g., clean CI checkout or branch switch), `arveld` queries the shared CAS for traces matching `primary_key`. If any trace's `dep_checks` match the current local Red-Green `value_blake3` hashes, `arveld` fetches the pre-built `Zir`/`Air`/`.o` artifact directly in O(network RTT) without re-running semantic analysis or LLVM!

### 2.3 Exact Invalidation Proofs for 4 Concrete Edit Scenarios

| Edit Scenario | Re-Executed Queries | Backdated (Early Cutoff) | Downstream Modules Invalidated |
|---|---|---|---|
| **1. Comment / whitespace edit in `foo.arvel.impl`** | `ParseAst(foo.arvel.impl)`, `LowerZir(foo.arvel.impl)` | `LowerZir(foo.arvel.impl)` (semantic `Zir` hash excludes comments/spans) | **0** (`0` `Body`, `0` `Codegen`, `0` Link) |
| **2. Function body edit (`fn bar` in `foo.arvel.impl`)** | `ParseAst(foo.arvel.impl)`, `LowerZir(foo.arvel.impl)`, `Body(foo::bar)`, `Codegen(foo::bar)`, component relink | All sibling `Zir` decl ranges in `foo.arvel.impl`; `ModuleApiHash(foo)` never touched | **0** in both Debug & Release (`0` `.arvel.api`, `0` sibling `Body`, `0` downstream callers) |
| **3. Adding `pub fn helper(...)` to `struct S` in `foo.arvel.api`** | `ParseAst(foo.arvel.api)`, `LowerZir(foo.arvel.api)`, `Type(S::helper)`, `ModuleApiHash(foo)` | `Layout(S)` unchanged; downstream `Body`s that resolve `S` methods re-verify name lookup and backdate if no name collision | **0** `Layout` invalidations; **0** downstream `Codegen` |
| **4. Changing field `x: i32` -> `x: i64` in `pub struct S` (`foo.arvel.api`)** | `Layout(S)`, `Type(S.x)`, `ModuleApiHash(foo)`, plus **only** downstream `Layout(T)` embedding `S` by value & `Body`/`Codegen` reading `s.x` or passing `S` by value | `Layout(Handle[S])` (always 8 B) & `Layout(Arena[S])` (always pointer-sized SoA header) **backdate**! Unrelated modules untouched. | Strictly `O(direct value-consumers of S)`; **0** for `Handle[S]` consumers & unrelated modules |

---

## 3. Single-Pass Braun SSA Construction (CC 2013)

`SemIR` lowers directly into minimal pruned SSA `AirBody` in **one linear forward pass** — zero CFG dominance-tree computation, zero dominance-frontier pass, zero `alloca`+`mem2reg` roundtrip (`INV-07`).

### 3.1 MVS Synergy
Because Arvel has no first-class references (`&'a T`), ordinary local `var` bindings are **pure SSA values** by default. Only variables passed as `inout` to non-inlined calls or addressed inside `unsafe` materialize a stack slot (`air.stack_alloc`); all other locals live exclusively in Braun SSA registers.

### 3.2 Core Algorithm
```text
struct SsaBuilder {
    current_def:     DenseMap<(VarId, BlockId), AirInstId>,
    sealed_blocks:   BitSet,
    incomplete_phis: DenseMap<BlockId, SmallVec<[(VarId, AirInstId); 4]>>,
    air:             AirBody,
}

fn write_variable(var: VarId, block: BlockId, val: AirInstId) {
    current_def[(var, block)] = val;
}

fn read_variable(var: VarId, block: BlockId) -> AirInstId {
    if let Some(val) = current_def.get((var, block)) { return val; }
    return read_variable_recursive(var, block);
}

fn read_variable_recursive(var: VarId, block: BlockId) -> AirInstId {
    let val = if !sealed_blocks.contains(block) {
        // Unsealed loop header: place an incomplete phi; resolve on seal_block()
        let phi = air.emit_incomplete_phi(block, var.ty);
        incomplete_phis[block].push((var, phi));
        phi
    } else if air.preds(block).len() == 1 {
        // Single predecessor: no phi needed
        read_variable(var, air.preds(block)[0])
    } else {
        // Multiple predecessors: insert phi first to break cyclic reads
        let phi = air.emit_phi(block, var.ty);
        write_variable(var, block, phi);
        add_phi_operands(var, phi)
    };
    write_variable(var, block, val);
    return val;
}

fn add_phi_operands(var: VarId, phi: AirInstId) -> AirInstId {
    for pred in air.preds(air.block_of(phi)) {
        air.phi_add_incoming(phi, pred, read_variable(var, pred));
    }
    return try_remove_trivial_phi(phi);
}

fn try_remove_trivial_phi(phi: AirInstId) -> AirInstId {
    let mut same: AirInstId = NONE;
    for (_, op) in air.phi_operands(phi) {
        if op == same || op == phi { continue; }   // Unique value or self-reference
        if same != NONE { return phi; }            // Non-trivial: >= 2 distinct operands
        same = op;
    }
    if same == NONE { same = air.emit_unreachable_trap(phi.ty); } // Never emit `undef` (INV-10)!
    let users = air.replace_all_uses_and_delete(phi, same);
    for u in users {
        if air.is_phi(u) { try_remove_trivial_phi(u); }
    }
    return same;
}

fn seal_block(block: BlockId) {
    for (var, phi) in incomplete_phis.take(block) {
        add_phi_operands(var, phi);
    }
    sealed_blocks.insert(block);
}
```
- **Zero `undef` Guarantee (`INV-10`):** Standard Braun et al. substitutes `Undef` when `same == NONE` (unreachable cycle). Arvel strictly forbids `undef` and emits `air.unreachable_trap` instead.
- **On-the-Fly Constant Folding:** `air.emit_binop(op, lhs, rhs)` checks if both `lhs` and `rhs` are `InternPool` constants before appending an instruction; constant `cond_br(true, t_blk, f_blk)` lowers directly to `br(t_blk)` without creating `f_blk`'s predecessor edge, pruning dead phis immediately.

---

## 4. Checked Hybrid Generics Architecture (`INV-09`)

### 4.1 Definition-Site Type Checking
Every generic declaration `pub fn sort[T: Ord](inout slice: Slice[T])` is type-checked **once** at its definition site:
- `T` is treated as a rigid abstract type parameter inside `Body(sort)`.
- Method/operator lookups on `T` resolve exclusively against `T`'s declared interface bounds (`Ord`) plus universal value operations (`size`, `align`, `move`, `drop`).
- Missing bounds or type errors fail at the definition site even with **0** callers.

### 4.2 Debug / Dev Lowering: Polymorphic Witness-Table ABI (Zero Monomorphization)
In Debug/Dev builds, every generic function compiles into **exactly one** polymorphic function body (`O(LOC)` compile time, completely independent of instantiation count).

#### Static Witness Tables (Read-Only `.rodata`, Emitted Once Per Concrete Type / Impl)
```text
@stable_abi
struct ValueWitness {               // 40 bytes static rodata per concrete TypeId
    size:      usize,               // sizeof(T)
    align:     usize,               // alignof(T)
    stride:    usize,               // aligned array stride
    move_init: fn(*var u8, *var u8),// dst, src -> moves T without copying if trivial memcpy
    drop_fn:   Option[fn(*var u8)], // null for trivial/Copy types (0-cost skip)
}

// Per (ConcreteType, Interface) pair:
struct InterfaceWitness_<Iface> {
    vwt:         *const ValueWitness,
    super_iwts:  [*const u8; N_SUPER],
    methods:     [*const u8; N_METHODS], // Canonical .arvel.api declaration order
}
```

#### Polymorphic Calling Convention
```arvel
// Source signature:
pub fn sort[T: Ord](inout slice: Slice[T])

// Lowered Debug/Dev AIR & LLVM signature:
fn sort__poly(
    slice_ptr: *var u8,
    slice_len: usize,
    vwt_T:     *const ValueWitness,
    iwt_T_Ord: *const InterfaceWitness_Ord,
)
```
- Local temporaries of abstract type `T` allocate `vwt_T.size` bytes on the stack via dynamic `alloca` aligned to `vwt_T.align` (single SP adjustment).
- Comparisons invoke `iwt_T_Ord.methods[CMP_IDX](elem_a, elem_b)` via 1 indirect call.
- **Invariant Check:** Instantiating `sort` with 1,000 concrete types emits **1** function body (`sort__poly`) + static witness tables.

### 4.3 Release Lowering: Carbon-Style `<InstId, SpecificId>` Overlays & Budget

Release builds default to `fn__poly` and specialize **ONLY**:
1. Functions/call sites annotated `@specialize` (V0), OR
2. PGO-identified hot `(FnId, ConcreteTypeArgs)` edges (V1).

**Cross-Module `.arvel.api` Firewall (`INV-05`, `INV-09`):**
Cross-module specialization reads generic bodies **exclusively** from opt-in `@specialize` kernels declared inside `.arvel.api` (keyed by isolated `SpecBodyHash(FnId)`). Downstream modules **NEVER** read `.arvel.impl` files even in Release builds; `@specialize` generics whose bodies remain in `.arvel.impl` specialize only for same-module call sites.

#### Lightweight Specialization Overlay (`SpecificEntry` — 120 Bytes)
Instead of cloning the generic function's AST/SemIR/AIR per instantiation, Arvel allocates a **120-byte `SpecificEntry`** referencing the single shared `AirBody`:

```text
struct SpecificEntry {                  // Exact: 120 bytes / instantiation
    generic_fn:     DeclId,             //   4 B: Target generic function
    type_args:      ExtraIdx,           //   4 B: Concrete InternPool TypeId slice
    witness_args:   ExtraIdx,           //   4 B: Concrete VWT/IWT symbol slice
    eval_types:     ExtraIdx,           //   4 B: Cached substituted TypeIds for polymorphic insts
    code_size_est:  u32,                //   4 B: Estimated emitted machine-code bytes
    priority_flags: u32,                //   4 B: @specialize(always) | @specialize | PGO
    pgo_weight:     u64,                //   8 B: Dynamic call weight (0 in V0; PGO in V1)
    spec_blake3:    [u8; 32],           //  32 B: Canonical deduplication & ThinLTO symbol hash
    inline_map:     [(u32, u32); 7],    //  56 B: Inline sparse overrides (AirInstId -> TypeId/Callee)
}                                       // Total = 4*6 + 8 + 32 + 56 = 120 bytes
```
- During LLVM IR emission of `(FnId, SpecificId)`, the emitter iterates the **single shared `AirBody`** and resolves polymorphic operands via `resolve(inst_id, specific_id)` in O(1). Zero IR tree cloning!

#### Hard Code-Size / I-Cache Budget
- Every release build enforces a configurable specialization budget:
  `budget_bytes = max(256 KiB, 0.15 * base_polymorphic_text_bytes)` (overridable via `--spec-budget=<bytes>`).
- Candidate `SpecificEntry` records are sorted deterministically by:
  1. `@specialize(always)` (hard-pinned hot kernels),
  2. `@specialize` / PGO score (`pgo_weight / max(code_size_est, 16)`),
  3. Tie-breaker: lexicographic `spec_blake3` (deterministic builds).
- Specializations are emitted until `used_bytes + entry.code_size_est > budget_bytes`. Any remaining call sites transparently route to `fn__poly` — preventing exponential binary bloat and I-cache thrashing.

#### Witness Devirtualization Rules
1. **Specialized Emission (`<FnId, SpecificId>`):**
   - `vwt_T.size`, `vwt_T.align`, and `vwt_T.stride` fold to compile-time integer constants; dynamic `alloca` lowers to fixed static stack slots or SSA registers.
   - `vwt_T.drop_fn == null` eliminates destructor calls completely.
   - `iwt_T_Iface.methods[k]` resolves directly to the concrete static symbol (e.g., `i32__Ord__cmp`), enabling full LLVM inlining, loop unrolling, and SIMD auto-vectorization.
2. **Polymorphic Call-Site Devirtualization:**
   - When a caller invokes a small polymorphic function (`<= 16` AIR instructions) with constant `VWT`/`IWT` globals, Tier-2 LLVM inlines the witness pointers and devirtualizes the indirect call without requiring an explicit `SpecificEntry`.
