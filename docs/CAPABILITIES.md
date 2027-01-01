# Arvel capability audit

This is the first pass for [issue #3](https://github.com/ErenAri/arvel/issues/3).
It describes the source on this branch. The [v1.0.0 release](https://github.com/ErenAri/arvel/releases/tag/v1.0.0)
predates the engine scheduling experiments and the scoped effect checks.
Use a compiler built from this checkout to reproduce them.

The [native probe](../bench/native-probe/README.md) also exercises a small
library on Linux ARM64. Machine-code contracts still target Linux x86-64.

The [RV64 freestanding object build](../examples/rv64-kernel/README.md)
is a development feature. The automated boot test covers QEMU virt,
single-hart startup, volatile I/O and a fixed heap. Physical hardware
and the separate bootstrap compiler are outside this test.

The [system kernel](../examples/system-kernel/README.md) adds ARM64,
a fixed frame pool and shared atomic operations on 1, 2 and 4 virtual
CPUs. Both targets test timer delivery and page permissions. ARM64
preempts two integer tasks on CPU 0. The separate [RV64 task kernel](../examples/rv64-tasks/README.md)
tests two user address spaces per hart with a deliberate cross-task fault. The [MPS2 example](../examples/mps2/README.md)
runs a single UART driver on Thumbv7-M.
Assembly supplies startup and privileged transitions.

### Published binary comparison

On Windows x86-64 and Ubuntu WSL x86-64, the published archives matched
the release SHA256SUMS. Both the release and the local build print
`arvel 1.0.0`. Record the archive or Git revision alongside that string.
The [same fixture](../examples/byte-scans/compare_release.py) produced the
following results on both hosts using `--release --lib --target-cpu=x86-64-v3`.

| Check | Release v1.0.0 | Development branch |
| --- | --- | --- |
| Generate C header and call exported `increment` through ctypes | Passed | Passed |
| `--no-alloc` or `--no-block` individually | Unknown flag | Passed |
| `--effect-root increment --no-alloc` | Unknown flag for effect root | Passed |

After extracting the matching archive, pass its executable and a fresh
development build to `python examples/byte-scans/compare_release.py RELEASE DEVELOPMENT`.
The probe checks a normal result and signed wrapping at the upper limit.
It does not establish compatibility of other symbols or targets.

**Tested** means the linked checks cover the stated cases. **Partial**
identifies a specific gap. **Proposed** records work that still needs
implementation and evidence. A passing test suite alone cannot establish
general memory safety, application reliability or a performance lead.

| Capability | Evidence and scope | Remaining question |
|---|---|---|
| Native toolchain · tested | The [Rust CLI](../crates/arvel-cli/Cargo.toml) lowers programs through [canonical IR](../crates/arvel-abi/src/canon_ir.rs). [CI](../.github/workflows/ci.yml) exercises Linux and Windows x86-64. | Publish a target and feature matrix with per-tier differences, including ARM64 and freestanding gaps. |
| Bootstrap · partial | The [bootstrap script](../bootstrap/build_bootstrap.sh) builds a [separate Arvel compiler](../bootstrap/stage3/arvel_self.arvel.impl) for x86-64 ELF. [Feature comparison](book/06-zero-one-bootstrap-and-ddc.md#63-conformance) and [rejection tests](../bootstrap/tests/stage3_suite.sh) cover unsupported attributes. | Stage 3 sees only its implementation stream. API-only annotations require the full CLI. |
| Memory safety · partial | [CLI tests](../crates/arvel-cli/tests/v5_perf_breakthrough_suite.rs) cover borrowed slice bounds, invalid spans and attempted escapes. [Runtime arenas](../runtime/arvel_rt.c) check handles. | Review generation reuse, pin lifetimes, raw address operations, concurrency and FFI ownership against the [memory specification](spec/02-memory-and-type-system.md). A range check cannot establish that a foreign pointer is live. |
| Allocation and blocking · tested in canonical IR | [Effect checks](../crates/arvel-cli/src/contracts.rs) scan the library or selected exports and their direct call graph. See the [example](../examples/byte-scans/README.md). | Audit trusted leaves and code added after lowering. [Function annotations and object reports](RESOURCE_CONTRACTS.md) cover selected copies, same-object stack bounds and vector evidence. General stack bounds and complete movement accounting remain open. |
| Differential tests · partial | [Program generator](../crates/arvel-fuzz/src/main.rs), [guard pages](../bench/oss-suite/engine-kernels/guard_pages.c) and [DoubleFast comparisons](../bench/oss-suite/engine-kernels/dfast/verify.py) exercise specific cases. | Record seed coverage, minimized failures, sanitizer results and independent runs per target. |
| Interoperability · partial | [C](../examples/arvel-db/demo_embed.c) and [Python](../examples/arvel-db/demo_embed.py) embedding examples and [engine adapters](../bench/oss-suite/engine-kernels/README.md) exercise selected interfaces. | Verify cross-version ABI stability, ownership rules and migration workflows. |
| Performance · partial | The [paired experiments](../bench/oss-suite/engine-kernels/scheduling/README.md) report timings, compiler output and regressions on one WSL host. The strict comparison failed. | Repeat across hardware with matched optimization opportunities and independent reproduction. Kernel results cannot be extrapolated to whole applications. |
| Database · partial | [arvel-db](../examples/arvel-db) and [benchmarks](../bench/v7-arvel-db) provide an existing base for storage and query work. | [Issue #8](https://github.com/ErenAri/arvel/issues/8) tracks RESP compatibility, recovery, replication and sustained operation. |

## Recheck the compiler changes

From the repository root with the native build dependencies installed:

```sh
cargo test --locked --release -p arvel-cli --bin arvel effect_tests
cargo test --locked --release -p arvel-cli --test v5_perf_breakthrough_suite
cargo clippy --locked --workspace --all-targets -- -D warnings
```

The unit fixture checks a recursive cross-package graph, an unknown
external call and a private symbol in another module. The CLI suite
builds a mixed library in both tiers, checks a hot export, then adds
an allocating export and verifies the diagnostic path. It also exercises
whole-library rejection, missing names and private roots.

For the [roadmap](https://github.com/ErenAri/arvel/issues/2), update each row
with a reproducer and tested revision when its scope changes. Prioritize
the raw pointer and foreign call boundary before broadening safety claims.

## Local pointer lifetime checks

The [canonical verifier](../crates/arvel-abi/src/canon_ir.rs) follows
`pal_alloc` results through either operand of addition, the address
operand of subtraction and incoming values of SSA phi nodes. At a join
it retains all possible local owners. Freeing through a derived value
marks the possible owners as freed. Subsequent checked accesses through
any alias can then fail compilation. The check covers typed slice use,
selected PAL loads, stores and copies, and packed Q4 operations.

Run `cargo test --release -p arvel-cli --test v5_perf_breakthrough_suite numeric_slice_kind_bounds_and_local_free_are_checked`
for rejection cases. The loop fixture `loop_allocation_starts_a_new_lifetime`
checks that a newly executed allocation starts fresh.

This analysis is conservative at joins. It can reject correlated branches
that select disjoint allocations. Raw addresses recovered from memory,
foreign calls, other integer transforms and arbitrary pointer provenance
remain outside its guarantees. The verifier rejects a free at a provable nonzero constant offset
from a local allocation, including reversed addition, chained offsets and
possible nonzero offsets through SSA joins. The verifier follows OR or XOR
with zero, shifts by zero and AND with a constant all-ones mask. Offsets
that cancel on every known path are accepted. Dynamic displacements still
need caller validation. Stale access checks also cover the named raw loads and stores, volatile,
MMIO, shared atomic and SIMD operations listed in the verifier.

### Helper functions and machine scheduling

Within a Canon module, direct parameter forwarding propagates possible
frees and known memory accesses back to callers, including through nested
helpers. A conditional free is treated as possible. An argument returned unchanged, including through joins and nested helper
returns, keeps its local allocation roots at the call site. This can
conservatively reject a free after a conditional choice. Computed return
addresses, memory round trips and foreign code remain outside this rule.

For native release builds, compare `--machine-schedule=top-down` and
`--machine-schedule=bottom-up` with the default. These opt-in flags select
an LLVM machine scheduler direction before register allocation. They depend
on Clang support for the corresponding LLVM flags. Use `--resource-report`
on Linux x86-64 to inspect spills, reloads and stack frames. A different
schedule can generate identical code or increase pressure. Check workload
timings before choosing one.
