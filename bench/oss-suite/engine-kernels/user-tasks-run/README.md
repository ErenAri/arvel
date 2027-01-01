# Four-engine trials on the i5-9400F (Ubuntu WSL)

The baseline is 57e7a2a. Each CSV records one launch with one warmup
and 21 shuffled rounds pinned to CPU 2. The columns in each linked
report are medians of launch medians in microseconds. A win requires
a lower median within that launch. The same compiler target and engine
adapters were used across alternatives. The worktree was under active
development. Compiler builds and QEMU tests overlapped parts of the
exploratory series. The final series started after the compiler fuzz run.

| Seeds | llama.cpp | Zstandard | Results |
| --- | --- | --- | --- |
| 1701–1703 | Preliminary compact FMA loop via hand-edited IR | [Shifted repeat word](df.patch) | [Pilot](170.md) |
| 1711–1715 | Compact FMA loop via compiler | Shifted repeat word | [First repeat](171.md) |
| 1721–1725 | Compact loop with 16/8/4 tails | [Earlier repeat check](second.patch) | [Second repeat](172.md) |
| 1731–1735 | Same 16/8/4 tails | [Skip empty literal copies](empty.patch) | [Third repeat](173.md) |
| 1741–1745 | Same 16/8/4 tails | Unchanged baseline implementation | [Final](174.md) |

The FMA loop goes from twelve static FMA instructions to four, keeping
the same four dependent chains. For tails divisible by four the source
decomposes the remaining count into groups of 16, 8 and 4. The generic
path handles all other counts. The whole engine_dot symbol grew from
626 to 651 bytes after this source change. The guard-page check covers
1,025 dot lengths and 525,825 prefix comparisons. Logit bytes are
checked against stock inside the runner.

All three DoubleFast variants passed 195 input and level pairs, including
111 active pairs and 1,429 replaced blocks. Each patch applies separately
at the repository root. None won consistently against Control. The
final Arvel and Control Zstandard libraries therefore contain identical
code. Differences between their timings illustrate noise. DuckDB and
Redis are unchanged controls for this experiment.

## Repeat the final series

Use the [scheduling setup](../scheduling/README.md) with the compiler
and sources at 57e7a2a for Control, the current checkout for Arvel and
the same Zstandard library copied to Control.so in the blocks directory.
Use separate library files so counters have independent storage.
The GGUF SHA-256 is 270cba1bd5109f42d03350f60406024560464db173c0e387d91f0426d3bd256d.
The level-3 input is 5,170,146 bytes of Redis sources with SHA-256
b2e6a490b1e8fa3581f1c486c1b504d33bd3b2c50053f7645a2a40916c3ec356.

```sh
for seed in 1741 1742 1743 1744 1745; do
    taskset -c 2 python3 run.py "$work" "$model" "$seed.csv" --double-fast "$work/blocks" --with-control --seed "$seed" --rounds 21
done
python3 report.py --with-control --double-fast 174?.csv
```

**Decision.** The combined llama.cpp variant beat Control four times in
1721–1725 and three times in 1731–1735. In the final repeat it won once
in five and the median paired time increased 0.83%. The default kernels
and FMA unroll policy therefore remain unchanged. All five patches are
experiments. To reproduce the final candidate, apply both compact.patch
and groups.patch before building the compiler and main Arvel library.
For the compact-only series use compact.patch alone. The pilot used
the same unroll hint on the initial emitted IR and linked via Clang.
