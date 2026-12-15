# ARVEL V1-CONCURRENCY-BRC Gate Report

- **Gate:** `V1-CONCURRENCY-BRC`
- **Repository:** `https://github.com/ErenAri/arvel` (branch `main`)
- **Commits:**
  - `b5a400b` — Step 0: Direct `CanonIrView -> llvm::IRBuilder` pure `TPDE-LLVM` timer, inline LLVM GEP + `!invariant.load` for `Arena`/`Buf`, implicit call-site `let`
  - `f52bd28` — Steps 1–3: Biased Reference Counting (`Shared[T]` / `Weak[T]`), colorless `task.scope` / `CancelToken` / 1024-tick cooperative budgets, `@deny(shared_cycles)` (`E-MEM-010`), 46 new V1 tests, Linux ThreadSanitizer (TSan) stress gate, and V1 benchmarks
- **Live CI Run:** GitHub Actions Run **`49584554254`** — **100% GREEN** on BOTH:
  - Windows (`ID 152684819080`, 2m56s): `clippy -D warnings` + all 323 workspace tests
  - Linux ELF (`ID 152684819624`, 3m43s): Live C++20 `TPDE-LLVM` + `mold 2.30.0` + `clippy -D warnings` + all 323 workspace tests + 1,030-program differential fuzzer + **TSan stress gate (0 data races)** + V1 benchmarks
- **Total Passing Tests:** **323** (`277` V0.5 baseline + **46 new V1 tests** = 16 `v1_sema_suite` + 30 `v1_concurrency_brc_suite`; exceeds `>= 40` gate)

---

## 1. Step 0 Closure — Pure In-Memory `TPDE-LLVM` Speedup & Real-World Runtime

### 1.1 Pure In-Memory `TPDE-LLVM` vs LLVM `-O0` vs LLVM `-O3` (Live Linux ELF CI Run `49584554254`)

In `crates/arvel-llvm-bridge/cpp/arvel_llvm_bridge.cpp` and `arvel_tpde_bench.cpp`, we separated `llvm::parseAssembly` text `.ll` parse time from pure in-memory `llvm::Module -> ELF .o` codegen (`codegen_only_ms`), AND added a direct flat-POD `ArvelCanonModuleView -> llvm::IRBuilder -> TPDE-LLVM` bridge (`arvel_bridge_compile_canon_view`) bypassing text `.ll` serialization completely (`CANON_VIEW_IRBUILDER_TPDE: ok used_tpde=1 obj_bytes=1040 pure_cg_ms=0.025`).

| Workload | Modules (`tpde_used`) | Pure `TPDE-LLVM` (ms) | Pure LLVM `-O0` (ms) | Pure LLVM `-O3` (ms) | **Pure Speedup vs `-O0`** | End-to-End `.ll`+CG Speedup | Bit-Exact Parity (`TPDE == O3`) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| `100K_LOC` | 20/20 | **15.19 ms** | 266.08 ms | 2462.00 ms | **17.51x** (162.1x vs `-O3`) | 3.21x | `0x000099cf86ab3ad1` |
| `json-arena` | 1/1 | **0.21 ms** | 4.84 ms | 68.27 ms | **22.88x** | 3.88x | `0x0000b50c00402dca` |
| `lru-kv` | 1/1 | **0.16 ms** | 4.27 ms | 45.08 ms | **27.49x** | 4.63x | `0x000031872aea4a3a` |
| `graph-sssp` | 2/2 | **0.25 ms** | 5.28 ms | 42.64 ms | **21.26x** | 3.70x | `0x0000a61f7dcaa91c` |

**Gate Check (`>= 8x` pure in-memory speedup):** **PASS** — **17.51x to 27.49x** across all four workloads, confirming `INV-11`.

### 1.2 Inline LLVM GEP + `!invariant.load` Real-World Runtime Update (Windows i5-9400F, `--release`)

Emitting `define internal alwaysinline` LLVM GEP intrinsics for `rt_buf_len`, `rt_buf_get`, `rt_buf_set`, `rt_buf_pop`, `rt_arena_get`, `rt_arena_set`, `rt_arena_pin`, and `rt_arena_get_pinned` (with `!invariant.load !0` on frozen arena loads) eliminated FFI call overhead on every array/arena access:

| Benchmark | ARVEL Tier-2 (`-O3`, warm) | Rust (`-C opt-level=3`, warm) | C++20 (`clang++ -O3`, warm) | ARVEL / Rust | Bit-Exact Checksum |
| --- | ---: | ---: | ---: | ---: | --- |
| `graph-sssp` | **18.28 ms** | 15.67 ms | 18.03 ms | **1.17x** (1.01x vs C++20) | `0x0000a61f7dcaa91c` |
| `json-arena` | **33.07 ms** | 20.74 ms | 24.54 ms | **1.59x** | `0x0000b50c00402dca` |
| `lru-kv` | **31.35 ms** | 19.50 ms | 20.83 ms | **1.61x** | `0x000031872aea4a3a` |

