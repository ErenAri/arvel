# ARVEL — Arenas, Regions, Value Exclusivity, and Leaf-compilation

**ARVEL** is a GC-free, memory-safe, self-hosting systems programming language built for **Embedded & In-Memory Data-Oriented Engines** (Columnar OLAP/Query Engines, Hybrid AI CPU/RAM Data Infrastructure, Durable `io_uring` WAL-KV Storage Engines, and 1M–10M+ LOC Compiler Toolchains). It combines Mutable Value Semantics (MVS), first-class `@soa struct` + 32-byte SIMD-aligned generational `SoaArena[T]` with zero-sync `freeze` scopes, `sink`-leased `CancelToken`-safe `io_uring`, strict `.arvel.api`/`.arvel.impl` leaf compilation with zero-overhead C-ABI `.so`/`.h` embedding, and a dual-tier LLVM backend (`TPDE-LLVM` Tier-1 dev + `LLVM -O3` Tier-2 release).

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
| Standard Library | `std/` | 12 modules (24 `.arvel.api`/`.arvel.impl` files): `vec`, `str`, `map`, `fmt`, `io`, `fs`, `env`, `time`, `sync`, `net`, `simd`, `uring` |
| C11 Runtime & PAL | `runtime/` | Generational `Arena`/`SoaArena`, BRC `Shared[T]`, `task.scope`, `epoll`/`WSAPoll` reactor, direct Linux `io_uring` PAL |
| Flagship Embedded Engine | `examples/arvel-db/` | Columnar OLAP (Q6+Q1) + Hybrid AI Vector/Metadata RAG + Durable `io_uring` WAL-KV (`cdylib`/`.h` + Python `ctypes` & C demos) |
| Real-World Example | `examples/arvel-kv-server/` | Multi-threaded HTTP/1.1 KV server (`334K–360K req/s`, 0 TSan warnings) |
| Editor Support | `editors/vscode/` | VS Code extension + TextMate grammar wired to `arvel-lsp` (LSP 3.17, multi-span diagnostics) |
| Language Book | `docs/book/` | 6-chapter developer guide |
| Architecture & Specs | `docs/` | `ARCHITECTURE_INVARIANTS.md` + `docs/spec/01..05` |

---

## Zero-Asterisk 5-Language `arvel-db` Benchmarks (`V8`, Equal `x86-64-v3`, Linux AMD EPYC CI)

