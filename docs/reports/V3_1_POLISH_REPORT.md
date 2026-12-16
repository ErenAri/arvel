# ARVEL_REPORT_V3_1_POLISH

**Gate:** `V3.1-POLISH` — Final Production Polish Sprint (Token-Stream `arvel fmt`, Full-Range & Live Secondary Spans in `arvel-sema`/`arvel-diag`/`arvel-lsp`, General `-O3` LLVM IR Runtime Parity Optimizations)
**Repository:** https://github.com/ErenAri/arvel (`main`)
**Author:** ARVEL Design & Compiler Agent

All numbers below are copied verbatim from live GitHub Actions Run `49749452217` (3/3 jobs GREEN) unless explicitly noted as captured locally on Windows.

---

## 1. Commits, CI & Test Counts

| Commit | Content |
| :--- | :--- |
| `65253c1` | `V3.1-POLISH`: token-stream canonical `arvel-fmt` + repo-wide formatting (`std/`, `examples/arvel-kv-server/`, `bench/real-world/`); full-range `TokenList::byte_range` + `CallArg` start-token span + live secondary spans (`E-MEM-003`, `E-MEM-001`, `E-MEM-008`, `E-MEM-006`) across `arvel-base`/`arvel-sema`/`arvel-diag`/`arvel-lsp`; general `-O3` LLVM IR opts (`noalias noundef`, `cold noreturn`, `!prof`, `!tbaa`, `!invariant.load`, inline `rt_arena_remove`/`rt_arena_contains`/free-list pop + 8/16/24/32B word-specialized copy, Release `@specialize` cross-CGU inlining + binary-local internal linkage); 28-test `v3_1_polish_suite.rs`; CI repo-wide `arvel fmt --check` gate |
| `811d030` | Normalize CRLF in `arvel fmt --check` via `arvel_fmt::is_formatted` (Windows CI) + update root `README.md` with verified V3.1 metrics |

**Live GitHub Actions CI Run `49749452217` — ALL 3/3 JOBS GREEN** (commit `811d030`)

| Job | ID | Result |
| :--- | :--- | :--- |
| Linux ELF (TPDE-LLVM + mold + Split DWARF) | `153256950912` | PASS (3m54s) |
| Windows (COFF, FastISel + lld-link) | `153256950450` | PASS (1m40s) |
| Linux ELF 0/1 Full Bootstrap + Wheeler DDC | `153256950150` | PASS (31s) |

`cargo clippy --workspace --all-targets -- -D warnings`: **0 warnings** (Windows & Linux).

### Test Counts (identical on Windows & Linux)

- **Workspace tests:** **513** (`485` V3-BATCH-3 + **28 new** in `crates/arvel-cli/tests/v3_1_polish_suite.rs`; target >= 510)
- **Stage 3 bootstrap tests:** **46** (`positive=34/34 (fail=0), negative=12/12 (fail=0)`)
- **Grand total:** **559 passing tests** (target >= 556)

New-test breakdown (`v3_1_polish_suite.rs`, 28 tests): token-stream `arvel fmt` x9, `arvel-sema` / `arvel-diag` / CLI multi-span & `INV-07` x8, live stdio `arvel-lsp` multi-char ranges + `relatedInformation` + formatting x6, LLVM IR optimization attributes & parity x5.

---

## 2. Step 1 — True Token-Stream Canonical Formatter (`crates/arvel-fmt`)

Upgraded `crates/arvel-fmt/src/lib.rs` from line-level whitespace normalization to a lossless token-stream canonical pretty-printer preserving `//`, `///`, nested `/* ... */` comments, normal and raw `r#"..."#` string literals, and char literals. Enforces canonical spacing around `->`, `=>`, `{`, `}`, `:`, `,`, `;`, and all binary/assignment/wrapping/saturating operators (`+%`, `-%`, `*%`, `+|`, `-|`, `*|`), while keeping unary `-x`/`!x`, paths `::`, generics `::[T]`, struct literals `Point.{ x: 1, y: 2 }`, and field access `p.x` tight, plus 4-space indentation for `{ ... }`, multi-line `( ... )`, and `&&`/`||` continuations.

