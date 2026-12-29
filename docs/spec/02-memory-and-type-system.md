# Specification 02: Memory Model, Exclusivity, Generational Arenas, and Local Type Inference

> **Status:** V0 Specification (`GATE-2`)
> **Invariant Compliance:** Implements `INV-01`, `INV-02`, `INV-03` (design spec; V1+ runtime), `INV-06`; interoperates with `INV-04`, `INV-05`, `INV-09`, `INV-10`, `INV-13`, `INV-14`, `INV-15`.
> **Prohibition Audit:** Zero violations of `P-01`–`P-15` (specifically enforces `P-01`, `P-02`, `P-03`, `P-04`, `P-10`).
> **Parallelism Guarantee:** Every static check in this specification operates strictly on a single function `Body` + imported `.arvel.api` signatures. Zero inter-procedural body inspection, zero whole-program alias analysis, 100% thread-parallelizable per function.

---

## 1. Mutable Value Semantics (MVS) & Parameter Conventions

### 1.1 Function-Local Place State Lattice
Within a function `Body`, every local binding or parameter root `x` and its derived access paths `π` are tracked in a flow-sensitive, function-local abstract state `Σ : Place -> State`:

```text
State ::= Uninit                        // Declared or moved-out; cannot read/borrow/drop
        | Owned(mutability: Let | Var)  // Exclusively owned and initialized
        | PartialMoved(moved_fields)    // Struct with a subset of fields Moved
        | Borrowed(region: R, mode: Read | Write | Frozen)
```

- **Copy Types:** Primitives (`bool`, integers, floats, `char`), raw pointers, `Handle[T]`, and `@derive(Copy)` aggregates implement `Copy`. Consuming a `Copy` place via `sink` performs a bitwise copy and leaves the source place in `Owned`.
- **Move Types (Default):** All other types (including `Arena[T]`, `Shared[T]`, `Vec[T]`, user structs without `Copy`) transfer ownership on `sink`, transitioning the source place from `Owned` to `Uninit` (or `PartialMoved` for struct fields).

### 1.2 Formal Semantics of `let`, `inout`, `sink`, and `yield`

| Convention | Caller Requirement | Caller Effect After Call | Callee View & Exit Obligation | Lowered ABI (0% Overhead) |
|---|---|---|---|---|
| `let x: T` | Place `p` is `Owned` or `Borrowed(_, Read\|Frozen)`. No overlapping `Write` access active. | `p` returns to prior state immediately on call return. | Read-only value. Cannot pass as `inout` or `sink` (unless `T: Copy`). | Register value (small `Copy`) or `const T*` (`readonly noalias`). |
| `inout x: T` | Place `p` is `Owned(Var)` or an `inout` param. **Exclusive:** no overlapping `Read`, `Write`, or `Frozen` access active. | `p` remains `Owned(Var)` with callee's in-place mutations visible. | Mutable place. May temporarily `sink` `x` internally, **MUST** leave `x` in `Owned` on every normal exit path (`E-MEM-002`). | Exclusive pointer `T*` (`noalias nonnull dereferenceable`). |
| `sink x: T` | Place `p` is `Owned(_)`. No active borrows on any overlapping path. | If `T: Copy`, `p` stays `Owned`. Else `p -> Uninit` (subsequent use is `E-MEM-001`). | Full ownership (`Owned(Var)` if bound mutably, else `Owned(Let)`). Callee drops `x` unless re-sunk/returned. | By-value register or caller-to-callee stack transfer; zero runtime refcount. |
| `yield fn -> mode T` | Same as `let`/`inout`/`sink` on parameters. | Returns a **second-class projection** (not a first-class value) bound strictly to the caller's lexical region `R`. | Body must execute `yield mode expr;` where `expr` is derived solely from `let`/`inout` params (never locals). | Inlined / stack-projected address (`T*` or `const T*`) with lexical cleanup continuation. |

**Signature-Only Source Provenance for `yield fn` (Zero Callee-Body Inspection):**
When a caller invokes `yield fn f(p_1, ..., p_k) -> ret_mode T`:
- If `ret_mode == let`: the resulting projection holds a `Read` borrow on **all** `let` and `inout` arguments passed to `f` until the projection's lexical region ends.
- If `ret_mode == inout`: the resulting projection holds a `Write` borrow on **all** `inout` arguments and a `Read` borrow on **all** `let` arguments passed to `f` until the projection's lexical region ends.
- This rule depends **only** on `f`'s `.arvel.api` signature (`INV-06`, `P-04`). Callee bodies are never inspected.

### 1.3 Law of Exclusivity & Access Path Overlap Algebra

Every place expression lowers to a canonical **Access Path**:
```text
π ::= x | π.f | π.k | π[*]
```
where `x` is a root local/param, `.f` is a named struct field, `.k` is a tuple element index, and `[*]` is the static abstraction of any dynamic indexing or `yield` subscript (`arr[i]`, `arena[h]`).