Measured head-to-head on **equal `x86-64-v3` (AVX2+FMA)** against **C++23 (`clang++-22 -O3` + `<immintrin.h>` + direct `io_uring` + `IOSQE_IO_LINK`)**, **Rust (`rustc --edition=2024 -O` + `std::arch::x86_64` AVX2/FMA + direct `io_uring`)**, **Zig (`0.14.1 -OReleaseFast` + `@Vector` + `std.os.linux.IoUring`)**, and **Go (`1.26.11`, `GOAMD64=v3`)** on CI Run [`50857443863`](https://github.com/ErenAri/arvel/actions/runs/50857443863) (median of 3 runs, **100% bit-exact checksum parity across all 5 languages**, **0 `unsafe` in ARVEL**, **0 TSan races**):

| `arvel-db` Workload (`x86-64-v3`) | ARVEL (`0` `unsafe`) | C++23 (`clang++-22`) | Rust (`unsafe` SIMD/`io_uring`) | Zig (`0.14.1`) | Go (`1.26.11`) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **Workload A: Columnar OLAP** (10M rows, Q6+Q1, 4T) | **30.18 ms (`331.4 Mrows/s`, #1)** | 43.46 ms (`230.1 Mrows/s`) | 46.91 ms (`213.2 Mrows/s`, `2 unsafe`) | 39.29 ms (`254.5 Mrows/s`) | 33.28 ms (`300.5 Mrows/s`) |
| **Workload B: Hybrid AI Vector+Metadata RAG** (65K×128D, 64Q, 4T) | **2.47 ms (`25,875 QPS`)** | 1.93 ms (`33,213 QPS`) | 2.42 ms (`26,437 QPS`, `3 unsafe`) | 2.19 ms (`29,236 QPS`) | 3.90 ms (`16,416 QPS`) |
| **Workload C1: Cold-Start `io_uring` WAL-KV** (64×256 + `fsync` + 100K) | **24.95 ms (`4.67M ops/s`)** | 20.19 ms (`5.76M ops/s`) | 18.53 ms (`6.28M ops/s`, `6 unsafe`) | 18.90 ms (`6.16M ops/s`) | 19.09 ms (`6.10M ops/s`) |
| **Workload C2: Sustained `io_uring` WAL-KV** (256×512 + `fsync` + 250K) | **74.15 ms (`5.14M ops/s`, beats C++23/Zig)** | 75.15 ms (`5.07M ops/s`) | 73.34 ms (`5.20M ops/s`, `6 unsafe`) | 77.07 ms (`4.94M ops/s`) | 68.13 ms (`5.59M ops/s`) |
| **Informational Reference: SQLite3 WAL** (`PRAGMA synchronous=FULL`, C2) | **ARVEL is `17.84x` faster** (`74.15 ms` vs `1,322.88 ms`, bit-exact `chk=0x000003672f209a0c`) | — | — | — | — |
| **Build Speed (`olap` Dev / Rel)** | **141.0 / 246.9 ms** | 2,660.8 / 2,750.3 ms | 142.6 / 310.8 ms | 2,189.3 / 1,038.3 ms | 131.3 / 137.9 ms |

- **Persistent Elastic `task.scope` Worker Pool:** `4.22 us` warm 4-task dispatch latency (`0` TSan races, deadlock-free nested scopes & blocking I/O).
- **Kernel Registered Fixed Buffers & Linked SQE:** `IORING_REGISTER_BUFFERS` + `IORING_OP_WRITE_FIXED`/`READ_FIXED` + `IOSQE_IO_LINK` (`WRITE_FIXED -> FSYNC` in 1 `io_uring_enter` syscall) verified live on Linux CI (`V8_URING_FIXED_BUFS_ACTIVE: OK`, `0` TSan races).
- **Zero-Copy Python Buffer Protocol Embedding:** `arvel_db_rag_create` / `arvel_db_rag_query_raw` / `arvel_db_rag_drop` consumes Python `array.array('f')` / NumPy raw pointers directly with zero copies (`V8_PYTHON_ZEROCOPY_VERIFIED: OK`, `impl_files_read=0`).

### Zero-Overhead Python & C Embedding (`.arvel.api`-Only Header Gen)

```sh
# Emit shared library + C99/C++20 header strictly from .arvel.api (impl_files_read=0, RL-1)
arvel build examples/arvel-db --release --target-cpu=x86-64-v3 \
  --lib --crate-type=cdylib --emit-c-header target/arvel_db.h --out target/libarvel_db.so

# Run live Python ctypes + zero-copy Buffer Protocol RAG demo
python3 examples/arvel-db/demo_embed.py target/libarvel_db.so
```

Full V7/V8 reports: [V8-ENGINE-DOMINANCE](docs/reports/V8_ENGINE_DOMINANCE_REPORT.md) | [V7-BATCH-2 `arvel-db`](docs/reports/V7_BATCH_2_ARVEL_DB_REPORT.md) | [V7-BATCH-1 Data-Oriented Core](docs/reports/V7_BATCH_1_REPORT.md)

---

## 5-Language Open-Source Benchmarks (`V5`, Linux AMD EPYC CI)

Measured head-to-head against **C/C++23 (`clang-22 -O3`)**, **Rust (`rustc 1.100.1 -O3`)**, **Zig (`0.14.1 -OReleaseFast`)**, and **Go (`1.26.11`)** on the same Linux CI runner (Run [`50656953617`](https://github.com/ErenAri/arvel/actions/runs/50656953617)) with all ARVEL safety invariants intact (`INV-02` generational arenas, `INV-10` trapping integer arithmetic, zero `unsafe`, zero `-ffast-math`, zero GC, 0 TSan races):

| Open-Source Workload | ARVEL | C / C++23 (`clang-22`) | Rust | Zig | Go | Verification |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **`1brc`** (20M rows, multi-core) | **157.5 ms (#1)** (`271 MB`) | 328.1 ms | 310.9 ms | 647.3 ms | 320.2 ms | Bit-exact SHA-256 across all 5; TSan 0 races |
| **`llama2.c`** (`x86-64-v3`, equal ISA) | **96.9 ms (`1,320 tok/s`, #1)** | 637.6 ms | 649.7 ms | 672.5 ms | 608.2 ms | 128/128 matching tokens; deterministic `std::simd` (`f32x8`) |
| **`llama2.c`** (baseline `x86-64`) | **1,965 ms** (**24.7 MB** RSS) | 1,920 ms | 2,318 ms | 680 ms | 606 ms | 128/128 matching tokens; Tier-1 == Tier-2 bit-exact |
| **`lz4-block`** (16 MiB comp / decomp) | **4,977 / 9,799 MB/s (#1 / #1)** | 2,304 / 6,537 | 1,659 / 5,028 | 1,915 / 5,515 | 1,356 / 1,523 | Bidirectional C <-> ARVEL cross-decompression |
| **`nativejson`** (`twitter` / `citm` / `canada`) | **666 / 991 / 616 MB/s** | 499 / 1,087 / 784 | 795 / 1,188 / 812 | 680 / 1,001 / 678 | 362 / 476 / 350 | Upstream `simdjson-data`; all 5 bit-exact DOM checksums |
| **`redis-resp2`** (16 clients, single / pipe) | **160K / 1.92M req/s** (`p99 207 us`) | 174K / 2.04M | 176K / 1.98M | 181K / 1.96M | 166K / 1.87M | `102,400/102,400` verified; TSan 0 races; `open_sockets=0` |
| **Single-File Build (`redis-resp2`)** | **Dev `135` / Rel `234 ms` (#1 Rel)** | `1,360` / `1,559 ms` | `133` / `314 ms` | `1,799` / `1,021 ms` | `2,750` / `1,594 ms` | Cached `libarvel_rt` (`1.97x` Linux / `2.57x–5.77x` Win) |

Full verbatim reports: [V6-GLOBAL-BENCH](docs/reports/V6_GLOBAL_BENCH_REPORT.md) | [V5-PERF-BREAKTHROUGH](docs/reports/V5_PERF_BREAKTHROUGH_REPORT.md) | [V4-OSS-BENCH-2](docs/reports/V4_OSS_BENCH_2_REPORT.md) | [V4-OSS-BENCH-1](docs/reports/V4_OSS_BENCH_1_REPORT.md)

---

## Global Standardized Benchmarks (`V6` — CLBG / `hanabi1224` & Kostya, Linux AMD EPYC CI)

Measured head-to-head against unmodified standard-library **C (`clang-22 -O3`)**, **Rust (`1.100.1`)**, **Zig (`0.14.1`)**, and **Go (`1.26.11`)** on CI Run [`50664180245`](https://github.com/ErenAri/arvel/actions/runs/50664180245) (median of 3 runs, 100% exact output/SHA-256 verification, 0 TSan races):

| Global Benchmark | ARVEL | C (`clang-22`) | Rust | Zig | Go | Verification |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **`binary-trees`** (`N=19`) | **715.5 ms (#1)** | 1,827.0 ms | 2,171.6 ms | 731.6 ms | 2,961.0 ms | Native `Arena[TreeNode]`; exact CLBG stdout SHA-256 |
| **`n-body`** (`N=20M`, base) | **765.8 ms** (`0.96x` C) | 794.8 ms | 676.7 ms | 621.8 ms | 1,357.9 ms | Exact 9-decimal initial & final energy match |
| **`spectral-norm`** (`N=3500`, 4T, v3) | **300.6 ms** (`1.15x` C) | 260.3 ms | 260.8 ms | 260.3 ms | 259.0 ms | `1.274224153` exact; `task.scope` TSan 0 races |
| **`mandelbrot`** (`N=4000`, 4T, v3) | **341.6 ms** (`1.04x` Rust) | 312.1 ms | 329.5 ms | 331.8 ms | 313.1 ms | 2 MB binary PBM bit-exact SHA-256; TSan 0 races |
| **`fannkuch-redux`** (`N=11`) | **2,299.3 ms** (`1.03x` C) | 2,231.4 ms | 2,102.5 ms | 2,313.6 ms | 2,142.7 ms | Exact `556355` / `Pfannkuchen(11) = 51`; `INV-10` safe |
| **`brainfuck`** (Kostya `bench.b`) | **1,354.0 ms (#1)** | 1,774.4 ms | 1,609.3 ms | 1,399.2 ms | 1,356.9 ms | 100% bit-exact stdout SHA-256 across all 5 |
| **`matmul`** (`N=1000`, `x86-64-v3`) | **289.4 ms (#1)** | 547.9 ms | 547.0 ms | 545.9 ms | 526.8 ms | Deterministic `std::simd::f64x4_dot`; exact `-95.583583` |

---

## Verified Toolchain & Safety Gates (Linux AMD EPYC CI)

| Benchmark / Gate | Verified Measurement |
| :--- | :--- |
| Test Suite (`0` clippy warnings) | **729** workspace tests (Windows & Linux) + **46** Stage 3 bootstrap tests = **775 total** |
| Persistent `task.scope` warm 4-task dispatch | **4.22 us** (elastic pool, deadlock-free nested scopes, `0` TSan races) |
| Warm `arvel daemon` 1-line `.arvel.impl` edit (100K LOC) | **0.277 ms** best / **0.287 ms** median (`bodies_rechecked=1`, 0 API/Layout/Type/Value invalidations) |
| `TPDE-LLVM` Tier-1 pure codegen (100K LOC, 20/20 CGUs) | **14.98x** faster than LLVM `-O0` (`71.77 ms` vs `1,074.97 ms`) |
| `Shared[T]` BRC fast path (50M clone+drop) | **3.80x–12.10x** faster than Atomic `Arc` (`LOCK XADD`) |
| Real-world `-O3` release parity (bit-exact vs Rust/C++20 `-O3`) | `json-arena` **1.26x** Rust / **1.16x** C++, `graph-sssp` **1.32x**, `lru-kv` **1.43x** |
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
