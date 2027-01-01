# Register use and FP32 scheduling

**Arvel did not win consistently.** The changes are experimental and
limited to the opt-in engine suite. The previous Arvel kernels from
`159fbef` ran as Control in every shuffled round. Both use the same
compiler, release flags, x86-64-v3 target and C adapters.

| Workload | Beats C, C++, Rust and Zig | Beats Control | Beats stock | Paired time change vs Control |
|---|---:|---:|---:|---:|
| llama.cpp, 128 tokens | 3/6 | 4/6 | 6/6 | −5.67% |
| DuckDB, seven-byte search | 3/6 | 2/6 | 6/6 | +0.67% |
| Zstandard, level 3 | 0/6 | 2/6 | 2/6 | +1.61% |
| Redis, full-key BITCOUNT | 6/6 | 4/6 | 6/6 | −3.59% |

Six launches on an i5-9400F under Ubuntu WSL used CPU 2, one warmup
and 21 shuffled rounds each. Each win requires a strictly lower median
wall time in the same launch. The last column takes the median of
the six ratios of Arvel to Control wall times, subtracts one and
converts to percent. Negative means faster. Stock compression medians
ranged from 24.6 to 79.7 ms. Results are sensitive to host load.
DuckDB and Redis kernels were unchanged. The separate Redis sweep
including hand-vectorized AVX2 C put Arvel first in only one of three
full-key runs. No run of Zstandard beat all four language peers.

## DoubleFast

The [search loop](../dfast/arvel/block.arvel.impl) derives both hashes
from a single current word. It no longer carries the next input word
and long-table address around the miss loop. Only a short match needs
the lookahead candidate. A successful match can also require a hash
insertion. That extra work is a tradeoff.

| Clang 18.1.3 measure | Control | Arvel |
|---|---:|---:|
| Stack adjustment in bytes | 168 | 136 |
| Static spill instructions | 22 | 21 |
| Static reload instructions including folded loads | 84 | 68 |
| Instructions per complete compression | 138,014,325 | 135,232,481 |
| Branches per complete compression | 14,219,818 | 14,829,875 |
| Cycles per complete compression | 99,652,545 | 104,836,242 |

[stack.sh](stack.sh) verifies the reassembled text section against the
original object before counting compiler annotations. Static counts
describe generated code. The last three rows are user-mode hardware
counts, median of three launch medians (1432–1434), for the entire
5,170,146-byte compression. Counters are collected separately. Each
compression must match the stock frame and cover all 40 blocks in both
replacements. Arvel improved cycle count in one launch. The lower
instruction count has yet to produce a throughput improvement.

A separate exploratory profile-guided build trained on 2,329,152 bytes
of Zstandard library C sources. It was slower on Redis sources in three
paired pilots (+3.08%, +0.46%, +2.70% versus the new unprofiled build).
Each pilot used the median of 41 groups with random first implementation
and reversed order in the second pair. Only pilot summaries were retained.
All reported cross-language comparisons use unprofiled builds.

[The differential test](../dfast/verify.py) passed all 195 input and level
pairs, with 1,429 blocks per replacement across the 111 active pairs.
See the [DoubleFast setup](../dfast/README.md) for scope and ABI limits.

## llama.cpp

The [FP32 kernel](../arvel/kernels.arvel.impl) keeps four independent
FMA chains and the same reduction tree. For lengths divisible by four,
the mask on the remaining element count exposes complete groups to
the compiler, which omits the scalar cleanup loop on that path.
The generic tail remains available. The guard-page test passed 1,025
dot lengths and 525,825 prefix comparisons. Every model evaluation
checks all logit bytes against stock.

The [replay](../replay.py) checks all 40,960 dot calls of length 172.
Arvel beat all four peers on replay in three of three launches, but
beat Control once. The new dot used about 146 instructions per call
versus 144 previously. The observed model-level gain cannot confidently
be attributed to this small change alone. File `counters.csv` is an
initial replay-only run (1431). Files `counters-*.csv` use the updated
counter harness and also measure compression.

## Reproduce

Start in the repository root and follow [suite setup](../README.md#reproduce)
through the build and thread exports. Use the same virtual environment
and a fresh Linux work directory. Set ARVEL to the absolute path of
the built compiler. The control uses the same compiler with the old
sources. The commands require Git history including `159fbef`.

```bash
set -euo pipefail
export ARVEL="${ARVEL:-$PWD/target/release/arvel}"
mkdir "$work/old"
git archive 159fbef "$suite" | tar -x -C "$work/old"
old="$work/old/$suite"
ARVEL_BUILD_DIR="$work/control-build" "$ARVEL" build "$old/arvel" \
    --release --lib --no-alloc --no-block --target-cpu=x86-64-v3 \
    --crate-type=cdylib --out "$work/Control.so"
python -B "$old/dfast/build_blocks.py" "$work/old-blocks"
python -B "$suite/dfast/build_blocks.py" "$work/blocks"
cp "$work/old-blocks/Arvel.so" "$work/blocks/Control.so"
for dir in old-blocks blocks; do
    bash "$suite/scheduling/stack.sh" "$work/$dir"
    python -B "$suite/dfast/verify.py" "$work" "$work/$dir"
done
clang -O3 -march=x86-64-v3 -ffp-contract=off "$suite/guard_pages.c" "$work/Arvel.so" -o "$work/guard"
"$work/guard"
for seed in 1401 1402 1403 1404 1405 1406; do
    taskset -c 2 python -Bu "$suite/run.py" "$work" "$work/model.gguf" "$work/$seed.csv" \
        --with-control --double-fast "$work/blocks" --seed "$seed"
done
for seed in 1411 1412 1413; do
    taskset -c 2 python -Bu "$suite/redis_bits.py" "$work" "$work/redis-$seed.csv" --seed "$seed"
done
clang -O3 -fPIC -shared "$suite/replay.c" -o "$work/replay.so"
for seed in 1421 1422 1423; do
    taskset -c 2 python -Bu "$suite/replay.py" "$work" "$work/model.gguf" "$work/replay-$seed.csv" --seed "$seed"
done
# Optional. Requires Linux user-mode hardware counter access.
clang -O3 -fPIC -Wall -Werror -shared "$suite/counters.c" -o "$work/counters.so"
for seed in 1432 1433 1434; do
    taskset -c 2 python -Bu "$suite/counters.py" "$work" "$work/model.gguf" "$work/counters-$seed.csv" \
        --double-fast "$work/blocks" --seed "$seed"
done
```

Recalculate the archived measurements from the repository root. The
second command exits unsuccessfully when any required comparison loses.

```bash
suite=bench/oss-suite/engine-kernels
logs="$suite/scheduling"
python -B "$suite/report.py" --with-control --double-fast "$logs"/140?.csv
python -B "$suite/report.py" --with-control --double-fast --require-sweep \
    "$logs"/140?.csv --redis-controls "$logs"/redis-*.csv
```
