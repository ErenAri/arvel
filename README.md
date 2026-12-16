# ARVEL — Arenas, Regions, Value Exclusivity, and Leaf-compilation

**ARVEL** is a GC-free, memory-safe, self-hosting systems programming language designed for **1M–10M+ LOC codebases**. It combines Mutable Value Semantics (MVS), first-class generational arenas with read-only `freeze` scopes, strict `.arvel.api`/`.arvel.impl` leaf compilation, colorless structured concurrency, and a dual-tier LLVM backend (`TPDE-LLVM` Tier-1 dev + `LLVM -O2/-O3` Tier-2 release).

---

## Core Architectural Pillars

- **Zero-GC, Zero-Lifetime-Annotation Memory Safety:** Explicit parameter conventions (`let`, `inout`, `sink`, `yield`), function-local Law of Exclusivity, 64-bit generational `Arena[T]`/`Handle[T]` with `freeze` scopes, and opt-in Biased Reference Counting (`Shared[T]`).
- **True Leaf Compilation (`.arvel.api` / `.arvel.impl`):** Function bodies are strict leaf nodes in the Salsa Red-Green 4-unit query graph (`Layout`, `Type`, `Value`, `Body`). Editing a function body in `.arvel.impl` re-checks **1 body** and **0 downstream callers**.
- **Dual-Tier Single-IR Backend:** One strict Canonical LLVM IR (no `undef`, explicit wrapping/trapping/saturating arithmetic, centralized `arvel-abi`) feeds `TPDE-LLVM` (Tier-1 dev, Linux ELF) and `LLVM -O2/-O3` (Tier-2 release), linked with Split DWARF + `mold` / `lld-link` / `ld-prime`.
- **Colorless Structured Concurrency:** `task.scope` + explicit `CancelToken` with `epoll`/`WSAPoll` sub-millisecond cancellation wakeups — no `async`/`await` coloring, no `Pin`, no silent future-drop corruption.
- **0/1 Bootstrap & Wheeler DDC Verified:** `bootstrap/` builds from a 256-byte `hex0` seed (`hex0` -> `arvel-asm` -> `arvel-min` -> `arvel_self`) with bit-identical `SHA256(gen1) == SHA256(gen2) == SHA256(arvel_self_ddc)`.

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
| 0/1 Bootstrap Chain | `bootstrap/` | `hex0` (256 B) -> `arvel-asm` -> `arvel-min` -> `arvel_self` (Gen1 == Gen2 == Wheeler DDC) |
| Standard Library | `std/` | 10 modules (20 `.arvel.api`/`.arvel.impl` files): `vec`, `str`, `map`, `fmt`, `io`, `fs`, `env`, `time`, `sync`, `net` |
| C11 Runtime & PAL | `runtime/` | Generational arena, BRC `Shared[T]`, `task.scope`, `epoll`/`WSAPoll` reactor |
| Real-World Example | `examples/arvel-kv-server/` | Multi-threaded HTTP/1.1 KV server (`334K–360K req/s`, 0 TSan warnings) |
| Editor Support | `editors/vscode/` | VS Code extension + TextMate grammar wired to `arvel-lsp` (LSP 3.17, multi-span diagnostics) |
| Language Book | `docs/book/` | 6-chapter developer guide |
| Architecture & Specs | `docs/` | `ARCHITECTURE_INVARIANTS.md` + `docs/spec/01..05` |

---

## 5-Language Open-Source Benchmarks (`V4`, Linux AMD EPYC CI)