**Overlap Predicate `overlaps(π1, π2)`:**
```text
overlaps(π1, π2):
  if root(π1) != root(π2):          return false
  for (seg1, seg2) in zip(segs(π1), segs(π2)):
    if seg1 == Field(f1) && seg2 == Field(f2) && f1 != f2:
      return false   // Disjoint struct fields: simultaneous inout ALLOWED
    if seg1 == Tuple(k1) && seg2 == Tuple(k2) && k1 != k2:
      return false   // Disjoint tuple elements: simultaneous inout ALLOWED
    if seg1 == Index[*] || seg2 == Index[*]:
      return true    // Conservative dynamic-index overlap: REJECTED statically
  return true        // Identical path or one is a strict prefix of the other
```

**Law of Exclusivity (Checked at Every Call Site, Assignment, and Active Projection):**
Let `A = { (m_1, π_1), ..., (m_n, π_n) }` be the multiset of all simultaneously active accesses (arguments of a call plus any enclosing live `yield` projections or `freeze` locks). Then:
```text
forall i != j:
    overlaps(π_i, π_j)  ==>  (m_i in {Read, Frozen}) && (m_j in {Read, Frozen})
```
- Violation produces **`E-MEM-003`** (*Exclusivity violation: overlapping mutable access*).
- **Disjoint Field Splitting:** Because `Field(a) != Field(b)` returns `false`, `swap(inout s.a, inout s.b)` is statically valid with zero runtime checks.
- **Dynamic Indexing:** `swap(inout arr[i], inout arr[j])` abstracts both paths to `arr[*]`, which overlaps (`true`) and is rejected with `E-MEM-003`. Users perform disjoint multi-element mutation via `slice.split_at_mut(mid)` or `arena.with2_mut(let h1, let h2, fn(inout a: T, inout b: T) { ... })` (which executes a single runtime `h1 != h2` check).

### 1.4 Non-Escape Rules for `yield` Projections
Second-class projections cannot exist as first-class types (`INV-01`, `P-01`). Every projection `p` introduced at lexical depth `d` carries a region tag `R_p = d`. The function-local checker enforces five hard rules:

1. **`E-MEM-004` (No Aggregate Storage):** A `yield` projection cannot be placed into a `struct` field, `enum` payload, array literal, `Arena[T]`, or `Shared[T]`. (Reading a `Copy` value through a `let` projection copies the value `T`; the projection itself is never stored.)
2. **`E-MEM-005` (No Return Past Source Scope):**
   - A standard `fn` cannot return a projection (its return type is always an owned value `T`).
   - Inside a `yield fn`, `yield mode expr;` is valid **iff** `root(expr)` is a parameter of the `yield fn` with compatible mode (`inout` param for `yield inout`; `let` or `inout` param for `yield let`). Yielding any local variable declared inside the `yield fn` fails with `E-MEM-005`.
3. **`E-MEM-006` (No `task.scope` Escape of Mutable Projections):** A child task spawned inside `task.scope` cannot capture an `inout` projection or a `var` local mutably from the enclosing scope without exclusive transfer (`sink`). Immutable `let` projections and `FrozenArena[T]` views may be shared into child tasks because `task.scope` deterministically joins all children before exiting the lexical region (`INV-13`).
4. **`E-MEM-007` (No Rebinding to Outer Scope):** A projection cannot be assigned to a `var` declared at an enclosing lexical depth `d' < d`.
5. **Strict Signature Boundary:** Every non-escape check uses only local CFG depth and `.arvel.api` signatures—zero inter-procedural body traversal.

---

## 2. Block-Local Regions & First-Class Generational Arenas

### 2.1 Block-Local Lexical Regions & Stack-Discipline Cleanup
- Every `Block` `{ ... }` establishes a lexical region `R_d` at depth `d` (function parameters = `R_0`; function body = `R_1`; nested blocks = `R_2, R_3, ...`).
- **Allocation & Lifetime:** All local variables reside in stack frame slots associated with `R_d`. Any `yield` projection or `freeze` lock introduced in `R_d` ends strictly before the cleanup phase of `R_d`.
- **Deterministic LIFO Drop Order:** On any exit from `R_d` (fallthrough, `return`, `break`, `continue`, or `?`), the compiler emits destructor calls in strict reverse declaration order for all bindings in `R_d` whose static state is `Owned` (or for remaining initialized fields of `PartialMoved` structs).
  - If a binding is conditionally moved on one branch of an `if`/`match` and live on another, the compiler synthesizes a 1-byte stack drop flag for that binding (0 heap overhead, 0 overhead for unconditionally moved/live bindings).

### 2.2 Built-In `Handle[T]` and `Arena[T]` Memory Layout & Semantics

