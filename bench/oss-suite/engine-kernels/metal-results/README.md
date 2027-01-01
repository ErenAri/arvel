# Zstandard early exits and llama.cpp scheduling

The full repeatability check failed. The new prefix path improved the
isolated replay in three runs. Full Zstandard compression still lost to
at least one peer in all three standard runs. Results apply to one
i5-9400F under Ubuntu WSL, pinned to CPU 2. Variation on this host is
large relative to several differences below.

## In-engine results

Each value is the median of three launch medians, in microseconds per
operation. Lower is better. Each launch used one warmup and 21 randomized
rounds. Peer wins require a strictly lower median than all four languages
in the same launch. The control is the earlier Arvel build at commit
`97046bd`. Both Arvel builds enable automatic loop optimization.

| Engine | Stock | C | C++ | Rust | Zig | Control | Arvel | Peer wins | Wins over Control |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| llama.cpp | 12310.02 | 11925.60 | 11924.70 | 11735.39 | 11909.60 | 11729.09 | 11668.08 | 2/3 | 3/3 |
| DuckDB | 3874.81 | 2952.47 | 2894.07 | 2781.46 | 2842.07 | 2686.46 | 2592.75 | 3/3 | 2/3 |
| Zstandard | 23598.35 | 24111.68 | 23634.90 | 23737.76 | 23714.75 | 24026.47 | 24514.29 | 0/3 | 1/3 |
| Redis | 778.87 | 463.66 | 470.75 | 453.14 | 491.43 | 382.48 | 376.22 | 3/3 | 2/3 |

[921](921.csv), [922](922.csv) and [923](923.csv) use the
[standard suite](../README.md) with the seven-byte DuckDB key, the
stories260K 128-token evaluation, level-3 compression and full-key
BITCOUNT. The runner verified outputs and recorded zero replacement
fallbacks. Redis and the seven-byte search use unchanged algorithms.
Do not attribute their timing changes to either optimization. The extra
Redis size sweep against hand-vectorized AVX2 C put Arvel first in 2/3
full-key runs and 0/3 at 1 MiB.

## What changed

- The [Arvel adapter](../arvel/kernels.arvel.impl) compares a 32-byte
  block immediately when both inputs are that long. Like the other native
  adapters, it trusts the caller to supply two live, readable buffers.
  The first load bypasses slice validation. Shorter spans and remainders
  use the ordinary checked prefix loop. Zstandard's hook always has at
  least 32 remaining bytes. The prefix function also serves other callers.
- The compiler can check two adjacent same-kind borrows of equal length
  together in a recognized reduction. The shared check covers size overflow,
  negative lengths, address wrap and null nonempty spans before either read.
- The dot kernel retains four independent FMA accumulators. The ordered
  FP32 tail keeps one four-product loop without additional unrolling. We
  removed the separate 32- and 64-float entry paths. This reduced the
  dot symbol from 999 to 503 bytes on this build. See the [hardware notes](../../../../docs/research/native-loops.md).

The pilot logs 861–863 cover the compact dot and first-branch layout.
871–873 add the paired checks and adjust branch weights. Replay logs
891–893 are from that second version. The first-vector adapter was added
after those trials. The final results use fresh seeds, with earlier logs
retained to show the optimization history.

## Replay

[replay.py](../replay.py) captures the actual 69,939 prefix comparisons
and 40,960 dot calls outside timing, then [replay.c](../replay.c) runs
each trace in order and checks every result against the earlier Arvel build.
Each dot has 172 elements. The first 160 use the existing FMA kernel,
the last 12 use the ordered tail. Copied dot inputs preserve cache-line
offsets and share identical data. The layout and cache state can differ
from the engine. Timings include the indirect call and result comparison.

| Median ns per call | C | C++ | Rust | Zig | Control | Arvel | Peer wins | Wins over Control |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Prefix | 7.55 | 7.48 | 7.33 | 8.05 | 8.43 | 7.12 | 2/3 | 3/3 |
| Dot | 19.55 | 20.01 | 19.46 | 20.19 | 17.75 | 18.04 | 3/3 | 1/3 |

The prefix difference of 1.31 ns across 69,939 calls amounts to about
0.092 ms if it transfers unchanged. This is small beside 24 ms of
compression. Engine timings remain the primary performance test.

## Hardware counters

The Linux guest exposed per-thread hardware counters. Three more launches
recorded one event at a time for 21 paired rounds after warmup. The table
shows the median of the three run medians per call, including the replay
loop, indirect dispatch and comparison. These are guest observations on a
single host. Events from different replays cannot be interpreted as a
simultaneous sample.

