# Active Q4 panels and zero-literal sequences

All measurements used one Intel i5-9400F under Ubuntu WSL with CPU 2
affinity. A win compares the medians within one launch. The CPU and
system were not isolated. Results do not establish general superiority.

## llama.cpp

Local Firecrawl research on the [GGML repacker](https://github.com/ggml-org/llama.cpp/blob/master/ggml/src/ggml-cpu/repack.cpp)
and [x86 code](https://github.com/ggml-org/llama.cpp/blob/master/ggml/src/ggml-cpu/arch/x86/repack.cpp)
identified the 8x8 layout. The installed llama-cpp-python 0.3.24 library
actually dispatched to ggml_gemv_q4_0_8x8_q8_0. Its default repacking
stays enabled. Each call processes eight-row panels with per-row FP16
scales. The Arvel wrapper drives the panel loop. The new x86-64-v3/v4
LLVM intrinsic computes unsigned-by-signed byte products and removes
the shared zero point once per block. It requires valid, disjoint output
and input ranges, finite scales and Q8 values in [-127,127]. The raw
pointers and buffer sizes are caller obligations.

One untimed warmup and 21 shuffled rounds per launch after an exploratory
pilot. Each mode includes the interposer, Python and one-thread decode of
32 fixed tokens from the [same Q4 stories15M model](../README.md).
All 1,344 calls per decode used the selected path. Every logit matched
bit for bit. The comparison is limited to this kernel and model.

| Launch | Native ms | Arvel ms |
|---|---:|---:|
| [1](panel1.csv) | 70.979 | 67.231 |
| [2](panel2.csv) | 69.884 | 68.890 |
| [3](panel3.csv) | 71.101 | 71.968 |
| [4](panel4.csv) | 66.788 | 64.643 |
| [5](panel5.csv) | 68.221 | 65.106 |

Median paired time reduction was 3.21%. Keep this path experimental.
Run in engine-kernels with a separate directory for this probe.

```sh
mkdir -p "$work/panel"
"$ARVEL" build quantized/arvel --release --target-cpu=x86-64-v3 --lib --no-alloc --no-block --crate-type=cdylib --out "$work/panel/Arvel.so"
clang -O3 -shared -fPIC quantized/panel.c -o "$work/panel/panel.so"
for n in 1 2 3 4 5; do
  taskset -c 2 python -B quantized/panel.py "$work/panel" "$work/q4.gguf" >"panel$n.csv"
done
bash ../../native-probe/panel.sh "$work/oracle"
```

The Python probe first compares 256 randomized shapes against the
installed GGML. The native probe independently decodes every nibble in
C and checks unaligned buffers and output guards on 256 shapes.

## Zstandard

The [initial PMU screen](variants.csv) compared stock, the previous
Arvel block (e9858f8), Zero (skip zero-literal copies), Tiny (reduce
the 16-byte fast copy to eight bytes) and Back (precompute the backward
search floor). All passed 195 input/level pairs, including 1,429 active
blocks per replacement. Only Zero was adopted. On the level-3 Redis
corpus, instructions fell from 135,232,468 to 133,506,582. Branch misses
increased from 655,358 to 659,827. In [seven repeats](repeat.csv),
median paired cycles fell 1.57% against previous Arvel. Zero beat previous
Arvel seven times and stock twice. Use counters.compression with
Stock, Arvel (previous) and Zero (current), seeds 1511 through 1517,
event cycles, one warmup and 21 shuffled rounds per seed. See the
[PMU build instructions](../README.md). The final compiled objects for
both kernels matched the timed objects byte for byte.

## Four-engine repeat

Same [suite and flags](../README.md) with seeds 1911–1913, using the current
DoubleFast build. Run `python -B report.py --double-fast quantized/panels/191?.csv`
from engine-kernels. The llama.cpp row uses the original F32 workload.
Each cell is the median of launch medians in microseconds.

| Engine | Stock | C | C++ | Rust | Zig | Arvel | First |
|---|---:|---:|---:|---:|---:|---:|---:|
| llama.cpp | 15106.20 | 14575.90 | 15194.50 | 15902.20 | 15254.30 | 15072.00 | 0/3 |
| DuckDB | 4763.00 | 3729.20 | 3418.80 | 3386.40 | 3541.20 | 3272.10 | 3/3 |
| Zstandard | 25920.10 | 28534.00 | 27076.80 | 29106.00 | 30669.40 | 25606.60 | 1/3 |
| Redis | 898.26 | 554.06 | 539.66 | 576.70 | 592.58 | 500.80 | 3/3 |
