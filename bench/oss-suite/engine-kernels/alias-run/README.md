# Repetition masking and short FP32 rows

The three patches here are experiments against 22d4f6d. None changed
the default kernels. The host was an Intel i5-9400F under Ubuntu WSL,
pinned to logical CPU 2. Each launch used one warmup and 21 randomized
rounds. The host was shared. The first series overlapped some development
activity. Repeated results varied even for unchanged kernels.

## DoubleFast

[The patch](repeat-mask.patch) loads the repeat candidate even when
the repeat offset is zero, then excludes that case with a mask. On the
level-3 Redis source frame, the [first counter run](count.csv) showed
12,861,340 branches versus 13,652,890 for Control and 132,869,520
instructions versus 133,506,860. The candidate beat Control in 5/8
full-engine launches, beat stock in 3/8 and beat all four peer languages
in 1/8. It lost 5/7 separate [cycle repeats](repeat.csv) to Control.
Retain the original guard. The differential test covered 195 input/level
pairs including 1,429 active blocks per replacement.

## llama.cpp

The small-model prefill trace intercepted 40,960 calls, all of length
172. The [64/128 shortcut](fp.patch) missed that path. Its 3/5 wins over
Control cannot be attributed to the shortcut. The [unrolled version](unrolled.patch)
specialized trip counts 1 through 7. It reduced dot instructions from
146 to 137 per call but [cycles](unroll.csv) increased from 65.67 to
67.96. The unrolled build beat Control in only 1/3 full prefill launches.
Both candidates passed 1,025 dot lengths and 525,825 guard comparisons.

The larger stories15M model bypassed the dot hook in batched prefill.
The new explicit --decode mode captured 797,696 calls over 16 tokens,
770,048 of length 288 and 27,648 of length 768. Neither size takes
the short path. The [replay](large-decode.csv) passed every comparison.
The [end-to-end decode](decode.csv) took 5.4014 ms/token versus 5.2075
for the prior build (Alternate). These results support keeping the
previous implementation. Unchanged outputs on the timed cases do not
establish a general performance advantage.

## Reproduction

Follow the [suite setup](../README.md) and [counter build](../quantized/README.md).
Use 22d4f6d as Control in both the engine and DoubleFast directories.
Apply repeat-mask.patch plus one FP32 patch from the repository root
and build as Arvel. Seeds 2011–2015 used fp.patch and seeds 2031–2033
used unrolled.patch. Run from engine-kernels with the [same input hashes](../user-tasks-run/README.md)
and [larger model](../focus/README.md). The commands below assume the
matching build is active for each seed. Counter seed 2021 uses fp.patch,
2023 and 2035 use unrolled.patch. The seven cycle repeats use
counters.compression with the default three libraries, events=('cycles',)
and seeds 2041–2047.

```sh
taskset -c 2 python -B run.py "$work" "$model" "$seed.csv" --with-control --double-fast "$work/blocks" --seed "$seed" --rounds 21
taskset -c 2 python -B counters.py "$work" "$model" "$seed-pmu.csv" --seed "$seed" --double-fast "$work/blocks"
taskset -c 2 python -B decode.py "$work" "$large" decode.csv --alternate "$work/Control.so" --rounds 21 --seed 2034
taskset -c 2 python -B counters.py "$work" "$large" large-decode.csv --decode --seed 2035
```

The [RV64 matrix](matrix.txt) is a separate correctness test for the
[three-generation boot](../../../../examples/rv64-tasks/README.md).
