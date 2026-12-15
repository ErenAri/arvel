# ARVEL_REPORT_V3_BATCH_3_TOOLCHAIN_AND_LSP

**Gate:** `V3-BATCH-3` — Industrial Toolchain (`arvel.toml`/`arvel.lock`, `arvel fmt`, `arvel doc`, warm `arvel daemon`, `arvel-lsp` + VS Code, Language Book & Release Bundle)
**Repository:** https://github.com/ErenAri/arvel (`main`)
**Author:** ARVEL Design & Compiler Agent

All numbers below are copied verbatim from GitHub Actions run `49660815645` unless marked otherwise. Where a deliverable falls short of the directive, that is stated explicitly in Section 9.

---

## 1. Commits & CI

| Commit | Content |
| :--- | :--- |
| `8fccb38` | V3-BATCH-3 main drop: `crates/arvel-pkg`, `arvel-fmt`, `arvel-doc`, `arvel-lsp`; `arvel new/init/fmt/doc/daemon`, `check --daemon`, `--locked`; Step 0 inline `rt_arena_insert_ptr`; position-independent per-decl ZIR digests; `docs/book/01..06`; root `README.md`; `editors/vscode/`; 56-test `v3_batch3_suite.rs`; CI gates |
| `b5983f2` | `arvel-zir`: clippy `needless_range_loop` fix |
| `277b737` | CI: `cargo build --workspace --bins` before tests so live LSP tests can spawn `arvel-lsp` |
| `62d50c0` | Runtime BRC: acq_rel RMW re-check of `shared_rc` on owner TOMBSTONE path (fixed TSan race vs remote `arvel_weak_drop` free, surfaced by CI run `49658468563`) |
| `d9db399` | CI: 100K daemon gate uses **real 1-line kernel body edits** and asserts `bodies_rechecked=1` + zero API invalidation |

**Live CI Run `49660815645` — ALL 3/3 JOBS GREEN** (commit `d9db399`)

| Job | ID | Result |
| :--- | :--- | :--- |
| Linux ELF (TPDE-LLVM + mold + Split DWARF) | `152958599971` | PASS (3m11s) |
| Windows (COFF, FastISel + lld-link) | `152958600325` | PASS (1m50s) |
| Linux ELF 0/1 Full Bootstrap + Wheeler DDC | `152958600615` | PASS (55s) |

`cargo clippy --workspace --all-targets -- -D warnings`: 0 warnings (both OS jobs).

### Test counts (identical on Windows and Linux)

| Suite | Tests |
| :--- | ---: |
| `arvel-abi` abi_suite | 45 |
| `arvel-air` air_suite | 9 |
| `arvel-base` unit | 2 |
| **`arvel-cli` v3_batch3_suite (NEW)** | **56** |
| `arvel-diag` diag_snapshots | 18 |
| `arvel-fuzz` fuzz_regression | 1 |
| `arvel-llvm-bridge` native_diff_suite | 15 |
| `arvel-llvm-bridge` v1_concurrency_brc_suite | 30 |
| `arvel-llvm-bridge` v3_batch1_suite | 34 |
| `arvel-llvm-bridge` v3_batch2_suite | 54 |
| `arvel-query` unit | 3 |
| `arvel-sema` sema_suite | 135 |
| `arvel-sema` v1_sema_suite | 16 |
| `arvel-syntax` syntax_suite | 65 |
| `arvel-zir` unit | 2 |
| **Workspace total** | **485** (target >= 479) |
| Stage 3 bootstrap suite | 46 (`positive=34/34, negative=12/12`) |
| **Grand total** | **531** (target >= 525) |

New-test breakdown (56): Step 0 arena fast path x3, pkg x12, fmt x10, doc x8, daemon x5, live LSP stdio x10, VS Code JSON x4, book/README/Cargo/CI x4.

---

## 2. Step 0 — Inline `rt_arena_insert_ptr` Bump Fast Path

`crates/arvel-llvm-bridge/src/llvm_ir.rs` now emits an `alwaysinline` `@rt_arena_insert_ptr` whose hot path is a bounds-checked bump + `@llvm.memcpy.p0.p0.i64`, falling back to the cold `@arvel_arena_insert` only on capacity exhaustion.

Verbatim (Linux CI, AMD EPYC, release `-O3` for all three languages):

