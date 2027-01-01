# Packed decode and DoubleFast measurements

See the [follow-up on the active repacked path](panels/README.md).

These are single-host experiments on an Intel i5-9400F under Ubuntu WSL,
pinned to logical CPU 2. No default engine selection changed. Raw data
is in [results](results). The release compiler was built from 4e18e73.

## Four engines

Median of three launch medians, microseconds, lower is better. Each launch
has one warmup and 21 shuffled rounds. A first place requires beating
stock and all four language adapters in that launch. These workloads
replace selected functions inside the engines and retain the surrounding
native implementation. The llama.cpp row uses the existing small F32 model.

| Engine | Stock | C | C++ | Rust | Zig | Arvel | First |
|---|---:|---:|---:|---:|---:|---:|---:|
| llama.cpp | 13043.14 | 12739.23 | 12910.94 | 12714.03 | 12860.94 | 12641.03 | 2/3 |
| DuckDB | 4734.29 | 3715.65 | 3434.94 | 3633.44 | 3303.93 | 3128.52 | 3/3 |
| Zstandard | 27022.67 | 27089.83 | 26186.74 | 28125.07 | 29598.93 | 28309.54 | 1/3 |
| Redis | 988.44 | 636.69 | 556.18 | 552.00 | 567.06 | 539.50 | 3/3 |

Follow the [suite setup](../README.md) and [DoubleFast build](../dfast/README.md).
Run from engine-kernels using the same model and Redis source hashes as
the [previous series](../user-tasks-run/README.md). The rebuilt Arvel block
object matched the previously linked object byte for byte.

```sh
for seed in 1811 1812 1813; do
  taskset -c 2 python -B run.py "$work" "$model" "$seed.csv" --double-fast "$work/blocks" --seed "$seed" --rounds 21
done
python -B report.py --double-fast 181?.csv
```

## Quantized inference

The experimental x86-64-v3/v4 intrinsic reads packed 18-byte Q4_0 and
34-byte Q8_0 blocks. The caller guarantees valid buffers, finite scales
and Q8 lanes from -127 through 127. An Arvel wrapper guards row length.
The LLVM implementation unpacks both nibbles, uses signed byte products
and preserves the reference FMA and reduction order. See the
[GGML block definitions](https://github.com/ggml-org/llama.cpp/blob/master/ggml/src/ggml-common.h)
and [CPU trait table](https://github.com/ggml-org/llama.cpp/blob/master/ggml/src/ggml-cpu/ggml-cpu.c).

With llama-cpp-python 0.3.24 the default repacked model bypassed the
hook entirely. Disabling extra weight buffers gave 571,392 calls per
32-token decode for each unrepacked path. All 256 randomized row checks
and every unrepacked logit matched bit for bit. Default logits were
checked separately for repeatability. The harness evaluates one token at
a time on one thread. It uses fixed token IDs and includes Python and
hook overhead. Each mode has one warmup and 11 shuffled timed rounds.
The model has 128 training positions and the test uses only 32.

| Median milliseconds per launch | Default | Native unpacked | Arvel unpacked |
|---|---:|---:|---:|
| q1 | 76.510 | 84.678 | 87.756 |
| q2 | 75.469 | 76.775 | 82.016 |
| q3 | 67.440 | 80.556 | 85.496 |

The packed kernel lost all three comparisons. A second experiment
(compact1–3) added llvm.loop.unroll.disable to the emitted Q4 loop
backedge and recompiled with Clang -O3 -march=x86-64-v3. It beat the
unpacked reference only once. Keep the upstream repacked path enabled.

One of 57 tensors required fallback quantization. Use [stories15M](../focus/README.md) as large.gguf. The Q4 file SHA-256
was a4209a9ccf610ba3ab1b4978fe5338545af280f49659e86c42ff18921ae89bc2.

```sh
python quantized/quantize.py "$work/large.gguf" "$work/q4.gguf"
mkdir -p "$work/q"
"$ARVEL" build quantized/arvel --release --target-cpu=x86-64-v3 --lib --no-alloc --no-block --crate-type=cdylib --out "$work/q/Arvel.so"
clang -O3 -shared -fPIC quantized/hook.c -o "$work/q/hook.so"
for n in 1 2 3; do
  taskset -c 2 python -B quantized/check.py "$work/q" "$work/q4.gguf" >"q$n.csv"
done
```

## Zstandard

[Linux perf events](https://man7.org/linux/man-pages/man2/perf_event_open.2.html)
were counted one at a time in user mode. Each level-3 frame had to match
stock and every replacement covered 40 blocks and 5,170,146 bytes.
The first run (pmu.csv) overlapped other development. Arvel recorded
96,993,887 median cycles and 657,240 branch misses versus 93,781,104
cycles and 590,198 misses for C++. Generic cache misses were 495,490
and 485,968. These events alone cannot attribute latency to specific loads.

A separate randomized dependent walk measured 5.21, 24.66, 105.18 and
323.23 cycles per load for 32 KiB, 256 KiB, 2 MiB and 16 MiB respectively.
These numbers include loop overhead and address translation on this VM.

```sh
clang -O3 -shared -fPIC -march=x86-64-v3 counters.c -o "$work/counters.so"
taskset -c 2 python -B df_pmu.py "$work" pmu.csv
clang -O3 -march=x86-64-v3 latency.c -o "$work/latency"
taskset -c 2 "$work/latency" >latency.csv
```

The three independent patches in results replace invalid hash indices
with the current position before loading and mask the comparison.
Apply each separately at the repo root and rebuild DoubleFast. All three
passed 195 input/level pairs and 1,429 active blocks per replacement.
In variants.csv (seed 1410), changing both tables reduced median branch
misses from 657,820 to 584,443 but raised instructions from 135,232,525 to
143,162,021. In repeat.csv (seeds 1411–1415), Both lost four of five
cycle comparisons with Arvel and all five with stock. Retain the original
bounds checks. Each series uses counters.compression with the named
libraries in CSV order before shuffling (Stock, Arvel, Long, Short, Both
for variants and Stock, Arvel, Both for repeat).

The [RV64 matrix](results/matrix.txt) records positive boots for five
CPU models under single and multi TCG with 1, 2 and 4 harts and two
repetitions. See [the kernel protocol](../../../../examples/rv64-tasks/README.md).