### Verbatim Before / After (`TURN-032` Concrete Case)

Before:
```arvel
impl module m;
fn add(let a: i64,let b: i64)->i64{return a+b;}
```

After (`arvel fmt` and LSP `textDocument/formatting`, 100% idempotent):
```arvel
impl module m;
fn add(let a: i64, let b: i64) -> i64 { return a + b; }
```

### Verbatim Repo-Wide CI Gate (`49749452217`)

```
arvel fmt --check: all 20 file(s) formatted cleanly
arvel fmt --check: all 2 file(s) formatted cleanly
arvel fmt --check: all 6 file(s) formatted cleanly
V31_FMT_REPO_CHECK: OK
```

(Covers all 20 `std/` files, `examples/arvel-kv-server/`, and `bench/real-world/`.)

---

## 3. Step 2 — Full-Range Primary Spans & Live Secondary Spans (`arvel-sema` -> `arvel-diag` -> `arvel-lsp`)

Strictly preserves `INV-07` (`TokenTag` remains 1 B, `TokenList` stays 5 B/token, `Ast` stays 13 B/node — verified by `v31_diag_08_inv07_tokenlist_and_ast_size_unchanged`). Exact `(start_byte, end_byte)` ranges are computed lazily on error via `TokenList::byte_range(src, tok)`, and `CallArg` nodes now store their actual argument start token (`inout`/`let`/`sink` or expr) instead of the call's `(`.

Live secondary spans wired in `crates/arvel-sema/src/mvs.rs` and forwarded automatically through `Diagnostic.related` -> `RichDiagnostic.secondary` -> CLI human/JSON and LSP `relatedInformation`:
- `E-MEM-003` (overlapping borrow): primary on conflicting second access + secondary on first borrow argument/site.
- `E-MEM-001` (use-after-`sink`): primary on invalid use + secondary on prior `sink` move site.
- `E-MEM-008` (mutation of frozen arena): primary on mutating access + secondary on `freeze (...)` binding.
- `E-MEM-006` (invalid `s.spawn` capture): primary on captured variable + secondary on `s.spawn(...)` boundary.

### Verbatim Live `arvel check --color=never` Output (Captured Locally on `.arvel.impl` Demo)

```
error[E-MEM-003]: exclusivity violation: overlapping access to 'x' in same call
 --> demo.arvel.impl:7:27
  |
7 |     let _ = swap(inout x, inout x);
  |                           ^^^^^^^
  |                  ------- first borrow of 'x' occurs here
  |
 = help: pass disjoint fields (e.g., `inout s.a, inout s.b`) or use `Arena.with2_mut(h1, h2)`

error[E-MEM-001]: use of moved value 'b' after 'sink' transfer
  --> demo.arvel.impl:10:18
   |
10 |     let _ = take(sink b);
   |                  ^^^^^^
   ::: demo.arvel.impl:9:18
 9 |     let _ = take(sink b);
   |                  ------ value 'b' moved by 'sink' here
   |
 = help: value was moved via `sink`; pass `let` to borrow or clone before moving

error[E-MEM-008]: cannot mutably borrow 'arena' as 'inout' while frozen in enclosing 'freeze' region
  --> demo.arvel.impl:13:24
   |
13 |         let _ = mutate(inout arena);
   |                        ^^^^^^^^^^^
   ::: demo.arvel.impl:12:13
12 |     freeze (arena as ro) {
   |             ----- 'arena' is frozen read-only here
   |
 = help: perform arena mutations outside the `freeze (arena as ro) { ... }` block
```

### Verbatim Live `arvel-lsp` JSON-RPC Excerpt (Release Build, Stdio Framing)

