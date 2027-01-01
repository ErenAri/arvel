# Ordinary loops in four engines

Arvel beat optimized C, C++, Rust and Zig in every standard Redis run.
It did not sustain that lead across the other workloads or against the
additional hand-vectorized C Redis control. The full repeatability check failed.

## Results

Times are medians of run medians in microseconds per operation. Lower is
better. Each launch has a warmup and 21 randomized
rounds on CPU 2 of one Core i5-9400F under Ubuntu WSL. Control builds the
same Arvel source with `--no-loop-scans`. Peer wins count launches where
Arvel strictly beat all four peer languages. Control wins count launches
where Arvel was faster than its own disabled build.

| Workload | Stock | C | C++ | Rust | Zig | Control | Arvel | Peer wins | Wins over Control |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| llama.cpp | 12668.53 | 12252.95 | 12126.31 | 12223.92 | 12160.52 | 11982.10 | 12119.62 | 1/6 | 1/6 |
| DuckDB short | 4310.66 | 3149.09 | 3237.10 | 3066.29 | 3071.39 | 2840.87 | 3014.58 | 3/3 | 1/3 |
| DuckDB long | 2699.27 | 2438.34 | 2457.24 | 2415.15 | 2462.15 | 2330.63 | 2374.63 | 1/3 | 0/3 |
| Zstandard | 26283.33 | 25366.74 | 27078.43 | 26923.93 | 25292.88 | 27065.04 | 25949.46 | 0/6 | 5/6 |
| Redis | 854.85 | 523.93 | 559.25 | 583.38 | 572.76 | 1762.95 | 444.97 | 6/6 | 6/6 |

The other three workloads use all six runs. The two DuckDB keys have
distinct costs. Seeds 831–833 use the seven bytes of `return ` including
the space. Seeds 841–843 use a 49-byte license fragment. The earlier
811–813 and 821–823 CSVs preserve the first version before simplifying
address checks, peeling the first comparison and adding word popcounts
for residual blocks. The two series ran at different times. Comparisons
within a randomized launch give better evidence of the pass's effect.

### What ran

- Redis ran BITCOUNT on 5,170,146 bytes. Arvel compiled an ordinary
  byte loop into 512-byte carry-save blocks, complete words and up to
  seven final bytes. The separate server-time sweep includes hand-written
  AVX2 C. Arvel ranked first in only one of three launches at this size.
- Zstandard called the first-mismatch loop 69,939 times per compression.
  The first 32 bytes get a separate comparison. A partial final vector
  overlaps bytes already known equal. Compressed output matched stock.
- DuckDB ran 5,049 searches. The existing SIMD candidate filter remains.
  The short key uses two word reads and bypasses the new prefix loop.
  The long key exercises prefix verification on candidates. The timing
  differences for the short key cannot be credited to vectorizing that loop.
- llama.cpp used 40,960 calls per 128-token evaluation. An untimed check
  observed 172 floats per call. The first 160 still use the existing FMA
  kernel. The new pass handles the remaining 12 with packed multiplication
  and ordered addition. All logit bytes matched stock. The disabled build
  was faster in five runs, so this result does not establish a speedup.

All replacement runs recorded zero fallbacks. The [runner](../run.py)
checks stock outputs and boundary cases. C and C++ share one implementation
compiled with Clang and Clang++ at -O3. Rust uses opt-level 3 and Zig uses
ReleaseFast. All replacements target x86-64-v3. Noise and code layout can
dominate small differences. This measures specific calls on a single host.

## Reproduce

Follow the [suite setup](../README.md) through build.py. Set ARVEL to the
absolute compiler path, use an absolute private work directory and run
from engine-kernels with the suite environment active.

```bash
set -eu
export OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1
(cd ../../..
 ARVEL_BUILD_DIR="$work/disabled" "$ARVEL" build bench/oss-suite/engine-kernels/arvel \
    --release --lib --no-block --no-alloc --target-cpu=x86-64-v3 \
    --no-loop-scans --out "$work/Control.so")
for seed in 831 832 833 841 842 843; do
    extra=""
    if [ "$seed" -gt 840 ]; then extra=--long-key; fi
    taskset -c 2 python -Bu run.py "$work" "$work/model.gguf" "$work/$seed.csv" \
        --seed "$seed" --loop-control $extra
done
for seed in 851 852 853; do
    taskset -c 2 python -Bu redis_bits.py "$work" "$work/redis-$seed.csv" --seed "$seed"
done
```

Use the following commands for archived logs or set results to the new
work directory. The last command exits nonzero if any required win is missing.

```bash
results=loop-results
python -B report.py --loop-control "$results"/83?.csv
python -B report.py --loop-control "$results"/84?.csv
python -B report.py --loop-control --require-sweep "$results"/8[34]?.csv \
    --redis-controls "$results"/redis-85?.csv
```
