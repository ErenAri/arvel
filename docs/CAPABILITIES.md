# Arvel capability audit

This is the first pass for [issue #3](https://github.com/ErenAri/arvel/issues/3).
It describes the source on this branch. The [v1.0.0 release](https://github.com/ErenAri/arvel/releases/tag/v1.0.0)
predates the engine scheduling experiments and the scoped effect checks.
Use a compiler built from this checkout to reproduce them.

**Tested** means the linked checks cover the stated cases. **Partial**
identifies a specific gap. **Proposed** records work that still needs
implementation and evidence. A passing test suite alone cannot establish
general memory safety, application reliability or a performance lead.

| Capability | Evidence and scope | Remaining question |
|---|---|---|
| Native toolchain · tested | The [Rust CLI](../crates/arvel-cli/Cargo.toml) lowers programs through [canonical IR](../crates/arvel-abi/src/canon_ir.rs). [CI](../.github/workflows/ci.yml) exercises Linux and Windows x86-64. | Publish a target and feature matrix with per-tier differences, including ARM64 and freestanding gaps. |
| Bootstrap · partial | The [bootstrap script](../bootstrap/build_bootstrap.sh) builds a [separate Arvel compiler](../bootstrap/stage3/arvel_self.arvel.impl) for x86-64 ELF. | Compare feature coverage and diagnostics against the Rust toolchain. Reproducing the bootstrap compiler does not establish full CLI parity. |
| Memory safety · partial | [CLI tests](../crates/arvel-cli/tests/v5_perf_breakthrough_suite.rs) cover borrowed slice bounds, invalid spans and attempted escapes. [Runtime arenas](../runtime/arvel_rt.c) check handles. | Review generation reuse, pin lifetimes, raw address operations, concurrency and FFI ownership against the [memory specification](spec/02-memory-and-type-system.md). A range check cannot establish that a foreign pointer is live. |
| Allocation and blocking · tested in canonical IR | [Effect checks](../crates/arvel-cli/src/pipeline.rs) scan the library or selected exports and their direct call graph. See the [example](../examples/byte-scans/README.md). | Audit trusted leaves and code added after lowering. Source attributes, copy budgets, stack bounds and guaranteed vectorization are [proposed](https://github.com/ErenAri/arvel/issues/4). |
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