#### `Handle[T]` Exact 64-Bit Layout (`@stable_abi`, `Copy`, `Eq`, `Hash`)
`sizeof(Handle[T]) == 8`, `alignof(Handle[T]) == 8`:
```text
 63       56 55                  32 31                         0
+-----------+----------------------+----------------------------+
|  tag: u8  |   generation: u24    |        index: u32          |
+-----------+----------------------+----------------------------+
```
- `index` (bits 0..31): 0-based slot index. Max live capacity: `2^32 - 1` (`0xFFFF_FFFF` reserved as `INVALID_INDEX`).
- `generation` (bits 32..55): per-slot monotonic generation counter. Bit 0 encodes liveness (`1 = live`, `0 = vacant/retired`); live slots start at `1` and increment by `2` on reuse (`1, 3, 5, ...`), while `0` is reserved for unallocated/retired slots.
- `tag` (bits 56..63): per-arena-instance non-zero salt (`1..=255`) assigned at `Arena::new()`, catching cross-arena handle confusion in the exact same 32-bit comparison as `generation`.
- **Packed Expected Header:** `expected_meta: u32 = (h.raw >> 32) as u32` packs `[tag:8 | generation:24]`.

#### `Arena[T]` SoA Memory Layout
```text
Arena[T] {
    values:    *var T,      // Contiguous value storage (length = cap)
    meta:      *var u32,    // Parallel SoA metadata array: [tag:8 | gen:24] per slot (bit 0 = live)
    free_next: *var u32,    // Parallel free-list links (index of next free slot, or INVALID)
    free_head: u32,         // Head of free-list (INVALID if empty)
    len:       u32,         // Active element count
    cap:       u32,         // Allocated slot capacity
    bump:      u32,         // High-water mark of never-used slots (bump <= cap)
    arena_tag: u8,          // Non-zero instance tag (1..=255)
}
```
*(Separating `meta: *var u32` from `values: *var T` keeps generation checks dense in L1 cache and avoids padding bloat in `T`.)*

#### ABA-Protection Guarantee
- On `remove(inout self, let h: Handle[T])`:
  1. Validate `idx < self.bump && self.meta[idx] == (h.raw >> 32) as u32`.
  2. Compute `next_vacant_gen = (old_meta & 0x00FF_FFFF) + 1` (clears liveness bit 0 -> even value).
  3. **Retirement on Saturation:** If `next_vacant_gen >= 0x00FF_FFFE` (`8,388,607` live reuse cycles on the exact same slot), store `self.meta[idx] = 0` and do **NOT** push `idx` onto `free_head`. The slot is permanently retired.
  4. Otherwise, store `self.meta[idx] = (self.arena_tag << 24) | next_vacant_gen` and push `idx` onto `free_head`. On next `insert`, `self.meta[idx]` increments by `1` to the next odd live generation.
- **Result:** A single `meta[idx] == expected_meta` check simultaneously verifies liveness, generation, and arena tag. No freed handle can ever match a subsequent allocation in the same slot; ABA is mathematically impossible.

#### O(1) Operations & Error Behavior
| Operation | Complexity | Invalid / Stale Handle Behavior |
|---|---|---|
| `insert(inout self, sink v: T) -> Handle[T]` | `O(1)` amortized | Never fails on handle (OOM traps). |
| `remove(inout self, let h: Handle[T]) -> Option[T]` | `O(1)` | Returns `Option::None` (no UB, no mutation). |
| `contains(let self, let h: Handle[T]) -> bool` | `O(1)` | Returns `false`. |
| `with_ref[R](let self, let h: Handle[T], let f: fn(let T) -> R) -> Option[R]` | `O(1)` | Returns `Option::None` without invoking `f`. |
| `with_mut[R](inout self, let h: Handle[T], let f: fn(inout T) -> R) -> Option[R]` | `O(1)` | Returns `Option::None` without invoking `f`. |
| `with2_mut[R](inout self, let h1: Handle[T], let h2: Handle[T], let f: fn(inout T, inout T) -> R) -> Option[R]` | `O(1)` | Returns `Option::None` if `h1 == h2` or either handle is stale. |
| `arena[h]` *(yield index / index_mut)* | `O(1)` | **Deterministic trap** (`E-RT-ARENA-STALE`); never UB. |

*(Note: In strict compliance with `INV-01` and `E-MEM-004`, fallible and multi-element arena accessors NEVER return `Option[let T]`, `Option[inout T]`, or tuples of projections; they use scoped projection callbacks `with_ref`/`with_mut`/`with2_mut`.)*

*Access Check Cost:* A single `arena[h]` executes: `idx = h as u32; if idx >= bump || meta[idx] != (h >> 32) { trap(); } &values[idx]` — 1 bounds check + 1 32-bit load + 1 compare (~3–6% overhead per `INV-02`).

### 2.3 Formalizing `freeze (PlacePath as alias, ...) { ... }`

