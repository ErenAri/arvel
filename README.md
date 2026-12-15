# ARVEL — Arenas, Regions, Value Exclusivity, and Leaf-compilation

**ARVEL** is a GC-free, memory-safe, self-hosting systems programming language designed for **1M–10M+ LOC codebases**. It combines Mutable Value Semantics (MVS), first-class generational arenas with read-only `freeze` scopes, strict `.arvel.api`/`.arvel.impl` leaf compilation, colorless structured concurrency, and a dual-tier LLVM backend (`TPDE-LLVM` Tier-1 dev + `LLVM -O2/-O3` Tier-2 release).

---

## Core Architectural Pillars

- **Zero-GC, Zero-Lifetime-Annotation Memory Safety:** Explicit parameter conventions (`let`, `inout`, `sink`, `yield`), function-local Law of Exclusivity, 64-bit generational `Arena[T]`/`Handle[T]` with `freeze` scopes, and opt-in Biased Reference Counting (`Shared[T]`).
- **True Leaf Compilation (`.arvel.api` / `.arvel.impl`):** Function bodies are strict leaf nodes in the Salsa Red-Green 4-unit query graph (`Layout`, `Type`, `Value`, `Body`). Editing a function body in `.arvel.impl` re-checks **1 body** and **0 downstream callers**.
- **Dual-Tier Single-IR Backend:** One strict Canonical LLVM IR (no `undef`, explicit wrapping/trapping/saturating arithmetic, centralized `arvel-abi`) feeds `TPDE-LLVM` (Tier-1 dev, Linux ELF) and `LLVM -O2/-O3` (Tier-2 release), linked with Split DWARF + `mold` / `lld-link` / `ld-prime`.
- **Colorless Structured Concurrency:** `task.scope` + explicit `CancelToken` with `epoll`/`WSAPoll` sub-millisecond cancellation wakeups — no `async`/`await` coloring, no `Pin`, no silent future-drop corruption.
- **Self-Hosting & DDC Verified:** `compiler/` bootstraps through Stage 1 -> Stage 2 -> Stage 3 with bit-identical `SHA256(stage2) == SHA256(stage3)`.

---

## Quick Start

```sh
# Create a new ARVEL package
arvel new hello
cd hello

# Format, document, check, build, and run
arvel fmt --check
arvel doc
arvel check
arvel build
arvel run

# Release build (Tier-2 LLVM -O2) & debug info (-g Split DWARF / CodeView)
arvel build --release
arvel build -g

# Warm incremental daemon (< 5 ms 1-line .arvel.impl check on 100K LOC)
arvel daemon start
arvel check --daemon src/main.arvel.impl
arvel daemon stop
```

---

## Production Toolchain & Repository Layout

| Component | Path | Description |
| :--- | :--- | :--- |
| Compiler & CLI | `crates/arvel-*` | 16-crate Rust workspace (`base`, `syntax`, `zir`, `query`, `sema`, `air`, `abi`, `llvm-bridge`, `link`, `diag`, `pkg`, `fmt`, `doc`, `lsp`, `fuzz`, `cli`) |
| Self-Hosted Compiler | `compiler/` | Pure-ARVEL `arvelc` (Stage 1 -> Stage 2 -> Stage 3 fixed-point verified) |
| Standard Library | `std/` | 10 modules (20 `.arvel.api`/`.arvel.impl` files): `vec`, `str`, `map`, `io`, `fs`, `path`, `env`, `time`, `sync`, `net` |
| C11 Runtime & PAL | `runtime/` | Generational arena, BRC `Shared[T]`, `task.scope`, `epoll`/`WSAPoll` reactor |
| Real-World Example | `examples/arvel-kv-server/` | Multi-threaded HTTP/1.1 KV server (`346,824 req/s`, 0 TSan warnings) |
| Editor Support | `editors/vscode/` | VS Code extension + TextMate grammar wired to `arvel-lsp` (LSP 3.17) |
| Language Book | `docs/book/` | 6-chapter developer guide |
| Architecture & Specs | `docs/` | `ARCHITECTURE_INVARIANTS.md` + `docs/spec/01..05` |

---

## Documentation

- [Chapter 1: Getting Started](docs/book/01-getting-started.md)
- [Chapter 2: Modules & Leaf Compilation](docs/book/02-modules-and-leaf-compilation.md)
- [Chapter 3: Memory Model — MVS, Arenas & `freeze`](docs/book/03-memory-model-mvs-arenas-freeze.md)
- [Chapter 4: Colorless Concurrency & Networking](docs/book/04-colorless-concurrency-and-net.md)
- [Chapter 5: The Standard Library](docs/book/05-standard-library.md)
- [Chapter 6: Zero-One Bootstrap & DDC](docs/book/06-zero-one-bootstrap-and-ddc.md)
- [Architecture Invariants (`INV-01`..`INV-15`)](docs/ARCHITECTURE_INVARIANTS.md)
