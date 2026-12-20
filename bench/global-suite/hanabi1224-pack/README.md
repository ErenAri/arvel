# ARVEL — `hanabi1224/Programming-Language-Benchmarks` Submission Pack

This directory provides a PR-ready package for submitting **ARVEL** to [`hanabi1224/Programming-Language-Benchmarks`](https://github.com/hanabi1224/Programming-Language-Benchmarks).

## Included CLBG Benchmarks (Pure ARVEL, Zero `unsafe`, Zero GC, Zero `-ffast-math`)

| Benchmark | Source Directory | Default `N` | Features Exercised |
| :--- | :--- | :---: | :--- |
| `binarytrees` | `../binary-trees/arvel/` | `19` (up to `21`) | Generational `Arena[TreeNode]` + O(1) bulk `rt_arena_drop` |
| `nbody` | `../n-body/arvel/` | `20,000,000` (up to `50,000,000`) | Strict IEEE-754 `f64` dense SoA buffers |
| `spectralnorm` | `../spectral-norm/arvel/` | `3,500` (up to `5,500`) | Colorless `task.scope` 4-thread parallel matvec |
| `mandelbrot` | `../mandelbrot/arvel/` | `4,000` (up to `16,000`) | Colorless `task.scope` row-parallel binary PBM (`P4`) |
| `fannkuchredux` | `../fannkuch-redux/arvel/` | `11` (up to `12`) | Dense `i32` buffers + AIR range-proofs (`INV-10` safe) |

## Build & Run Commands

```sh
# Baseline x86-64 release build (Tier-2 LLVM -O3 + mold)
arvel build bench/global-suite/binary-trees/arvel --release --out ./binarytrees
./binarytrees 19

# Equal-ISA x86-64-v3 (AVX2+FMA) release build
arvel build bench/global-suite/n-body/arvel --release --target-cpu=x86-64-v3 --out ./nbody
./nbody 20000000
```

## Verification

All 5 benchmarks are verified for exact output parity against C (`clang-22 -O3`), Rust (`rustc -C opt-level=3`), Zig (`-OReleaseFast`), and Go (`go build`) in `bench/global-suite/run_global_bench.py`, with 0 ThreadSanitizer (TSan) races on multi-core `spectral-norm` and `mandelbrot`.