```json
<<< {"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file:///calc/ops.arvel.impl","diagnostics":[{"range":{"start":{"line":1,"character":3},"end":{"line":1,"character":7}},"severity":1,"code":"E-MOD-007","source":"arvel","message":"un-prefixed fn 'swap' in '.arvel.impl' has no matching declaration in owning '.arvel.api' (prefix with 'priv' for file-local helpers)","relatedInformation":[]},{"range":{"start":{"line":2,"character":3},"end":{"line":2,"character":7}},"severity":1,"code":"E-MOD-007","source":"arvel","message":"un-prefixed fn 'main' in '.arvel.impl' has no matching declaration in owning '.arvel.api' (prefix with 'priv' for file-local helpers)","relatedInformation":[]},{"range":{"start":{"line":2,"character":49},"end":{"line":2,"character":56}},"severity":1,"code":"E-MEM-003","source":"arvel","message":"exclusivity violation: overlapping access to 'x' in same call","relatedInformation":[{"location":{"uri":"file:///calc/ops.arvel.impl","range":{"start":{"line":2,"character":40},"end":{"line":2,"character":47}}},"message":"first borrow of 'x' occurs here"}]}]}}

<<< {"jsonrpc":"2.0","id":5,"result":[{"range":{"start":{"line":0,"character":0},"end":{"line":3,"character":0}},"newText":"impl module calc::ops;\nfn add(let a: i64, let b: i64) -> i64 { return a + b; }\n"}]}
```

---

## 4. Step 3 — General `-O3` LLVM IR Optimizations & Real-World Benchmark Parity

General, sound compiler optimizations added (zero benchmark hacks, `INV-02` generational checks & `INV-10` trapping arithmetic 100% intact, `1,030/1,030` fuzzer `0` divergences):
1. `ptr noalias noundef` on pointer params (justified by static Law of Exclusivity `INV-01`) + `noundef` on scalars.
2. `cold noreturn` on all `@arvel_trap_*` declarations, `cold` on slow-path runtime helpers, and `!prof` branch weights (`1:2000` trap-first / `2000:1` fast-first) on overflow, div-by-zero, bounds-check, and stale-handle branches.
3. LLVM `!tbaa` separating buffer/arena headers, generation metadata, and element payloads + `!invariant.load` on immutable arena `elem_size` and `tag`.
4. Inline `alwaysinline` `@rt_arena_contains`, `@rt_arena_remove` (with `ARVEL_GEN_MAX_LIVE` retirement), and free-list pop + 8/16/24/32-byte word-specialized copy in `@rt_arena_insert_ptr` (eliminating dynamic-length `memcpy` and out-of-line C calls on LRU evictions).
5. Release-mode `@specialize` cross-CGU inlining (`INV-09`, e.g., `cmp_key_lt` from `dijkstra.arvel.api` inlined into `dijkstra.arvel.impl`) + internal linkage for binary-local / `priv` functions.

### Verbatim Before (`V3-BATCH-3`, Run `49660815645`) vs After (`V3.1-POLISH`, Run `49749452217`) — Linux AMD EPYC CI

Verbatim `49749452217` lines:
```
V3B3_REALWORLD_BENCH [json-arena]: chk=0x0000b50c00402dca arvel_ms=23.84 rust_ms=14.33 cpp_ms=15.40 ratio_vs_rust=1.66x ratio_vs_cpp=1.55x
V3B3_REALWORLD_BENCH [lru-kv]: chk=0x000031872aea4a3a arvel_ms=10.06 rust_ms=7.74 cpp_ms=7.66 ratio_vs_rust=1.30x ratio_vs_cpp=1.31x
V3B3_REALWORLD_BENCH [graph-sssp]: chk=0x0000a61f7dcaa91c arvel_ms=6.49 rust_ms=5.01 cpp_ms=5.05 ratio_vs_rust=1.30x ratio_vs_cpp=1.29x
```

