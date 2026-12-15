# Chapter 2: Modules & Leaf Compilation

ARVEL achieves sub-5 ms incremental rebuilds on 100K+ LOC codebases by making **separate compilation** a syntactic and semantic invariant rather than an afterthought.

## 2.1 The `.arvel.api` / `.arvel.impl` Split

Every module consists of two files:

- **`module.arvel.api`** — The public contract: `struct` / `enum` / `interface` declarations, `const` items, and public `fn` signatures. No function bodies are allowed, except generic bodies explicitly marked `@specialize` (which may not reference `priv` impl items, `E-MOD-006`).
- **`module.arvel.impl`** — Private helpers and all function implementations (`fn` bodies).

```arvel
// math/vec.arvel.api
api module math::vec;

pub struct Vec2 {
    x: i64,
    y: i64,
}

pub fn dot(let a: Vec2, let b: Vec2) -> i64;
```

```arvel
// math/vec.arvel.impl
impl module math::vec;

fn dot(let a: Vec2, let b: Vec2) -> i64 {
    return a.x * b.x + a.y * b.y;
}
```

### Why `.impl` Files Cannot Import Each Other

An `.arvel.impl` file may only import `.arvel.api` interfaces. Downstream callers depend exclusively on `ModuleApiHash` (computed solely from `.arvel.api`). As a direct consequence:

1. Modifying any function body in `.arvel.impl` invalidates **exactly 1 `Body` unit** and **0 downstream callers** (`Layout = 0`, `Type = 0`, `Value = 0`, `ModuleApiHash = 0`).
2. `arvel doc` reads **zero** `.arvel.impl` files (`RL-1`).
3. Parallel parsing scales linearly across cores because the grammar is LL(1) and satisfies `flap` separability (generics use `[T]`, never `<T>`).

## 2.2 Four Incremental Analysis Units

ARVEL's Salsa Red-Green query database decomposes every module into four units:

| Unit | Computes | Invalidated by `.impl` Body Edit? |
| :--- | :--- | :--- |
| `Layout` | Struct/enum size, alignment, field offsets | No |
| `Type` | Resolved function signatures & interface bounds | No |
| `Value` | Pure compile-time `const` evaluation | No |
| `Body` | Local type inference, MVS exclusivity, Braun SSA | **Only the edited function** |

## 2.3 Persistent Warm Daemon

To eliminate OS process startup and cold file-read overhead during edit-compile cycles, keep the query database warm in memory:

```sh
arvel daemon start
arvel check --daemon src/main.arvel.impl
arvel daemon status
arvel daemon stop
```

On a 100K LOC workspace, a 1-line `.arvel.impl` edit re-checks in under 5 ms with `bodies_rechecked=1`.