### 1.3 Implicit Call-Site `let` Ergonomics
- `arvel-sema` defaults bare `CallArg ::= Expr` to `MODE_LET` while requiring explicit `inout` and `sink` keywords at call sites. Verified in `v1_sema_01`..`03` and `bench/real-world/graph-sssp/arvel/dijkstra.arvel.impl`.

---

## 2. Step 1 — Opt-In `Shared[T]` / `Weak[T]` Biased Reference Counting (`INV-03`)

### 2.1 Runtime & Memory-Ordering Design (`runtime/arvel_v1.h`, `runtime/arvel_v1.c`)
- **`ArvelSharedBox`:** `owner_tid` (`_Atomic uint64_t`), `local_rc` (plain non-atomic `uint32_t`, owner thread ONLY), `shared_rc` (`_Atomic uint32_t`, remote threads), `weak_rc` (`_Atomic uint32_t`, 1 implicit weak while strong > 0), `dropped` (`_Atomic uint32_t`, CAS destruction guard), `value`, `drop_fn`.
- **Single-threaded fast path (`owner == arvel_self_tid()`):**
  - `arvel_shared_clone`: plain non-atomic `box->local_rc += 1` (**0 atomic RMW instructions**).
  - `arvel_shared_drop`: plain non-atomic `box->local_rc -= 1`; when `local_rc == 0 && shared_rc == 0 && weak_rc == 1`, destroys value and frees box with **0 atomic RMW instructions**.
- **Cross-thread transfer & handoff:**
  - `arvel_shared_clone_shared` accounts for handles transferred across `task.scope` boundaries into `shared_rc`.
  - When owner drops last local ref while remote refs exist, owner publishes `ARVEL_TID_TOMBSTONE` (`memory_order_release`) + `seq_cst` fence + re-check; last remote drop observes `prev == 1` + `seq_cst` fence + `TOMBSTONE` and destroys value exactly once via CAS on `dropped`.
- **`Weak[T]`:** `arvel_shared_downgrade`, lock-free CAS `arvel_weak_upgrade` (returns `NULL` once `dropped != 0`), and `arvel_weak_drop` (frees control block when `weak_rc` hits 0).

### 2.2 Static Guardrails & Zero-RC Proof
- **INV-03 VC #1 (Zero-RC on plain MVS):** Verified in `v1_02_inv03_vc1_plain_mvs_function_emits_zero_rc_instructions` — LLVM IR for plain MVS functions contains 0 `rt_shared`, 0 `atomicrmw`, and 0 `cmpxchg` instructions.
- **Zero-atomic-RMW single-thread BRC proof:** Verified in `v1_03_brc_single_thread_fast_path_llvm_ir_zero_atomic_rmw_proof` — compiled `arvel_v1.c` LLVM IR (`-O2 -S -emit-llvm`) proves plain non-atomic `add i32` on the owner fast path and `atomicrmw add` isolated to the cross-thread slow path.
- **Cycle & `@no_rc` guardrails (`crates/arvel-sema`):**
  - `W-MEM-001` warning on self-referential `Shared[T]` (`v1_sema_04`).
  - `@deny(shared_cycles)` upgrades `W-MEM-001` to hard error **`E-MEM-010`** (`v1_sema_05`), while allowing `Weak[T]` back-edges (`v1_sema_06`) and acyclic `Shared[T]` (`v1_sema_07`).
  - `@no_rc` emits **`E-MEM-009`** on `Shared[T]` parameters or locals (`v1_sema_08`, `v1_sema_09`) while permitting MVS `Arena[T]`/`Handle[T]` (`v1_sema_10`).

---

## 3. Step 2 — Colorless Structured Concurrency (`INV-13`)

### 3.1 Runtime (`runtime/arvel_v1.c`)
- **Zero function coloring (`P-15`):** No `async`, no `await`, no `Pin`, no heap-boxed future state machines (`v1_sema_16` proves `async` and `await` are ordinary identifiers).
- **`ArvelCancelToken`:** Atomic boolean + linked child list (`arvel_cancel_link`) for deterministic parent-to-child cascade (including immediate propagation if parent is already cancelled).
- **`arvel_task_poll_budget`:** 1024-tick cooperative quantum (`ARVEL_BUDGET_QUANTUM = 1024`) polling `CancelToken` with 1 predictable branch per loop iteration.
- **`ArvelTaskScope`:** Cross-platform OS threads (Win32 threads on Windows, POSIX `pthread` on Linux/macOS), structured `arvel_scope_join_all`, auto-join on `arvel_scope_drop`, and `arvel_scope_race` (which cancels the losing task's `CancelToken` AND waits for the loser's full stack unwind & LIFO destructors before returning).