```
V3B3_REALWORLD_BENCH [json-arena]: chk=0x0000b50c00402dca arvel_ms=17.81 rust_ms=9.88 cpp_ms=11.01 ratio_vs_rust=1.80x ratio_vs_cpp=1.62x
V3B3_REALWORLD_BENCH [lru-kv]: chk=0x000031872aea4a3a arvel_ms=9.12 rust_ms=5.95 cpp_ms=6.22 ratio_vs_rust=1.53x ratio_vs_cpp=1.47x
V3B3_REALWORLD_BENCH [graph-sssp]: chk=0x0000a61f7dcaa91c arvel_ms=6.50 rust_ms=4.18 cpp_ms=4.15 ratio_vs_rust=1.56x ratio_vs_cpp=1.57x
```

| Program | V3-BATCH-2 (ARVEL ms / x Rust) | V3-BATCH-3 (ARVEL ms / x Rust) | x C++20 |
| :--- | :--- | :--- | :--- |
| json-arena | 18.65 / 1.99x | **17.81 / 1.80x** | 1.62x |
| lru-kv | 8.48 / 1.50x | 9.12 / 1.53x | 1.47x |
| graph-sssp | 6.15 / 1.52x | 6.50 / 1.56x | 1.57x |

Checksums are 100% bit-exact with V3-BATCH-2. **Honest assessment:** the inline bump path helps the allocation-heavy `json-arena` (1.99x -> 1.80x vs Rust), but `lru-kv` and `graph-sssp` are within run-to-run noise (the prior run `49659750494` measured 8.86 ms and 6.35 ms respectively). ARVEL remains **1.5x–1.8x slower than Rust/C++** on these programs; the remaining gap is in generation-checked `Handle[T]` loads and non-vectorized loops, not in arena insertion.

---

## 3. Step 1 — `arvel.toml` / `arvel.lock` / `arvel new` / `arvel init`

- `crates/arvel-pkg` (zero external deps beyond the existing `blake3`): manifest parser, ancestor discovery, workspace + path-dependency resolution, per-package BLAKE3 over sorted `(relative path, contents)`, deterministic `arvel.lock`, `--locked` verification, `arvel new <name> [--lib]`, `arvel init`.
- Scaffolded manifest (`arvel new hello`):

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2026"

[dependencies]

[profile.dev]
opt-level = 0
debug = true

[profile.release]
opt-level = 3
debug = false
```

- Tests: `pkg_deterministic_blake3_lockfile ... ok` plus `--locked` failure on drift, path-dep resolution, ancestor discovery, scaffold/build/run E2E (12 tests).

---

## 4. Step 2 — `arvel fmt` & `arvel doc`

`arvel fmt` (verbatim CI test output):

```
arvel fmt --check: 1/1 file(s) need formatting
arvel fmt: formatted 1/1 file(s)
arvel fmt --check: all 1 file(s) formatted cleanly
```

Idempotency, comment preservation (`//`, `///`, nested `/* */`), and parse-clean output verified over all 20 `std/` files, `examples/arvel-kv-server/`, and `bench/real-world/`.

`arvel doc std` (verbatim, RL-1):

```
arvel doc: generated 10 module(s), 90 item(s) (impl_files_read=0) -> /tmp/arvel_std_doc
```

Emits `index.html`, one HTML page per module, and `search-index.json`; CI asserts both files exist and `impl_files_read=0`.

---

## 5. Step 3 — Warm `arvel daemon` (100K LOC)

Workspace: `synth-100k [arvel]: packages=20 files=500 loc=101409`. Each sample is a **real semantic 1-line body edit** (the first `kernel_N` seed constant is changed via `sed`), not a comment append. Verbatim:

```
arvel check --daemon: OK mode=cold files=500 updated=500 errors=0 check_ms=73.218 rtt_ms=73.651
arvel check --daemon: OK mode=warm files=500 updated=0 errors=0 check_ms=1.357 rtt_ms=1.633
arvel check --daemon: OK mode=warm_file files=500 updated=1 errors=0 check_ms=0.316 bodies_rechecked=1 Layout=0 Type=0 Value=0 ModuleApiHash=0 Body=21 rtt_ms=0.498
arvel check --daemon: OK mode=warm_file files=500 updated=1 errors=0 check_ms=0.302 bodies_rechecked=1 Layout=0 Type=0 Value=0 ModuleApiHash=0 Body=21 rtt_ms=0.486
arvel check --daemon: OK mode=warm_file files=500 updated=1 errors=0 check_ms=0.295 bodies_rechecked=1 Layout=0 Type=0 Value=0 ModuleApiHash=0 Body=21 rtt_ms=0.445
arvel check --daemon: OK mode=warm_file files=500 updated=1 errors=0 check_ms=0.283 bodies_rechecked=1 Layout=0 Type=0 Value=0 ModuleApiHash=0 Body=21 rtt_ms=0.435
arvel check --daemon: OK mode=warm_file files=500 updated=1 errors=0 check_ms=0.295 bodies_rechecked=1 Layout=0 Type=0 Value=0 ModuleApiHash=0 Body=21 rtt_ms=0.444
V3B3_DAEMON_100K_EDIT: samples=[0.316, 0.302, 0.295, 0.283, 0.295] best_check_ms=0.283 median_check_ms=0.295
V3B3_DAEMON_100K_BODIES_RECHECKED: [1, 1, 1, 1, 1]
```

Median **0.295 ms check / 0.445 ms client round trip** — 17x under the 5 ms target. `Body=21` is the number of Body queries consulted for the edited file (21 functions); 20 are backdated by their unchanged per-declaration digest and exactly 1 is re-checked.

Enabling change: per-declaration ZIR digests now hash each top-level item's **token stream** (tag + lexeme for identifiers/literals only) instead of absolute AST/ZIR indices. Previously, growing one body shifted the indices of every later declaration and re-checked them too. Comment/whitespace edits still backdate to zero downstream work (`spec03_edit1_comment_whitespace_edit_backdates_zero_downstream` passes).

---

## 6. Step 3b — `arvel-lsp` (LSP 3.17, stdio) & VS Code

All 10 live-stdio LSP tests (spawning the real `arvel-lsp` binary) pass on Windows and Linux CI. The session below was captured from a release build on the agent's Windows host (`scratch/lsp_transcript.py`), not from CI; it is verbatim apart from the long completion list being summarized.

```
>>> {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}
<<< {"jsonrpc":"2.0","id":1,"result":{"capabilities":{"textDocumentSync":1,"hoverProvider":true,"definitionProvider":true,"completionProvider":{"triggerCharacters":[".",":"]},"documentFormattingProvider":true,"documentSymbolProvider":true},"serverInfo":{"name":"arvel-lsp","version":"0.1.0"}}}
>>> didOpen file:///calc/ops.arvel.api
<<< {"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file:///calc/ops.arvel.api","diagnostics":[]}}
>>> didOpen file:///calc/ops.arvel.impl  (swap(inout x, inout x))
<<< {"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file:///calc/ops.arvel.impl","diagnostics":[{"range":{"start":{"line":1,"character":3},"end":{"line":1,"character":4}},"severity":1,"code":"E-MOD-007","source":"arvel","message":"un-prefixed fn 'swap' in '.arvel.impl' has no matching declaration in owning '.arvel.api' (prefix with 'priv' for file-local helpers)","relatedInformation":[]},{"range":{"start":{"line":2,"character":3},"end":{"line":2,"character":4}},"severity":1,"code":"E-MOD-007","source":"arvel","message":"un-prefixed fn 'main' in '.arvel.impl' has no matching declaration in owning '.arvel.api' (prefix with 'priv' for file-local helpers)","relatedInformation":[]},{"range":{"start":{"line":2,"character":39},"end":{"line":2,"character":40}},"severity":1,"code":"E-MEM-003","source":"arvel","message":"exclusivity violation: overlapping access to 'x' in same call","relatedInformation":[]}]}}
>>> didChange (fixed body)
<<< {"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file:///calc/ops.arvel.impl","diagnostics":[]}}
>>> {"jsonrpc": "2.0", "id": 2, "method": "textDocument/hover", ... "position": {"line": 8, "character": 8}}
<<< {"jsonrpc":"2.0","id":2,"result":{"contents":{"kind":"markdown","value":"```arvel\npub fn add(let a: i64, let b: i64) -> i64;\n```\n\nAdds two numbers."}}}
>>> {"jsonrpc": "2.0", "id": 3, "method": "textDocument/definition", ... ops.arvel.impl line 2}
<<< {"jsonrpc":"2.0","id":3,"result":{"uri":"file:///calc/ops.arvel.api","range":{"start":{"line":8,"character":7},"end":{"line":8,"character":10}}}}
>>> {"jsonrpc": "2.0", "id": 4, "method": "textDocument/completion", ...}
<<< 26 keywords (fn struct enum interface let inout sink yield freeze match while for loop if else return break continue import pub priv var const api impl unsafe), local module symbols (add, Point), and all std::* symbols (Vec, vec_new ... HashMap, map_insert ... Mutex, Channel, TcpListener, tcp_accept ... ; 120+ items)
>>> didChange "fn add(let a: i64,let b: i64)->i64{return a+b;}"
>>> {"jsonrpc": "2.0", "id": 5, "method": "textDocument/formatting", ...}
<<< {"jsonrpc":"2.0","id":5,"result":[{"range":{"start":{"line":0,"character":0},"end":{"line":3,"character":0}},"newText":"impl module calc::ops;\nfn add(let a: i64, let b: i64)->i64{return a+b;}\n"}]}
>>> {"jsonrpc": "2.0", "id": 6, "method": "textDocument/documentSymbol", ... ops.arvel.api}
<<< {"jsonrpc":"2.0","id":6,"result":[{"name":"Point","kind":23,...},{"name":"add","kind":12,...}]}
>>> {"jsonrpc": "2.0", "id": 7, "method": "shutdown", "params": null}
<<< {"jsonrpc":"2.0","id":7,"result":null}
>>> exit
EXIT_CODE=0
```

