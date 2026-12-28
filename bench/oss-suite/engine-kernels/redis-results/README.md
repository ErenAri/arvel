# Redis BITCOUNT block reduction

The [Arvel kernel](../arvel/kernels.arvel.impl) switches at 2,048 bytes to a
512-byte Harley–Seal reduction based on [Muła, Kurz and Lemire](https://arxiv.org/abs/1611.07612).
The [LLVM emitter](../../../../crates/arvel-llvm-bridge/src/llvm_ir.rs) builds a carry-save
tree using portable vector operations. The original loop handles the tail.
The threshold amortizes four residual planes over at least four blocks.
It is a heuristic tested on one machine.

## Server time

Median microseconds per full-key command, lower is faster. Each observation
divides Redis commandstats elapsed microseconds by the verified batch count.
The table pools all 63 observations per cell across three runs. The last
column counts strict paired wins over the original Arvel loop.

| Bytes | Stock | C | C++ | Rust | Zig | Old Arvel | AVX2 C | Arvel | Wins |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 2,048 | 0.297 | 0.176 | 0.176 | 0.186 | 0.182 | 0.148 | 0.135 | 0.137 | 38/63 |
| 8,192 | 0.928 | 0.438 | 0.436 | 0.469 | 0.439 | 0.303 | 0.262 | 0.262 | 56/63 |
| 65,536 | 6.906 | 3.062 | 3.180 | 3.414 | 3.070 | 2.164 | 1.586 | 1.625 | 61/63 |
| 1,048,576 | 142.500 | 69.000 | 71.250 | 73.125 | 70.750 | 62.750 | 49.125 | 48.875 | 54/63 |
| 5,170,146 | 2594.600 | 1849.600 | 746.200 | 678.800 | 740.600 | 552.200 | 514.600 | 553.800 | 33/63 |

At 64 KiB the change cut median time by 24.9%. The [matched C algorithm](../harley.c)
was slightly faster. At 1 MiB the two were within 1%. The largest input
showed large run-to-run variation, including reversals against the previous
loop. Treat it as inconclusive. Small keys are sensitive to timer granularity.
These runs share one CPU and exclude socket latency. They cannot establish
a general language advantage. The original C and C++ builds share source.
Rust and Zig use the existing suite implementations. Only AVX2 C matches
the new algorithm directly.

## Reproduce

Follow the [suite build instructions](../README.md) through environment setup.
For Redis alone, replace the model download and full build with the following
from the repository root, using a fresh work directory and the rebuilt compiler.

```sh
(
  cd "$suite" || exit 1
  python -B -c 'import build,sys; w=build.Path(sys.argv[1]).resolve(); build.kernels(w); build.redis(w)' "$work" || exit 1
  for seed in 501 502 503; do
    taskset -c 2 python -Bu redis_bits.py "$work" "$work/redis-$seed.csv" --seed "$seed" || exit 1
  done
)
```

Redis 7.2.4, Intel Core i5-9400F, Ubuntu WSL, Clang 18.1.3, rustc 1.100.0,
Zig 0.14.1, x86-64-v3. Inputs are prefixes of concatenated Redis C sources
excluding bitops.c. The [runner](../redis_bits.py) checks 32 offsets and 18
lengths against Python bit_count, then verifies Redis range and full replies.
Each server warms up with three full commands per size. Each round shuffles
all eight servers. The CSV files record order, calls and total microseconds.
Loop and Arvel select separate exports of the same shared library. Harley
selects the matched AVX2 C library. All replacement servers verify their hook.
The stock server has no hook.