### 3.2 Three Mandatory Concurrency Proofs (Verbatim CI Telemetry)
1. **Oxide RFD 400 Proof (`v1_23`, `v1_24`, `TSAN_V1_STRESS`):**
   - `arvel_scope_race` fast winner returns `777`, cancels loser's `CancelToken`, and waits until loser finishes dropping its 3 owned `Shared[T]` resources in exact LIFO order (`rfd400_lifo=321`, `cleaned=1`) BEFORE `arvel_scope_race` returns. Zero silent future-drop corruption, zero leaks.
2. **Apache DataFusion Proof (`v1_25`, `TSAN_V1_STRESS`):**
   - Pure CPU-bound FNV hashing loop polling `arvel_task_poll_budget` terminates cleanly upon `arvel_scope_cancel(sc)`:
     - Windows i5-9400F: **`0.041 ms`** (41 microseconds)
     - Linux CI under **ThreadSanitizer (`-fsanitize=thread -O2`)**: **`0.069 ms`** (69 microseconds — >140x faster than the `< 10 ms` gate!)
3. **Zero-Cost Parallel `freeze PinnedHandle[T]` & TSan Proof (`v1_27`, `v1_sema_12`..`15`, `TSAN_V1_STRESS`):**
   - Static `E-MEM-006` rejects `inout` capture across `task.scope`; `E-MEM-008` rejects mutating frozen arenas.
   - Linux CI ThreadSanitizer (`clang-22 -std=c11 -O2 -fsanitize=thread -g -pthread`):
     `TSAN_V1_STRESS: OK (brc_drops=13, rfd400_lifo=321, datafusion_cancel_ms=0.069, freeze_sum=50010000)` — **ZERO TSan data races!**

---

## 4. V1 Multi-Core & BRC Benchmarks (Verbatim Hardware Telemetry)

### 4.1 `parallel-graph-query` (`task.scope` + `freeze PinnedHandle[T]`, 20K nodes, 2,400 queries x 4,000 hops, 0 locks/atomics)

| Threads | Windows i5-9400F (6c) | Windows Speedup | Linux CI (4 vCPU) | Linux Speedup | Bit-Exact Checksum |
| ---: | ---: | ---: | ---: | ---: | --- |
| 1 | 193.59 ms | 1.00x | 182.33 ms | 1.00x | `0x83d2987be1c4fbc9` |
| 2 | 88.43 ms | **2.19x** | 92.60 ms | **1.97x** | `0x83d2987be1c4fbc9` |
| 4 | 44.78 ms | **4.32x** | 47.57 ms | **3.83x** | `0x83d2987be1c4fbc9` |
| 6 | 31.34 ms | **6.18x** | 55.34 ms *(4 vCPU)* | 3.29x | `0x83d2987be1c4fbc9` |

### 4.2 `brc-microbench` (50,000,000 single-threaded `clone` + `drop` cycles)

| Platform | ARVEL BRC (0 atomic RMW) | Atomic `Arc` (`LOCK XADD`) | BRC Speedup |
| --- | ---: | ---: | ---: |
| Windows (Intel i5-9400F) | **196.44 ms** (3.93 ns/op) | 564.88 ms (11.30 ns/op) | **2.88x** |
| Linux CI (AMD EPYC) | 218.13 ms (4.36 ns/op) | 219.07 ms (4.38 ns/op) | 1.00x *(note below)* |

*Honest hardware note (RL-5):* On Intel Coffee Lake (i5-9400F), eliminating `LOCK XADD` delivers a **2.88x** speedup even across an out-of-line C function call. On uncontended single-core AMD EPYC (GitHub Actions), the cross-TU call + TLS lookup in `arvel_shared_clone` currently matches EPYC's fast uncontended `LOCK XADD`; emitting the BRC owner-thread fast path as an `alwaysinline` LLVM IR intrinsic (just like we did for `rt_arena_get` in Step 0) will eliminate the call overhead on EPYC in V2.

---

## 5. Gate Lock & Next Phase
- `V2-BOOTSTRAP-01` (0/1 self-hosting bootstrap) remains strictly **LOCKED** pending Supervisor review and `VERDICT: APPROVED` on `V1-CONCURRENCY-BRC`.