| Kernel | Build | Cycles | Instructions | Branches | Branch misses |
|---|---|---:|---:|---:|---:|
| Prefix | Control | 31.196 | 41.938 | 9.503 | 0.18490 |
| Prefix | Arvel | 27.597 | 26.796 | 6.646 | 0.18586 |
| Dot | Control | 68.855 | 164.001 | 23.000 | 0.00022 |
| Dot | Arvel | 66.213 | 144.001 | 17.000 | 0.00020 |

Both kernels retired fewer instructions. Prefix branch misses per call
were almost unchanged. The wall-time and cycle trials occurred separately
and disagreed on the small dot change. These data do not prove a repeatable
wall-time gain.

## Integration checks

An independent Zstandard experiment linked the same replacement directly
or inlined it into five translation units. Direct Arvel measured 23.2167 ms
per compression, inlined Arvel 23.5970 ms and inlined C 22.8895 ms.
All variants produced identical 1,223,911-byte output and passed stock
decompression. The inline harness retains the real Arvel trap handler.
It checks that no prefix call remains after inlining.

Single-token llama.cpp evaluation used 16 tokens per sample. In these
logs Alternate is the earlier Arvel build. Every recorded logit digest
matched for each model. The new build won 32 of 63 paired rounds against
the earlier one on each model. The small-model timings were especially
variable, including a 0.3725 ms Arvel median in the first launch.

| Median ms per token | Stock | C | C++ | Rust | Zig | Earlier Arvel | Arvel |
|---|---:|---:|---:|---:|---:|---:|---:|
| stories260K | 0.6312 | 0.8061 | 0.9772 | 0.9542 | 0.6130 | 0.5099 | 0.5671 |
| stories15M | 8.8398 | 7.4837 | 7.9903 | 8.1129 | 8.3606 | 7.2662 | 7.2691 |

## Reproduce

Follow the [suite build](../README.md) and the [larger model download](../focus/README.md).
Use a fresh absolute work path with the Python environment active. From
engine-kernels build the previous version separately so that both the
compiler and the kernel source match the control.

```bash
set -eu
export OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1
mkdir "$work/control-src"
git -C ../../.. archive 97046bd | tar -x -C "$work/control-src"
(cd "$work/control-src"
 CARGO_TARGET_DIR="$work/control-target" cargo build --locked --release -p arvel-cli
 ARVEL_BUILD_DIR="$work/control-obj" "$work/control-target/release/arvel" build \
   bench/oss-suite/engine-kernels/arvel --lib --release --no-block --no-alloc \
   --target-cpu=x86-64-v3 --out "$work/Control.so")
clang -Wall -Werror -O3 -shared -fPIC replay.c -o "$work/replay.so"
clang -O2 -Wall -Werror guard_pages.c "$work/Arvel.so" -o "$work/guard-pages"
"$work/guard-pages"
for seed in 911 912 913; do
    taskset -c 2 python -B replay.py "$work" "$work/model.gguf" "$work/replay-$seed.csv" --seed "$seed"
done
for seed in 921 922 923; do
    taskset -c 2 python -B run.py "$work" "$work/model.gguf" "$work/$seed.csv" --with-control --seed "$seed"
done
for seed in 931 932 933; do
    taskset -c 2 python -B redis_bits.py "$work" "$work/redis-$seed.csv" --seed "$seed"
done
python -B fuse.py "$work"
for seed in 941 942 943; do
    taskset -c 2 python -B compress.py "$work" "$work/compress-$seed.csv" --seed "$seed"
done
for model in model large; do
    for seed in 941 942 943; do
        taskset -c 2 python -B decode.py "$work" "$work/$model.gguf" "$work/$model-$seed.csv" \
            --seed "$seed" --alternate "$work/Control.so"
    done
done
```

The guard-page check places the end of each valid input against an
inaccessible page. It covers 525,825 prefix cases and 1,025 dot lengths.
On Linux hosts with user-mode performance events enabled, run the optional
counter experiment. It rejects multiplexed samples.

```bash
clang -O3 -fPIC -Wall -Werror -shared counters.c -o "$work/counters.so"
for seed in 951 952 953; do
    taskset -c 2 python -B counters.py "$work" "$work/model.gguf" "$work/counters-$seed.csv" --seed "$seed"
done
```

Validate the archived measurements below, or set results to the new
work directory. The last command exits nonzero on a missed win.

```bash
results=metal-results
python -B metal-results/report.py "$results"
python -B focus_report.py "$results" --scheduling
python -B report.py --with-control --require-sweep "$results"/92?.csv --redis-controls "$results"/redis-93?.csv
```