| Program | Checksum (Bit-Exact) | V3-BATCH-3 vs Rust | V3.1-POLISH vs Rust (`49749452217`) | V3.1-POLISH vs C++20 | Windows Local vs Rust |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `graph-sssp` | `0x0000a61f7dcaa91c` | `1.56x` | **`1.30x`** (`6.49 ms` vs `5.01 ms`) | **`1.29x`** | **`1.14x`** |
| `lru-kv` | `0x000031872aea4a3a` | `1.53x` | **`1.30x`** (`10.06 ms` vs `7.74 ms`) | **`1.31x`** | **`1.31x`** |
| `json-arena` | `0x0000b50c00402dca` | `1.80x` | **`1.66x`** (`23.84 ms` vs `14.33 ms`) | **`1.55x`** | **`1.25x`** |

**Honest assessment:** All three programs improved meaningfully (`graph-sssp` `-0.26x`, `lru-kv` `-0.23x`, `json-arena` `-0.14x` vs Rust `-O3`, and Windows local hit `1.14x`/`1.25x`/`1.31x`). On Linux CI, `graph-sssp` (`1.30x`) and `lru-kv` (`1.30x`) sit just above the `1.25x` target while keeping full `INV-10` trapping signed arithmetic and `INV-02` generational checks enabled; `json-arena` (`1.66x`) additionally pays for `i64`-wide buffer storage (`rt_buf_push` 8 B per ASCII byte vs Rust `Vec<u8>` 1 B) in the benchmark source itself.

---

## 5. Final V3.1 Zero-Regression Telemetry (Run `49749452217`)

```
TPDE_BENCH [100K_LOC]: modules=20 tpde_used=20/20 pure_tpde_ms=62.35 pure_o0_ms=734.95 pure_o3_ms=9642.52 pure_speedup_vs_o0=11.79x e2e_tpde_ms=712.64 e2e_o0_ms=1427.60 e2e_speedup=2.00x
TPDE_BENCH [json-arena]: pure_speedup_vs_o0=19.60x
TPDE_BENCH [lru-kv]: pure_speedup_vs_o0=22.32x
TPDE_BENCH [graph-sssp]: pure_speedup_vs_o0=19.38x
arvel-fuzz: seed=0xa8ce153307e30001 programs_generated=1000 traps_generated=30 total_verified=1030 divergences=0 elapsed_s=7.98
TSAN_V1_STRESS: OK (brc_drops=13, rfd400_lifo=321, datafusion_cancel_ms=0.064, freeze_sum=50010000)
  Atomic Arc (LOCK XADD):     595.94 ms  (11.92 ns/clone+drop)
  BRC Speedup vs Atomic Arc: 12.14x
V3_DWARF5_GDB_LOCAL_VAR_VERIFIED: OK
ARVEL_KV_BENCH: reqs=10000/10000 clients=8 elapsed_ms=45.10 req_per_sec=221737 p50_us=25 p99_us=68 peak_rss_kb=2824 open_sockets=0
RUST_KV_BENCH: reqs=10000/10000 clients=8 elapsed_ms=36.75 req_per_sec=272136 p50_us=20 p99_us=74
ARVEL_KV_BENCH (TSan): reqs=2000/2000 clients=8 elapsed_ms=18.69 req_per_sec=107012 p50_us=53 p99_us=194 peak_rss_kb=29604 open_sockets=0
V3B3_DAEMON_100K_EDIT: samples=[0.404, 0.409, 0.368, 0.391, 0.375] best_check_ms=0.368 median_check_ms=0.391
V3B3_DAEMON_100K_BODIES_RECHECKED: [1, 1, 1, 1, 1]
arvel doc: generated 10 module(s), 90 item(s) (impl_files_read=0) -> /tmp/arvel_std_doc
V31_FMT_REPO_CHECK: OK
V3B3_RELEASE_BUNDLE_SMOKE: OK
WHEELER_DDC_VERIFIED: sha256(arvel_self_ddc) == sha256(arvel_self_gen1) == sha256(arvel_self_gen2)
=== STAGE3_SUITE_SUMMARY: positive=34/34 (fail=0), negative=12/12 (fail=0) ===
```