Measured head-to-head against **C/C++23 (`clang-22 -O3`)**, **Rust (`rustc 1.100 -O3`)**, **Zig (`0.14.1 -OReleaseFast`)**, and **Go (`1.26.11`)** on the same Linux CI runner (Run [`49889386805`](https://github.com/ErenAri/arvel/actions/runs/49889386805)) with all ARVEL safety invariants intact (`INV-02` generational arenas, `INV-10` trapping integer arithmetic, zero `unsafe`, zero GC, 0 TSan races):

| Open-Source Workload | ARVEL | C / C++23 (`clang-22`) | Rust | Zig | Go | Verification |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **`1brc`** (20M rows, multi-core) | **470.6 ms** (`271 MB`) | 451.0 ms | 455.6 ms | 826.1 ms | 385.1 ms | Bit-exact SHA-256 across all 5; TSan 0 races |
| **`llama2.c`** (128 tok, strict scalar `f32`) | **2,514 ms** (**24.5 MB** RSS) | 2,213 ms | 1,993 ms | 777 ms | 748 ms | 128/128 matching tokens; bit-exact logits w/ C/Rust/Zig |
| **`lz4-block`** (16 MiB comp / decomp) | **870 / 7,839 MB/s** (**#1 decomp**) | 1,887 / 5,625 | 1,152 / 4,324 | 1,620 / 5,510 | 1,005 / 1,315 | Bidirectional C <-> ARVEL cross-decompression |
| **`nativejson`** (`twitter` / `citm` / `canada`) | **542 / 719 / 482 MB/s** | 393 / 899 / 658 | 648 / 989 / 675 | 567 / 799 / 395 | 262 / 351 / 285 | Upstream `simdjson-data`; all 5 bit-exact DOM checksums |
| **`redis-resp2`** (16 clients, single / pipe) | **121K / 1.42M req/s** (**#1 p99 `251 us`**) | 129K / 1.47M | 131K / 1.42M | 132K / 1.39M | 124K / 1.30M | `102,400/102,400` verified; TSan 0 races; `open_sockets=0` |
| **Single-File Build (`redis-resp2`)** | **Dev `148` / Rel `277 ms`** (**#1 fastest**) | `1,962` / `2,192 ms` | `161` / `392 ms` | `2,308` / `1,284 ms` | `2,275` / `1,837 ms` | Cached `libarvel_rt` (`1.99x` Linux / `2.57x–5.77x` Win) |

Full verbatim reports: [V4-OSS-BENCH-1](docs/reports/V4_OSS_BENCH_1_REPORT.md) | [V4-OSS-BENCH-2 & Master Matrix](docs/reports/V4_OSS_BENCH_2_REPORT.md)

---

## Verified Toolchain & Safety Gates (Linux AMD EPYC CI)

| Benchmark / Gate | Verified Measurement |
| :--- | :--- |
| Test Suite (`0` clippy warnings) | **569** workspace tests (Windows & Linux) + **46** Stage 3 bootstrap tests = **615 total** |
| Warm `arvel daemon` 1-line `.arvel.impl` edit (100K LOC) | **0.380 ms** best / **0.428 ms** median (`bodies_rechecked=1`, 0 API/Layout/Type/Value invalidations) |
| `TPDE-LLVM` Tier-1 pure codegen (100K LOC, 20/20 CGUs) | **14.98x** faster than LLVM `-O0` (`71.77 ms` vs `1,074.97 ms`) |
| `Shared[T]` BRC fast path (50M clone+drop) | **3.80x–12.10x** faster than Atomic `Arc` (`LOCK XADD`) |
| Real-world `-O3` release parity (bit-exact vs Rust/C++20 `-O3`) | `json-arena` **1.32x** Rust / **1.19x** C++, `graph-sssp` **1.30x**, `lru-kv` **1.47x** |
| Concurrent HTTP/1.1 KV server (8 clients, 10K reqs) | **334,849 req/s** (`p50 = 11 us`, `0` leaked sockets, `0` TSan races) |
| Differential Fuzzer (`arvel-fuzz`) | **1,030 / 1,030** programs verified, **0** divergences |
| 0/1 Trusting-Trust Bootstrap & Wheeler DDC | `SHA256(gen1) == SHA256(gen2) == SHA256(ddc)` |

---

## Documentation

- [Chapter 1: Getting Started](docs/book/01-getting-started.md)
- [Chapter 2: Modules & Leaf Compilation](docs/book/02-modules-and-leaf-compilation.md)
- [Chapter 3: Memory Model — MVS, Arenas & `freeze`](docs/book/03-memory-model-mvs-arenas-freeze.md)
- [Chapter 4: Colorless Concurrency & Networking](docs/book/04-colorless-concurrency-and-net.md)
- [Chapter 5: The Standard Library](docs/book/05-standard-library.md)
- [Chapter 6: Zero-One Bootstrap & DDC](docs/book/06-zero-one-bootstrap-and-ddc.md)
- [Architecture Invariants (`INV-01`..`INV-15`)](docs/ARCHITECTURE_INVARIANTS.md)