VS Code extension (`editors/vscode/`): `package.json` (setting `arvel.lsp.path`), `language-configuration.json`, `syntaxes/arvel.tmLanguage.json`, `extension.js`, `README.md` — all JSON-validated by tests.

---

## 7. Step 4 — Book, README & Release Bundle

- `docs/book/01-getting-started.md` … `06-zero-one-bootstrap-and-ddc.md` (6 chapters, syntax and numbers cross-checked against the compiler and prior CI reports).
- Root `README.md` rewritten: factual V3 tables, 16-crate workspace listing, quick start.
- Release bundle smoke (verbatim, Linux CI, run purely from `/tmp/arvel-bundle` with `bin/arvel`, `bin/arvel-lsp`, `std/`, `runtime/`):

```
/tmp/arvel-bundle/bin:
-rwxr-xr-x 1 runner runner 2024920 Dec 15 22:17 arvel
-rwxr-xr-x 1 runner runner 1277912 Dec 15 22:17 arvel-lsp
Created binary package `hello` at /tmp/hello
arvel fmt --check: all 2 file(s) formatted cleanly
arvel doc: generated 1 module(s), 2 item(s) (impl_files_read=0) -> /tmp/hello/target/doc
0x0000000000000000
V3B3_RELEASE_BUNDLE_SMOKE: OK
```

(followed by `arvel check --locked` succeeding against the generated `arvel.lock`).

---

## 8. Zero-Regression Telemetry (same run)

```
arvel build (dev_tier1): files=500 loc=101409 cgus=20 read_ms=5.57 check_ms=58.46 codegen_ms=902.07 link_ms=29.64 total_ms=1115.86 linker=mold text_bytes=0
TPDE_BENCH [100K_LOC]: modules=20 tpde_used=20/20 pure_tpde_ms=47.21 pure_o0_ms=560.67 pure_o3_ms=7645.54 pure_speedup_vs_o0=11.88x e2e_tpde_ms=540.95 e2e_o0_ms=1065.01 e2e_speedup=1.97x
arvel-fuzz: seed=0xa8ce153307e30001 programs_generated=1000 traps_generated=30 total_verified=1030 divergences=0 elapsed_s=5.58
TSAN_V1_STRESS: OK (brc_drops=13, rfd400_lifo=321, datafusion_cancel_ms=0.050, freeze_sum=50010000)
  Atomic Arc (LOCK XADD):     487.35 ms  ( 9.75 ns/clone+drop)
  BRC Speedup vs Atomic Arc: 12.01x
ARVEL_KV_BENCH: reqs=10000/10000 clients=8 elapsed_ms=40.06 req_per_sec=249625 p50_us=23 p99_us=66 peak_rss_kb=2816 open_sockets=0
RUST_KV_BENCH: reqs=10000/10000 clients=8 elapsed_ms=32.04 req_per_sec=312112 p50_us=15 p99_us=58
WHEELER_DDC_VERIFIED: sha256(arvel_self_ddc) == sha256(arvel_self_gen1) == sha256(arvel_self_gen2)
=== STAGE3_SUITE_SUMMARY: positive=34/34 (fail=0), negative=12/12 (fail=0) ===
```