Syntax (per locked [Spec 01 Section 2.9](file:///c:/projects/arvel/docs/spec/01-grammar-and-modules.md)):
```arvel
freeze (self.nodes as ro_nodes, self.edges as ro_edges) {
    // `ro_nodes: FrozenArena[Node]` and `ro_edges: FrozenArena[Edge]`
    // are region-bound read-only views for this block.
}
```
*(For a bare identifier `freeze (arena) { ... }`, `as alias` is optional and shadows `arena` inside the block. For dotted `PlacePath`s, `as alias` is mandatory per `E-SYN-006`.)*

**Static Soundness Rules (`INV-02`):**
1. **Exclusive Freeze Lock:** Entering `freeze (p_1 as a_1, ...) { B }` requires each place `p_i` to be `Owned` or `Borrowed(_, Read|Frozen)` (no active `Write` borrow on any path overlapping `p_i`, else `E-MEM-003`). For the entire lexical scope of `B` (depth `d`), each `p_i` enters state `Borrowed(R_d, Frozen)`.
2. **Mutation Prohibition (`E-MEM-008`):** Inside `B`, any `inout`, `sink`, or mutating method call on any path overlapping `p_i` is rejected statically with **`E-MEM-008`** (*Cannot mutate arena while frozen*).
3. **Rigid Per-Binding Region Branding (`Skolem(ℓ_r, brand_id)`):** Each `FreezeBind` inside `freeze (p_1 as a_1, p_2 as a_2, ...)` allocates a fresh, unique monotonic `brand_id` (`#0`, `#1`, ...) and stamps its `FrozenArena[T]` view with **`Skolem(ℓ_r, brand_id)`** (e.g., `ro_a` gets `Skolem(2, #0)`, `ro_b` gets `Skolem(2, #1)`). Neither `FrozenArena[T]` nor `PinnedHandle[T]` can escape `B` (`ℓ_r > lvl(?α)` => `E-TYP-001`), and a `PinnedHandle[T]@Skolem(2, #0)` validated against `ro_a` **cannot** index `ro_b` (`Skolem(2, #0) != Skolem(2, #1)` => `E-TYP-003`), preventing cross-arena unchecked-load soundness bugs.
4. **Generation-Check Soundness & Zero-Cost Concurrent Reads:**
   - **0% Synchronization Overhead:** Because no `insert` or `remove` can occur on `p_i` during `B`, `bump`, `meta`, and `values` are immutable for all of `B`. `FrozenArena[T]` implements `SyncRead` (0 mutexes, 0 atomics, 0 refcounts across concurrent readers in V1 `task.scope`).
   - **Pre-Freeze `Handle[T]` Validation Preserved (Soundness Guarantee):** Indexing `ro_arena[h]` with an **unvalidated pre-freeze `Handle[T]`** STILL performs generation validation (`meta[idx] == (h >> 32)`), preventing silent use-after-free on handles invalidated *prior* to `freeze` (`INV-02`). The `meta[idx]` load is tagged LLVM `!invariant.load` so Tier-2 LLVM hoists repeated checks out of inner loops.
   - **Branded Frozen-Epoch Validation or Live-Slot Iteration:**
     - `ro_arena.pin(let h: Handle[T]) -> Option[PinnedHandle[T]]` validates `h` once and produces a region- and arena-branded `PinnedHandle[T]@Skolem(ℓ_r, brand_id)`. Indexing `ro_arena[pinned_h]` requires identical `(ℓ_r, brand_id)` and retains native slot bounds, liveness and access-width checks. A raw pin stores only the index. It cannot detect use with the wrong arena or reuse after a slot is recycled.
     - Direct live-slot iteration (`for elem in ro_arena.values()`) skips vacant slots via dense `meta` scanning and yields live elements with **0% per-handle validation overhead**.

---

## 3. Opt-In `Shared[T]` (Biased Reference Counting — V1+ Runtime Specification)

> **V0 vs. V1+ Scope Note (`INV-03`, RL-5):** `Shared[T]` is fully specified here so V0's type system, `@no_rc` checks, and static cycle lints stay V1-compatible. Its **runtime implementation is explicitly deferred to V1+** per locked `GATE-0`.

### 3.1 Opt-In Boundary & Memory Layout
`Shared[T]` is the sole reference-counted container in Arvel. Types that do not transitively contain `Shared[T]` emit **zero** RC instructions and **zero** RC metadata.

```text
SharedBox[T] (heap-allocated control block, 64-byte aligned for T if needed):
+-------------------------------------------------------------------+
| owner_tid : AtomicU64   // Thread ID of biased owner (0 = unowned)|
| local_rc  : u32         // Non-atomic count (accessed ONLY by     |
|                         // owner_tid; initialized to 1)           |
| shared_rc : AtomicU32   // Atomic count for non-owner threads     |
| weak_rc   : AtomicU32   // Atomic weak count (+1 while strong > 0)|
| value     : T           // Immutable payload (read via `let`)     |
+-------------------------------------------------------------------+
```

### 3.2 Non-Atomic Fast Path vs. Atomic Slow Path
Let `self_tid()` read the current worker/OS thread ID from thread-local storage (1 register/TLS load).

- **`clone(let self: Shared[T]) -> Shared[T]`:**
  ```text
  if box.owner_tid.load(Relaxed) == self_tid():
      box.local_rc += 1                    // FAST PATH: plain non-atomic add (0 lock/CAS)
  else:
      box.shared_rc.fetch_add(1, Relaxed)  // SLOW PATH: atomic increment
  return Shared { ptr: box }
  ```
- **`drop(sink self: Shared[T])`:**
  ```text
  if box.owner_tid.load(Relaxed) == self_tid():
      box.local_rc -= 1                    // FAST PATH: plain non-atomic sub
      if box.local_rc == 0:
          if box.shared_rc.load(Acquire) == 0:
              destroy_value(box)           // Never shared: 0 atomic RMWs in entire lifetime!
              release_weak_and_free(box)
          else:
              box.owner_tid.store(0, Release)
              if box.shared_rc.load(Acquire) == 0:
                  if box.owner_tid.compare_exchange(0, TOMBSTONE, AcqRel, Relaxed).is_ok():
                      destroy_value(box)
                      release_weak_and_free(box)
  else:
      if box.shared_rc.fetch_sub(1, AcqRel) == 1:
          if box.owner_tid.load(Acquire) == 0:
              if box.owner_tid.compare_exchange(0, TOMBSTONE, AcqRel, Relaxed).is_ok():
                  destroy_value(box)
                  release_weak_and_free(box)
  ```
  *(Design guarantee for V1+ runtime: single-threaded `Shared[T]` clone+drop executes zero atomic RMW instructions; cross-thread handoff transitions cleanly without stop-the-world merging.)*

### 3.3 Cyclic-Leak Guardrails
1. **Static Strong-Cycle Detection (`W-MEM-001`):** During `.arvel.api` `Type` unit checking (purely on type definitions, zero `Body` inspection), the compiler builds the directed ownership graph over `struct`/`enum` fields. Any strongly connected component (SCC) containing a `Shared[...]` edge emits **`W-MEM-001`** (*Potential strong `Shared[T]` reference cycle; use `Arena[T]`/`Handle[T]` or `Weak[T]`*). Projects may promote `W-MEM-001` to a hard error via `@deny(shared_cycles)`.
2. **Zero-RC Subsystem Enforcement (`E-MEM-009`):** Modules or functions annotated `@no_rc` statically reject any local, parameter, or instantiation whose type transitively contains `Shared[T]`.
3. **Explicit `Weak[T]`:** Breaking intentional shared cycles uses `Shared::downgrade(let s) -> Weak[T]` and `Weak::upgrade(let w) -> Option[Shared[T]]`.

---

## 4. Local Bidirectional Level-Based Type Inference (PLDI 2025)

In accordance with `INV-06`, all top-level items carry explicit type signatures. Type inference runs **exclusively inside each function `Body` unit** in an isolated, thread-local `InferCtx`.

### 4.1 Levels & Unification Variables
- Every lexical scope (`Block`, `MatchArm`, `FreezeExpr`, `TaskScopeExpr`) increments the current level `ℓ ∈ N` (function parameters: `ℓ = 0`; function body: `ℓ = 1`).
- Fresh metavariables `?α` created at scope `ℓ` record `lvl(?α) = ℓ`.
- Region-bound types (`FrozenArena[T]`, `PinnedHandle[T]`) are stamped as **rigid branded skolem types** `Skolem(ℓ_r, brand_id)` at the level `ℓ_r` and unique per-binding `brand_id` of their introducing `FreezeBind`. Unification requires BOTH `ℓ_r` AND `brand_id` to be equal (`E-TYP-003` on brand mismatch), while scope-escape checking rejects any `ℓ_r > lvl(?α)` (`E-TYP-001`).

### 4.2 Bidirectional Judgments
Two mutually recursive, linear-time judgments operate over the SemIR of a single `Body`:
- **Synthesis (`Γ; ℓ |- e => τ`):** Determines `τ` bottom-up.
  - Local `x`: look up `Γ(x)`.
  - Top-level `fn f[T1..Tn](...) -> R`: instantiate each `Ti` with fresh `?α_i` at level `ℓ`, synthesize/check arguments against parameter types, yield `R[?α_i/Ti]`.
  - Struct literal `S.{ f1: e1, ... }`: instantiate `S`'s generic params with fresh `?α_i` at level `ℓ`, **check** each `e_k` against field type `FieldType(S, f_k)`, yield `S[?α_i]`.
  - Binary/unary ops, field access, indexing, `?` propagation (`Result[T, E]` / `Option[T]` unwrapping against the enclosing function's declared return type).
- **Checking (`Γ; ℓ |- e <= τ`):** Pushes expected type `τ` top-down.
  - `let p: T = e;` -> check `e <= T`.
  - `return e;` -> check `e <= RetType`.
  - `if c { e1 } else { e2 }` -> check `c <= bool`, check `e1 <= τ`, check `e2 <= τ`.
  - `match scrut { pat_i => e_i }` -> synthesize `scrut => σ`, bind pattern vars against `σ`, check each `e_i <= τ`.
  - Unannotated integer/float literals (`42`, `3.14`) adopt `τ` if `τ` is a matching numeric primitive; otherwise synthesize `?int` / `?float` (defaulting to `i32` / `f64` at end of `Body` if still unconstrained).
  - **Subsumption (Switch):** For any synthesis-only expression `e`, synthesize `Γ; ℓ |- e => τ'` and call `unify(τ', τ)`.

### 4.3 Level-Based Unification & Escape Proof
```text
unify(t1, t2):
  t1 = resolve(t1); t2 = resolve(t2)
  if t1 == t2: return Ok
  if t1 is Meta(?α): return bind(?α, t2)
  if t2 is Meta(?α): return bind(?α, t1)
  if t1 is App(C, args1) && t2 is App(C, args2):
      for (a1, a2) in zip(args1, args2): unify(a1, a2)?
      return Ok
  if t1 is Skolem(ℓ1, b1) && t2 is Skolem(ℓ2, b2):
      if ℓ1 == ℓ2 && b1 == b2: return Ok
      return Err(E-TYP-003) // Brand or region mismatch (e.g. cross-arena PinnedHandle)
  return Err(E-TYP-003) // Type mismatch

bind(?α, τ):
  if ?α occurs in τ: return Err(E-TYP-004) // Infinite type
  for each node u in τ:
      if u is Skolem(ℓ_r, _brand) && ℓ_r > lvl(?α):
          return Err(E-TYP-001)           // Local region-bound type escapes scope!
      if u is Meta(?β) && lvl(?β) > lvl(?α):
          lvl(?β) = lvl(?α)               // Level promotion (O(1) amortized)
  set_solution(?α, τ)
  return Ok
```

**Theorem (Zero Scope Escape):** Suppose `var out` is declared at level `ℓ_out` (creating `?α` with `lvl(?α) = ℓ_out`), and inside a nested `freeze` block at level `ℓ_in > ℓ_out`, a `FrozenArena[T]` (carrying `Skolem(ℓ_in)`) is assigned to `out`. Calling `bind(?α, FrozenArena[T]@Skolem(ℓ_in))` observes `ℓ_in > ℓ_out` and unconditionally rejects with **`E-TYP-001`**.

**Body-Exit Completeness:** When `Body` checking completes, every remaining unresolved `?α` (other than numeric `?int`/`?float` defaults) triggers **`E-TYP-002`** (*Cannot infer type; add explicit annotation*). No metavariable ever leaves a `Body` unit.

---

## 5. Adversarial Accept / Reject Verification Suite (16 Cases)

### Valid Complex Patterns (`V-01` – `V-05`)

#### `V-01`: Doubly-Linked List Splice in `Arena[Node]` (`with2_mut`) — **ACCEPT**
```arvel
pub fn link_after(inout arena: Arena[Node], let a: Handle[Node], let b: Handle[Node]) -> Option[()] {
    arena.with2_mut(let a, let b, fn(inout na: Node, inout nb: Node) {
        na.next = Option::Some(b);
        nb.prev = Option::Some(a);
    })
}
```
- **Checker Trace:** `arena` is `Owned(Var)` (`inout` param). `with2_mut` validates `a != b` and both generations at runtime, invoking the scoped projection closure with disjoint `(inout na, inout nb)` without storing projections in `Option`. `na.next` and `nb.prev` mutate disjoint roots (`na` vs `nb`). `a` and `b` are `Handle[Node]: Copy`. Closure returns `()`; `with2_mut` returns `Option[()]`. **PASS.**

#### `V-02`: LRU Cache (`Arena[Entry]` + `HashMap` + `?`) — **ACCEPT**
```arvel
pub fn get_cached(inout cache: LruCache, let key: u64) -> Option[i64] {
    let h = cache.index.get(let key)?;
    let val = cache.entries[h].value;
    move_to_front(inout cache.entries, inout cache.head, let h);
    Option::Some(val)
}
```
- **Checker Trace:** `cache.index.get` yields `Option[Handle[Entry]]`; `?` unwraps `Handle[Entry]` (`Copy`) and drops borrow on `cache.index` immediately. `cache.entries[h].value` copies `i64` (`Copy`) and drops borrow on `cache.entries`. `move_to_front` takes `inout cache.entries` and `inout cache.head`: `Field(entries) != Field(head)` => `overlaps = false`. **PASS.**

#### `V-03`: Simultaneous Disjoint Struct Field `inout` Projections — **ACCEPT**
```arvel
pub fn swap_halves(inout pair: Pair[Vec[i32], Vec[i32]]) {
    swap_vecs(inout pair.left, inout pair.right);
}
```
- **Checker Trace:** Call arguments are `(Write, pair.left)` and `(Write, pair.right)`. Same root `pair`, first segments `Field(left) != Field(right)` => `overlaps = false`. Exclusivity holds. Both fields remain `Owned` on return. **PASS.**

#### `V-04`: `yield fn` Subscript Projection Bound to Lexical Region — **ACCEPT**
```arvel
pub yield fn slot_mut(inout self: Grid, let row: usize, let col: usize) -> inout f32 {
    let idx = row * self.cols + col;
    yield inout self.cells[idx];
}

pub fn scale_cell(inout g: Grid, let r: usize, let c: usize, let k: f32) {
    {
        var cell = slot_mut(inout g, let r, let c);
        cell *= k;
    } // projection `cell` ends here; `Write` borrow on `g` released
    g.dirty = true;
}
```
- **Checker Trace:** Inside `slot_mut`, `yield inout self.cells[idx]` roots at `inout` param `self` (level 0) => valid (`E-MEM-005` satisfied). Inside `scale_cell`, `cell` holds `Write` borrow on `g` for inner block `R_2` only; `g.dirty = true` executes in `R_1` after `R_2` closes. **PASS.**

#### `V-05`: Multi-Arena `PlacePath` `freeze` with Validated `PinnedHandle[T]` Fast Path — **ACCEPT**
```arvel
pub fn sum_edge_weights(let self: Graph, let root: Handle[Node]) -> Option[i64] {
    freeze (self.nodes as ro_nodes, self.edges as ro_edges) {
        let pinned_root = ro_nodes.pin(let root)?; // 1 generation check -> PinnedHandle[Node]@Skolem(2, #0)
        var total: i64 = 0;
        for edge_h in ro_nodes[pinned_root].edge_handles {
            total += ro_edges[edge_h].weight;      // Pre-freeze Handle[Edge] still generation-checked (!invariant.load)
        }
        Option::Some(total)
    }
}
```
- **Checker Trace:** `self.nodes` and `self.edges` enter `Borrowed(R_2, Frozen)` (`Field(nodes) != Field(edges)`). `ro_nodes` is `FrozenArena[Node]@Skolem(2, #0)` and `ro_edges` is `FrozenArena[Edge]@Skolem(2, #1)` (`SyncRead`, compatible with V1 `task.scope` parallel reads). `pinned_root` is `PinnedHandle[Node]@Skolem(2, #0)` (no repeated generation comparison on `ro_nodes[pinned_root]`). Pre-freeze `edge_h` still undergoes generation validation on `ro_edges[edge_h]` (`INV-02`). Return value `Option[i64]` is `Copy` (no `Skolem(2, #k)` escapes). **PASS.**

---

### Invalid Memory-Safety & Type Violations (`R-01` – `R-11`)

#### `R-01`: Aliasing `inout` + `inout` on Same Variable — **REJECT (`E-MEM-003`)**
```arvel
pub fn bad_alias(inout a: Vec[i32]) {
    append_into(inout a, inout a);
}
```
- **Checker Trace:** Call args `{ (Write, a), (Write, a) }`. `overlaps(a, a) == true` and both modes are `Write`.
- **Expected Diagnostic:** `E-MEM-003: Exclusivity violation: 'a' is borrowed as 'inout' more than once in the same call.`

#### `R-02`: Overlapping `inout` and `let` on Parent/Child Field Path — **REJECT (`E-MEM-003`)**
```arvel
pub fn bad_parent_child(inout cfg: Config) {
    recompute(inout cfg, let cfg.threshold);
}
```
- **Checker Trace:** Call args `{ (Write, cfg), (Read, cfg.threshold) }`. `cfg` is a strict prefix of `cfg.threshold` => `overlaps = true`, and one access is `Write`.
- **Expected Diagnostic:** `E-MEM-003: Exclusivity violation: 'cfg' is borrowed as 'inout' while overlapping path 'cfg.threshold' is borrowed as 'let'.`

#### `R-03`: Dynamic-Index Overlap in `inout` Call — **REJECT (`E-MEM-003`)**
```arvel
pub fn bad_index_swap(inout buf: [i32; 16], let i: usize, let j: usize) {
    swap_i32(inout buf[i], inout buf[j]);
}
```
- **Checker Trace:** Access paths abstract to `(Write, buf[*])` and `(Write, buf[*])`. Segment `Index[*]` overlaps `Index[*]` => `overlaps = true`.
- **Expected Diagnostic:** `E-MEM-003: Exclusivity violation: dynamic index projections 'buf[i]' and 'buf[j]' may alias; use 'split_at_mut' or 'Arena::with2_mut'.`

#### `R-04`: Storing a `yield` Projection in a Struct Field — **REJECT (`E-MEM-004`)**
```arvel
pub struct Holder {
    pub item: inout Node,
}
```
- **Checker Trace:** Parser/type-checker rejects `inout` mode in `StructField` (no first-class reference/projection types exist in `Type` grammar).
- **Expected Diagnostic:** `E-MEM-004: Second-class 'inout'/'let' projections cannot be stored in struct fields; store a value or 'Handle[Node]' instead.`

#### `R-05`: Yielding a Projection of a Local Variable — **REJECT (`E-MEM-005`)**
```arvel
pub yield fn dangling_yield() -> let Node {
    let local = Node.{ id: 1, weight: 0.0 };
    yield let local;
}
```
- **Checker Trace:** `local` is declared in `Body` at region level `ℓ = 1` (not a parameter at `ℓ = 0`). `yield let local` would outlive `R_1`.
- **Expected Diagnostic:** `E-MEM-005: Cannot 'yield' projection derived from local variable 'local'; 'yield' expressions must root in a function parameter.`

#### `R-06`: Mutating an `Arena` Inside Its Own `freeze` Block — **REJECT (`E-MEM-008`)**
```arvel
pub fn bad_mutate_frozen(inout arena: Arena[Node], sink n: Node) {
    freeze (arena as ro) {
        let _ = arena.insert(sink n);
    }
}
```
- **Checker Trace:** Entering `freeze` transitions `arena` to `Borrowed(R_2, Frozen)`. Method call `arena.insert(sink n)` requests `(Write, arena)` while `Frozen` lock is active in `R_2`.
- **Expected Diagnostic:** `E-MEM-008: Cannot mutably borrow 'arena' as 'inout' while frozen in enclosing 'freeze' region.`

#### `R-07`: Escaping `FrozenArena[T]` Binding Past Its `freeze` Block — **REJECT (`E-TYP-001`)**
```arvel
pub fn bad_escape_frozen(let arena: Arena[Node]) {
    var escaped = Option::None;
    freeze (arena as ro) {
        escaped = Option::Some(ro);
    }
}
```
- **Checker Trace:** `escaped` has inferred type `Option[?α]` with `lvl(?α) = 1`. Inside `freeze` (`ℓ = 2`), `ro` has type `FrozenArena[Node]@Skolem(2)`. Assignment unifies `?α` with `FrozenArena[Node]@Skolem(2)`. `bind(?α, ...)` detects `Skolem(2) > lvl(?α) = 1`.
- **Expected Diagnostic:** `E-TYP-001: Local region-bound type 'FrozenArena[Node]' escapes its enclosing 'freeze' scope.`

#### `R-08`: Use-After-`sink` Move of Non-`Copy` Value — **REJECT (`E-MEM-001`)**
```arvel
pub fn bad_use_after_sink(sink buf: Buffer) -> usize {
    consume(sink buf);
    buf.len()
}
```
- **Checker Trace:** `buf` starts `Owned(Let)` (`Buffer` is non-`Copy`). `consume(sink buf)` transitions `buf -> Uninit`. Subsequent `buf.len()` requests `(Read, buf)` on `Uninit` place.
- **Expected Diagnostic:** `E-MEM-001: Use of moved value 'buf' after 'sink' transfer.`

#### `R-09`: Leaving an `inout` Parameter Uninitialized on Exit — **REJECT (`E-MEM-002`)**
```arvel
pub fn bad_drop_inout(inout buf: Buffer) {
    consume(sink buf);
}
```
- **Checker Trace:** `buf` is `inout` (`Owned(Var)`). `consume(sink buf)` transitions `buf -> Uninit`. Function exits normally without reassigning `buf`. Exit-state check requires `state(buf) == Owned(_)`.
- **Expected Diagnostic:** `E-MEM-002: 'inout' parameter 'buf' was moved out via 'sink' and not reinitialized before function return.`

#### `R-10`: Capturing `inout` Projection Across `task.scope` Spawn — **REJECT (`E-MEM-006`)**
```arvel
pub fn bad_spawn_inout(inout state: State) {
    task.scope(s) {
        s.spawn(fn() { mutate(inout state); });
        s.spawn(fn() { mutate(inout state); });
    }
}
```
- **Checker Trace:** First `s.spawn` attempts to capture `(Write, state)` into a concurrent child task (violating `E-MEM-006` / data-race freedom; second `s.spawn` also conflicts on `(Write, state)`).
- **Expected Diagnostic:** `E-MEM-006: Cannot capture 'inout' place 'state' across concurrent 'task.scope' spawn boundary; transfer ownership via 'sink', split disjoint fields, or freeze read-only data.`

#### `R-11`: Cross-Arena `PinnedHandle[T]` Brand Confusion Inside Multi-Arena `freeze` — **REJECT (`E-TYP-003`)**
```arvel
pub fn bad_cross_arena_pin(let self: DualGraph, let h: Handle[Node]) -> Option[i64] {
    freeze (self.a as ro_a, self.b as ro_b) {
        let p = ro_a.pin(let h)?; // PinnedHandle[Node]@Skolem(2, #0)
        Option::Some(ro_b[p].id)  // ro_b expects PinnedHandle[Node]@Skolem(2, #1)!
    }
}
```
- **Checker Trace:** `ro_a` has type `FrozenArena[Node]@Skolem(2, #0)` and `ro_b` has type `FrozenArena[Node]@Skolem(2, #1)`. `ro_a.pin(let h)?` yields `p: PinnedHandle[Node]@Skolem(2, #0)`. Indexing `ro_b[p]` unifies `Skolem(2, #0)` with `Skolem(2, #1)` -> brand mismatch (`#0 != #1`).
- **Expected Diagnostic:** `E-TYP-003: Type mismatch: 'PinnedHandle[Node]' pinned to frozen arena 'ro_a' cannot index distinct frozen arena 'ro_b'.`
