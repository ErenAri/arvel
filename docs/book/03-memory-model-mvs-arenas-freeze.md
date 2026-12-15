# Chapter 3: Memory Model — MVS, Arenas & `freeze`

ARVEL guarantees memory safety without a tracing garbage collector and without first-class lifetime-annotated references (`&'a T` is forbidden by `INV-01`). Safety comes from three layers, each opt-in by cost:

| Layer | Runtime cost | Use for |
| :--- | :--- | :--- |
| Mutable Value Semantics (MVS) + lexical regions | 0% | Everything by default |
| Generational `Arena[T]` / `Handle[T]` + `freeze` | ~3–6% per checked access, 0% inside `freeze` | Cyclic graphs, caches, ASTs |
| `Shared[T]` (Biased Reference Counting) | Non-atomic RC on owner thread, atomic otherwise | Long-lived shared/async data |

## 3.1 Parameter Conventions

Every parameter and every call-site argument names its convention explicitly:

| Convention | Meaning |
| :--- | :--- |
| `let x: T` | Read-only borrow. The callee cannot mutate or move `x`. |
| `inout x: T` | Exclusive in-place mutation. The caller's value is updated on return. |
| `sink x: T` | Ownership transfer. The caller cannot use `x` afterwards (`E-MEM-001`). |
| `yield x: T` | Second-class projection. Cannot be stored, returned past its source scope, or captured by a spawned task. |

```arvel
pub fn vec_push(inout v: Vec, sink val: i64) -> i64;
pub fn mutex_new(sink initial: i64) -> Mutex;

fn demo() -> i64 {
    var v: Vec = vec_new();
    vec_push(inout v, sink 42);
    vec_len(let v)
}
```

## 3.2 The Law of Exclusivity

At a call site, an `inout` access path must not overlap any other access path passed in the same call. Disjoint struct fields are distinct paths, so `inout s.a` and `inout s.b` together are allowed; `inout x` twice is rejected with `E-MEM-003`.

The check uses only the current function body and the signatures of callees — never callee bodies. That keeps it function-local, parallel, and compatible with leaf compilation (Chapter 2).

Related diagnostics:

| Code | Rule |
| :--- | :--- |
| `E-MEM-001` | Use of a value after it was moved with `sink` |
| `E-MEM-002` | `inout` parameter moved out and not reinitialized before exit |
| `E-MEM-003` | Overlapping mutable access (exclusivity violation) |
| `E-MEM-004` | Second-class projection stored in a struct, enum, or container |
| `E-MEM-005` | Projection returned or yielded past its source scope |
| `E-MEM-006` | `inout` place captured across a `task.scope` spawn |
| `E-MEM-007` | Projection rebound to an outer-scope variable |
| `E-MEM-008` | Frozen arena mutated inside a `freeze` region |

## 3.3 Generational Arenas

`Handle[T]` is a single 64-bit word:

| Bits | Field | Purpose |
| :--- | :--- | :--- |
| 0–31 | `index` | Slot index (`0xFFFF_FFFF` reserved as invalid) |
| 32–55 | `generation` | Odd = live; bumped by 2 on reuse — stale handles never match (ABA protection) |
| 56–63 | `tag` | Per-arena salt (1–255) — catches handles used with the wrong arena |

Insert, remove, and get are O(1). A stale or foreign handle fails the generation/tag comparison and traps deterministically instead of reading freed memory.

In V3, the code generator inlines the arena insert bump path (`@rt_arena_insert_ptr`, `alwaysinline`): when the free list is empty and capacity remains, insertion is a bounds check plus `memcpy`; otherwise it falls back to the out-of-line `@arvel_arena_insert`.

The real-world benchmarks under `bench/real-world/` use the current low-level arena surface directly:

```arvel
let nodes = rt_arena_new(let 16, let n, let 10);   // elem size, capacity, tag
let h = rt_arena_insert_ptr(let nodes, let gnode);
let un: GraphNode = rt_arena_get_ptr(let nodes, let h);
rt_arena_drop(let nodes);
```

## 3.4 `freeze`: Statically Read-Only Regions

`freeze` turns one or more arenas read-only for a lexical block and binds read-only aliases:

```arvel
freeze (self.nodes as ro_nodes, self.edges as ro_edges) {
    // ro_nodes / ro_edges are read-only views.
    // Any mutation of self.nodes / self.edges here is E-MEM-008.
}
```

Because no mutation can occur inside the region, reads through pinned handles inside it skip the generation check, and the read-only aliases may be shared with sibling tasks in a `task.scope` without locks (Chapter 4). The aliases cannot escape the block.

## 3.5 `Shared[T]` — Opt-In Biased Reference Counting

`Shared[T]` is never implicit. The owning thread increments/decrements a non-atomic local count; other threads use an atomic shared count (`runtime/arvel_rt.c`: `arvel_shared_clone_fast` / `arvel_shared_clone_slow`). Modules can forbid it entirely with `@no_rc` (`E-MEM-009`), and strong cycles can be denied with `@deny(shared_cycles)` (`E-MEM-010`).
