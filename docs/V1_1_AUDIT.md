# V1.1 correctness and performance audit

## Scope

This review covers the Rust/LLVM CLI, Linux x86-64 runtime and the
[explicitly tested targets](CAPABILITIES.md). The assembly bootstrap is a
separate compiler with a [smaller feature set](book/06-zero-one-bootstrap-and-ddc.md).
Treat the V0 design documents as design history. No general memory safety,
race freedom or speed advantage follows from this audit.

## Boundaries and negative tests

Run `cargo test --locked --workspace` from the repository root.
The named tests below are in the workspace or the linked CI scripts.

| Boundary | What fails or passes | What remains the caller's responsibility |
|---|---|---|
| Addresses and lifetime | `numeric_slice_kind_bounds_and_local_free_are_checked` rejects a stale access, interior free and mismatched element type. `parameter_effects_follow_forwarded_arguments` exercises unchanged returns, joins and nested direct calls. | Integer addresses recovered from memory or foreign code, computed returns and dynamic offsets have no general provenance proof. A join may overreject. |
| Generational arenas | [Native arena test](../runtime/arena_ownership_test.c) exercises reuse and concurrent readers. [SoA test](../runtime/soa_generation_test.c) forces generation exhaustion, then growth and valid reuse of a different slot. [Trap checks](../runtime/check_soa_traps.sh) cover size narrowing and capacity overflow. | A generation identifies a slot within its arena. Pins are indices, not leases. Do not retain a pin across mutation, drop or slot reuse. A column view includes physical slots and is not a filtered live-row iterator. |
| Exclusivity | `v7_18` through `v7_21` in the [data engine suite](../crates/arvel-cli/tests/v7_batch1_data_engine_suite.rs) reject mutation, drop and escaping views during freeze, and run a parallel scan. | Foreign aliases and raw addresses can bypass source-level checks. Hold the owner alive through all worker joins. |
| Foreign calls | [Migration tests](../examples/native-migration/test.sh) reject incompatible prototypes. `recursive_cross_package_effects_check_all_reachable_edges` rejects an unknown effect. | A generated header cannot verify foreign behavior, pointer validity or matching ownership. The [native profile](spec/native-v1.md) covers signed scalar arguments. |
| Atomics | [Canonical IR tests](../crates/arvel-abi/tests/abi_suite.rs) 12–17 reject invalid load/store orderings and accept supported combinations. | An ordering check cannot establish that a synchronization protocol is correct. Volatile I/O does not synchronize ordinary shared memory. |
| Concurrency | [Linux CI](../.github/workflows/ci.yml) runs arena readers and [runtime stress tests](../runtime/arvel_v1_tsan_stress.c) under ThreadSanitizer. | Passing finite schedules does not cover every interleaving, foreign writer, interrupt or DMA operation. |

The audit found that the columnar arena could recycle generation one
after the 32-bit generation counter wrapped. Slots removed at UINT32_MAX
now stay dead. Capacity doubling fails before overflow, and column indices
are checked before narrowing. The ordinary arena already retired exhausted slots.

## Replay and evidence

Build `cargo build --release --locked -p arvel-fuzz`. Run
`ARVEL_FUZZ_FAILURES=/tmp/arvel-failures target/release/arvel-fuzz --count 2000 --traps 84 --seed 210067`.
Both tiers must agree on successful program output and match the expected
exit status for all twelve trap patterns. These include reuse after
removal and a negative store index. Tier agreement cannot catch a shared
lowering error. The independent signed-sum oracle below covers one case.
The fuzzer saves original sources and reduces reproducing runtime batches.
Front-end failures and single trap cases retain their original inputs.
CI uploads failures. The reduction and preservation tests run in the workspace.

The [native probe](../bench/native-probe/README.md) records raw samples,
variance, compiler versions and counter availability. Its thresholds guard
one unaligned reduction on hosted Linux machines. The [four-engine results](https://github.com/ErenAri/arvel/issues/6)
are mixed. No result in a historical table establishes that the current
compiler wins across engines. CPU model, workload, optimization settings
and library boundaries must accompany any comparison.
