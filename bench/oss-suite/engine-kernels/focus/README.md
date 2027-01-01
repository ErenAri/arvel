# Zstandard integration and llama.cpp decoding

Three process launches per workload, 21 randomized rounds per launch, seeds
701–703. The tables use the median of the three run medians. Lower is faster.
Runs used logical CPU 2 on one i5-9400F under WSL. Host performance varied
substantially. These measurements do not establish a consistent lead.

## Zstandard 1.5.7

Milliseconds to compress 5,170,146 bytes of Redis source at level 3.
All variants produced the same 1,223,911 compressed bytes and passed stock
decompression. The original bridge made 69,939 calls per compression.

| Integration | Arvel | C | C++ | Rust | Zig |
|---|---:|---:|---:|---:|---:|
| Direct calls | 62.863 | 67.726 | 58.916 | 61.047 | 69.104 |
| Inlined LLVM IR | 65.967 | 62.650 | 65.851 | — | — |

Stock took 61.206 ms and the instrumented Arvel bridge took 71.380 ms.
The direct variants link a local symbol into the compressor. The fused
variants import the function body before optimizing five C translation
units. Disassembly showed 229 static direct call sites per direct library
and none in the fused libraries. Rust and Zig were tested as native objects.
The bridge also counts calls, so these differences include instrumentation,
code layout and build changes. The inlined Arvel version beat direct Arvel
in 33/63 rounds and inlined C in 31/63. Inlining remains experimental.

## llama.cpp FP32 dot products

Milliseconds per token for teacher-forced evaluation of 16 fixed tokens
with batch size one. Model loading and logit comparison were outside the
timer. This measures serial evaluation without sampling. Batched prefill
on the larger model bypassed the FP32 dot function and was excluded.
llama.cpp rounded the context allocation to 256, above the 15M model's
128-token training context. Only the first 16 positions were evaluated.

| Model | Stock | C | C++ | Rust | Zig | Arvel | Compact Arvel |
|---|---:|---:|---:|---:|---:|---:|---:|
| stories260K | 0.4096 | 0.3712 | 0.3596 | 0.3887 | 0.3773 | 0.3621 | 0.3757 |
| stories15M | 9.7634 | 7.7686 | 8.8979 | 7.7369 | 8.7640 | 7.8834 | 8.9990 |

Every implementation matched all stock logit bytes. The two models made
56,192 and 797,696 dot calls per evaluation respectively, with no replacement
fallbacks. The alternate schedule disables unrolling of the 32-float block
loop while keeping the same FMA chains and reduction order. This cut static
vector FMA instructions in engine_dot from 24 to 12. Compact Arvel won
29/63 comparisons against normal Arvel on the smaller model and 25/63 on
the larger one. The default compiler schedule stays unchanged.

## Reproduce

Start with the [suite build](../README.md), including the original model,
in a fresh private Linux work directory. Use Clang and LLVM 18 tools,
GNU binutils and a rebuilt Arvel compiler. The fusion build uses
`arvel build --lib --no-alloc --emit-llvm-dir DIR` to export one textual
LLVM module per compilation unit before Clang optimization. The exported
IR exposes compiler internals and can change between releases.

From the engine-kernels directory with an absolute work path, run

```sh
set -e
curl -fLsS https://huggingface.co/ggml-org/models/resolve/main/tinyllamas/stories15M.gguf -o "$work/large.gguf"
echo "61b50d457809a5194818fd22e6724b456cd7bb9a6264c52c8110684c53f3704a  $work/large.gguf" | sha256sum -c -
python -B fuse.py "$work"
python -B schedule.py "$work"
mkdir "$work/focus"
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
for seed in 701 702 703; do
    taskset -c 2 python -B compress.py "$work" "$work/focus/zstd-$seed.csv" --seed "$seed"
    for model in model large; do
        taskset -c 2 python -B decode.py "$work" "$work/$model.gguf" "$work/focus/$model-$seed.csv" \
            --seed "$seed" --alternate "$work/fusion/compact.so"
    done
done
python -B focus_report.py "$work/focus"
```

Use `python -B focus_report.py focus` to validate the archived logs.
The report checks timing records, complete randomized positions, output
hashes and the expected call counts for the pinned inputs.
