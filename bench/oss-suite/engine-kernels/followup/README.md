# Four-engine follow-up

These experiments replace one internal function per engine. The [suite](../README.md)
describes hook coverage, inputs and correctness requirements. The measurements
cover one Core i5-9400F running Ubuntu under WSL, pinned to CPU 2. All builds
target x86-64-v3. Clang and Clang++ 18.1.3 compile the same source at -O3.
Rust uses rustc 1.100.0 at opt-level 3 and Zig 0.14.1 uses ReleaseFast.
The [paper notes](../../../../docs/research/README.md) distinguish published
results from local hypotheses.

## Latest results

**The repeatability check failed.** The final [prefix run logs](prefix/) give
the following median of three wall-time medians in microseconds. Run wins
compare the medians within each launch. Round wins compare elapsed time per
operation within each randomized round. Both require strictly beating all
five alternatives including stock.

| Engine | Stock | C | C++ | Rust | Zig | Arvel | Run wins | Round wins |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| llama.cpp | 12831.10 | 12255.90 | 12326.50 | 12502.10 | 12343.00 | 12441.70 | 0/3 | 14/63 |
| DuckDB | 4680.50 | 3495.60 | 3402.50 | 3368.80 | 3319.40 | 3272.40 | 3/3 | 30/63 |
| Zstandard | 28192.50 | 27179.10 | 28600.80 | 27292.00 | 26894.00 | 26882.90 | 1/3 | 9/63 |
| Redis | 782.54 | 472.48 | 488.54 | 490.06 | 469.92 | 393.96 | 3/3 | 42/63 |

The same run-win counts hold for process CPU or Redis server time. Redis
and DuckDB led the standard comparison, but Redis did not consistently
beat matched AVX2 C. The 11 µs Zstandard gap to Zig is small relative to
the variation. C led llama.cpp by about 1.5% in the summary.

The [final diagnostic runs](compare/) compared the pre-change Arvel library
to the final one in the same processes. The new library was faster in
41/63 DuckDB rounds, 33/63 Redis rounds, 31/63 llama.cpp rounds and 26/63
Zstandard rounds. These tests support the DuckDB change most clearly.
Do not attribute the standard comparison's entire lead over upstream to
this iteration. In particular Zstandard still needs work.

## Experiments

Each group contains three independent process launches with 21 randomized
rounds per implementation following warm-up. All launches share one machine.
Results vary with host activity. Retain slow runs and compare implementations
within a run. Differences between separate groups cannot isolate a code change.

| Directory | Seeds | Change |
|---|---|---|
| [Initial](.) | 611–613 | Read-only byte views, allocation check, interior byte filter, short-row dot specialization, first-word prefix test |
| [Vector](vector/) | 621–623 | Combine Redis bit planes in SIMD lanes before horizontal reduction |
| [Repeat](paired/) | 631–633 | Same binary, with the previous reduction also included in the separate Redis controls |
| [First comparison](ab/) | 641–643 | Stock, pre-change library and vector build in the same randomized rounds |
| [Prefix](prefix/) | 651–653 | Replace the first-word prefix test with a first-vector comparison before the loop |
| [Final comparison](compare/) | 661–663 | Stock, pre-change library and prefix build in the same randomized rounds |

The first comparison exposed a Zstandard regression. The eight-byte
test lost to the pre-change library in all three run medians. The full
comparison includes the adapter, 69,939 hook invocations per compression,
and the rest of the engine. It cannot isolate call overhead.

## Redis controls

The Redis-only runs in [paired](paired/) additionally load the previous
compiler output and [hand-written AVX2 C](../harley.c). The revised emitter
reduced the number of `vextracti128` instructions in `engine_bits` from nine
to five. The final prefix edit left the `engine_bits` machine code unchanged.
The table pools 63 server-time observations per cell in microseconds.

| Bytes | Previous reduction | Current reduction | AVX2 C | Current faster than previous |
|---:|---:|---:|---:|---:|
| 2,048 | 0.137 | 0.129 | 0.129 | 45/63 |
| 8,192 | 0.266 | 0.258 | 0.266 | 34/63 |
| 65,536 | 1.508 | 1.516 | 1.477 | 30/63 |
| 1,048,576 | 43.250 | 40.000 | 40.875 | 35/63 |
| 5,170,146 | 348.200 | 368.800 | 378.000 | 25/63 |

Fewer instructions did not ensure a speedup. The largest input regressed
against the previous reduction. The standard six-way comparison uses the
original C and C++ kernels. The separate AVX2 control matters when assessing
any claim about optimized C.

## Repeatability check

From the engine-kernels directory, inspect the captured logs with

```sh
python report.py followup/prefix/run*.csv --require-sweep --redis-controls followup/paired/matched-*.csv
python ../../../docs/research/search.py --rounds --logs followup/prefix
```

The check requires strictly lower medians on both wall time and process CPU
time (Redis server time for Redis) in each run, plus first place at every
Redis control size. A nonzero exit means the evidence does not establish
that claim. Passing on this one machine would still require replication.

To repeat, use the [build instructions](../README.md) with seeds 651–653.
Run [redis_bits.py](../redis_bits.py) separately with seeds 631–633.
For future paired trials, save the pre-change engine library as `before.so`
and pass `--compare-previous` to run.py. Save the previous Redis library as
`Previous.so` and pass `--previous` to redis_bits.py. The earlier binaries
are local build artifacts and are not included in the repository.