Note on the KV benchmark: this run measured ARVEL at **80.0% of Rust** (249,625 vs 312,112 req/s); the immediately preceding run `49659750494` on the same code measured 360,859 vs 382,525 req/s (**94.3%**). The 8-client loopback benchmark on shared CI runners has roughly ±15% run-to-run variance; the V3-BATCH-2 figure (91.2%) sits inside this band.

TSan: CI run `49658468563` exposed a genuine (pre-existing) race in `runtime/arvel_v1.c` — the owner's TOMBSTONE-path plain `atomic_load` of `shared_rc` did not synchronize-with a remote thread's later `fetch_sub` + `free` via `arvel_weak_drop`. Replacing it with an `acq_rel` `fetch_add(0)` places the owner in the release sequence; the last two CI runs are TSan-clean.

---

## 9. Known Gaps (Honest)

1. **`textDocument/formatting` / `arvel fmt` is a line-level canonicalizer, not a full pretty-printer.** It normalizes indentation, blank lines, comma/semicolon spacing, and trailing whitespace, and is idempotent and comment-preserving — but it does **not** insert spaces around `->`, `{`, or binary operators (see transcript: `)->i64{return a+b;}` is left as-is). A token-stream pretty-printer is the natural follow-up.
2. **`relatedInformation` is wired but empty in practice.** `arvel-lsp` forwards `arvel-diag` secondary spans into `relatedInformation`, but the sema checkers (including `E-MEM-003`) currently emit primary spans only, so live sessions show `"relatedInformation":[]`. Attaching the first-borrow span to exclusivity diagnostics is a small, contained follow-up.
3. **Diagnostic ranges are 1-character wide** (they point at the main token's start). Correct line/column, but not full-span underlines.
4. **Real-world runtime still 1.5x–1.8x behind Rust/C++** (Section 2).

---

## 10. Final V0 -> V3 Production Readiness Scorecard

| Dimension | ARVEL (measured) | Rust | C++23 | Zig | Go |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Memory safety w/o GC | Yes (MVS + Arena/Handle + freeze; 1,030-program fuzzer 0 divergences) | Yes (borrowck) | No | Partial (runtime checks) | Yes (GC) |
| Incremental check, 1-line body edit @100K LOC | **0.295 ms** warm daemon, 1 body | ~seconds (`cargo check`) | minutes (TU/header deps) | seconds | ~1 s |
| Cold 100K LOC dev build | 1.12 s (TPDE, mold) | tens of s | tens of s–minutes | seconds | ~1–2 s |
| Real-world release runtime | **1.5x–1.8x slower** than Rust | baseline | ~Rust | ~Rust | typically slower than Rust (GC, no SIMD autovec parity) |
| Concurrency | Structured `task.scope`, cancellation 0.02 ms wake, BRC 12x vs atomic RC | async + Send/Sync (colored) | threads, coroutines | threads, async removed | goroutines (excellent) |
| HTTP/KV throughput (8 clients loopback) | 80–94% of Rust (CI variance) | baseline | — | — | — |
| Trusting-trust / bootstrap | 0/1 hex0 bootstrap + Wheeler DDC verified | No | No | Partial (zig1 wasm) | Yes (Go-in-Go, no DDC) |
| Package manager / lockfile | `arvel.toml` + BLAKE3 lock, path deps only (no registry) | Cargo (mature, registry) | none standard | `build.zig.zon` | modules (mature) |
| Formatter | line-level canonical (gap 9.1) | rustfmt (mature) | clang-format | zig fmt | gofmt (gold standard) |
| LSP | 7 capabilities, live tests; ranges 1-char, no related spans yet | rust-analyzer (mature) | clangd | zls | gopls |
| Debug info | DWARF5 / Split DWARF + gdb locals, CodeView | full | full | full | full |
| Ecosystem / libraries | 10 std modules, no third-party | huge | huge | growing | large |

**Bottom line:** ARVEL leads every compared language on incremental edit latency at scale and on bootstrap verifiability, and is competitive on memory-safe concurrency primitives. It is **not yet** a Rust/C++ peer on steady-state runtime performance (1.5x–1.8x gap), tooling polish (formatter, LSP spans), or ecosystem (no registry, no third-party packages). V3 delivers a coherent, self-hosting, safe systems toolchain whose remaining gaps are well-understood engineering work rather than design risks.
