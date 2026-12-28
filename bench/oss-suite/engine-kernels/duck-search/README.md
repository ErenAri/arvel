# Arvel priorities after varying the DuckDB search string

**Build a checked, batched scan in Arvel.** Keep the present one-row
implementation as a control. Arvel consistently beat stock DuckDB in
this test, but its position against the other optimized kernels changed
with the search string.

## What reproduced

Each entry is the median of three run medians in milliseconds. Lower is
faster. First places count runs where Arvel's median was strictly below
stock, C, C++, Rust and Zig. The fastest peer column compares the
three-run summaries. Matches count rows containing at least one occurrence.

| Search | Matching rows | Stock | Arvel | Fastest peer | First places |
|---|---:|---:|---:|---:|---:|
| `return` plus a space | 2,210 | 5.175 | 3.535 | C++ 3.734 | 2/3 |
| `if` | 4,585 | 4.812 | 3.772 | C++ 3.466 | 0/3 |
| `redis` | 648 | 5.679 | 3.338 | Zig 3.223 | 0/3 |
| `server.` | 1,298 | 5.120 | 3.278 | Rust 3.272 | 0/3 |
| `typedef` | 92 | 5.706 | 2.916 | Rust 3.020 | 2/3 |
| `unsigned long` | 342 | 3.986 | 2.996 | Rust 3.010 | 1/3 |
| `aaaaaaaa` | 4 | 5.258 | 2.919 | Rust 3.002 | 3/3 |
| `no_such_identifier_7841` | 0 | 5.382 | 3.026 | Zig 2.837 | 0/3 |

The [driver](../duck_search.py) ran 3,024 timed queries in DuckDB 2.0.1.
Each process ran one warm-up per case and 21 rounds in randomized order.
All 5,049 positions in each result matched Python. Each replacement
recorded 5,049 calls per query. The query sorts and returns all rows.
The 1,024-byte pieces come from the same Redis C sources as the original
test. C and C++ compile the same source separately. These handpicked
strings share one corpus and one WSL host. The counts are descriptive.
The experiment cannot isolate the benefit of Arvel's byte-selection rule.

## Recommended order

1. **Change call granularity.** The [engine hook](../bridge.c) dispatches
   per string. The [existing DuckDB driver](../../score-pipeline/duckdb_driver.c)
   receives a chunk but calls the selector per row. Reuse its registration
   pattern and pass one chunk to Arvel. Prepare the repeated search key
   once. Keep separate controls for per-row dispatch, batched dispatch and
   batched dispatch with a prepared key. Give each language the same inputs,
   including any cost of packing buffers. Report calls, copies, CPU and wall time.
2. **Carry buffer facts through the compiler.** Replace the raw address and
   length inside BorrowedBytes with a compiler-recognized span. Validate
   bounds once where possible and preserve checked fallbacks. Extend the
   [existing loop guards](../../../../crates/arvel-abi/src/opt.rs).
   Test negative lengths, overflow, aliasing, escaping borrows, null rows,
   UTF-8 positions and vector tails. Keep the FFI caller's lifetime obligation explicit.
3. **Measure useful work.** After position parity, add a separate filter
   and aggregate query. Compare identical SQL semantics and matching
   algorithms across languages. Profile the fraction of time spent in
   the scan before optimizing it. Hold back another corpus and CPU for
   final validation. Publish losses and raw samples.

See the [research notes](../../../../docs/research/README.md#batch-processing-and-query-fusion)
for sources and the limits of these hypotheses.

## Reproduce

From the engine-kernels directory, after the [suite setup](../README.md),
run the following with a fresh output directory and the original work path.

```sh
set -e
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
mkdir "$work/search"
for seed in 711 712 713; do
    taskset -c 2 python -B duck_search.py "$work" "$work/search/$seed.csv" --seed "$seed"
done
python -B duck_search.py --report "$work/search"
```

To check the archived files directly, run `python -B duck_search.py --report duck-search`.
