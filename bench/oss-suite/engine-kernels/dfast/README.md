# Zstandard DoubleFast in Arvel

This experiment replaces `ZSTD_compressBlock_doubleFast` inside Zstandard
1.5.7. The [Arvel implementation](arvel/block.arvel.impl) searches both
hash tables, chooses matches, extends them forward and backward, updates
repeat offsets and writes literals and sequences. The
[latest scheduling experiment](../scheduling/README.md) computes both
hashes from one current word and defers lookahead to match paths.
It uses unaligned stores and
a logical right shift for hash indexing. The release object has one
external dependency, `memcpy`.

The [adapter](adapter.c) translates private Zstandard structures and
counts block calls and bytes. C and C++ use upstream zstd_double_fast.c
compiled with Clang and Clang++ at -O3. [Rust](block.rs) at opt-level 3,
[Zig](block.zig) at ReleaseFast and Arvel in release mode use the same
adapter. All builds target x86-64-v3. Stock uses the unwrapped library.
The wrapper and adapter costs are included in the respective timings.
The ports derive from Zstandard under its [BSD license](LICENSE.zstd).

This is a single-threaded, little-endian benchmark using trusted pointers
and Zstandard's private buffer and window invariants. Dictionary routines,
other compression strategies, entropy coding and framing remain upstream.
Do not use the adapter as a general-purpose compression API.

## Correctness

[verify.py](verify.py) compares complete frames and decompresses each
with stock. All five implementations passed 65 inputs at levels 2, 3 and
4, including boundary sizes, long matches, long literal runs, random bytes
and window transitions. Of 195 input/level pairs, 111 entered DoubleFast,
for 1,429 calls per implementation. The remaining pairs exercise upstream
dispatch and cannot demonstrate block correctness.

Each timed level-3 compression processes 5,170,146 bytes of Redis C sources
in 40 DoubleFast calls per replacement. The runner checks the byte and
call totals, exact compressed output (1,223,911 bytes) and round trip after
timing. The stock frame SHA-256 is
`6be1d3c611a8ead49df88b459312551c1e3d7db1584c4cac91a4ceae61c8bdec`.

## Delayed lookup at `159fbef`

This revision carries the next word and hash slot, then reads the
long-table index alongside the short-table index on the next iteration.
Only a short match needs an immediate lookahead read. This removes one
loop-carried index. The resulting library passed the same differential
checks. These are the [three follow-up runs](results/delayed/) in
microseconds, using the same protocol as the first experiment below.

| Engine | Stock | C | C++ | Rust | Zig | Arvel | Beats four peers | Beats stock |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| llama.cpp | 14850.63 | 13656.06 | 15315.85 | 12618.00 | 15150.44 | 12754.31 | 1/3 | 3/3 |
| DuckDB | 4323.83 | 3288.07 | 3205.06 | 3221.67 | 3200.06 | 2966.26 | 3/3 | 3/3 |
| Zstandard | 24769.69 | 24526.58 | 24464.38 | 25364.73 | 26850.70 | 25958.86 | 1/3 | 1/3 |
| Redis | 884.61 | 641.99 | 617.75 | 617.49 | 646.81 | 508.43 | 3/3 | 3/3 |

The Zstandard peer win and stock win occurred in different runs. No
run beat both. The median paired difference against stock was 0.94%
slower. The repeatability check failed on wall and CPU time.

To isolate the loop change, a separate local pilot compared the initial
and delayed Arvel libraries on the same level-3 input. After warmup, each
group ran A-B-B-A with first implementation chosen randomly. Across 41
groups per seed (981–983), the median ratio of delayed to initial total
time per group was 0.968, 0.988 and 0.982. Every frame matched the stock
digest. Only summary values were retained for this pilot. Host load varied
between batches, so comparing absolute times across the two tables would
overstate the gain.

## Initial implementation at `07c1f5b`

Arvel won against all four peers in three of six Zstandard runs and beat
stock in two. For each seed, divide Arvel's median wall time by stock's
median and subtract one. The differences in seed order were −11.2%,
+1.4%, +11.8%, −14.4%, +2.5% and +4.1%. The median paired difference was
**1.97% slower than stock**. This comparison keeps runs together, which
matters because stock ranged from 27.4 to 87.2 ms on this busy host.

Each cell below shows the median of six run medians in microseconds
(lower is better). Win counts compare medians within the same run.
Seeds 961–963 and 964–966 each used one warmup and 21 shuffled rounds
on CPU 2 of an i5-9400F under Ubuntu WSL. Each Redis sample averages
five requests. Only the Zstandard replacement changed from the
[previous suite](../metal-results/README.md).

| Engine | Stock | C | C++ | Rust | Zig | Arvel | Beats four peers | Beats stock |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| llama.cpp | 19464.73 | 17629.29 | 19225.92 | 17964.86 | 19259.17 | 18543.84 | 1/6 | 5/6 |
| DuckDB | 5579.38 | 4317.57 | 3995.55 | 3926.30 | 3905.06 | 3905.98 | 3/6 | 6/6 |
| Zstandard | 38497.77 | 37920.17 | 40995.54 | 38294.30 | 39169.15 | 35621.76 | 3/6 | 2/6 |
| Redis | 1468.53 | 907.64 | 981.98 | 1268.53 | 888.18 | 832.43 | 5/6 | 6/6 |

On process CPU time, Arvel beat all four peers on Zstandard in two of six
runs. The suite's strict repeatability check failed with these runs and
the existing Redis size controls (seeds 931–933). These workloads cannot
establish a consistent performance lead.

## Reproduce

Check out `159fbef` for the delayed lookup results below or use the
[new protocol](../scheduling/README.md) to include that build as a control.

From the repository root, complete the [suite setup](../README.md#reproduce)
through the build and thread environment exports. Keep the virtual
environment active and the same `work` and `suite` shell variables.
Use an available logical CPU in place of 2 if needed.

```sh
set -e
python -B "$suite/dfast/build_blocks.py" "$work/blocks"
taskset -c 2 python -B "$suite/dfast/verify.py" "$work" "$work/blocks"
for seed in 971 972 973; do
    taskset -c 2 python -Bu "$suite/run.py" "$work" "$work/model.gguf" \
        "$work/$seed.csv" --double-fast "$work/blocks" --seed "$seed"
done
python -B "$suite/report.py" --double-fast "$work"/97?.csv
python -B "$suite/report.py" --double-fast --internal "$work"/97?.csv
```

To inspect the archived runs directly, use
`python -B bench/oss-suite/engine-kernels/report.py --double-fast bench/oss-suite/engine-kernels/dfast/results/delayed/*.csv`.
For the first implementation use `dfast/results/*.csv` instead.

## Hosted x86-64 and AArch64 runs

With the release CLI built, Clang, Make, Rust, Python 3.12 and ziglang
0.14.1 installed, run the following from the repository root in a fresh
directory.

```sh
python3 -B bench/oss-suite/engine-kernels/dfast/host.py "$(mktemp -d)"
```

The native probe workflow runs this command on both Linux architectures.
It checks pinned source hashes for Zstandard 1.5.7 and Redis 7.2.4 and
verifies all six libraries before measuring. The Arm build uses Armv8-A
for Clang, generic AArch64 for rustc, baseline for Zig and the default
Arvel target. The x86 build targets x86-64-v3. No PGO or LTO is requested.
See the [upstream block](https://github.com/facebook/zstd/blob/v1.5.7/lib/compress/zstd_double_fast.c)
and [build script](build_blocks.py).

Each timed level-3 frame must match stock bytes. All five instrumented
variants must enter DoubleFast 40 times and cover all 5,170,146 bytes
of the Redis C corpus. Three seeds run in one process, each with one
warmup and 21 randomized rounds on the first allowed logical CPU.
Raw CSVs include wall time, process CPU time, sizes and frame digest.
The workflow uploads these with compiler and host details. Timings on
a shared runner are observations, not regression thresholds. The
correctness checks are required for CI success.

### Repeat probe scheduling

The [raw Linux x86-64 counters](results/probe/cycles.csv) compare stock
Zstandard 1.5.7, Control (Arvel at 71c09b4) and Early (the repeat load
before the table writes). Each seed shuffles the three implementations
over 21 rounds of the level-3 Redis corpus in counters.py, pinned to CPU 2
on an i5-9400F under WSL. All three use the same upstream objects.
Across 105 frames per implementation the medians were 111,068,164,
111,413,229 and 110,936,448 cycles respectively. Early led Control on
four seed medians and Stock on two. The small differences do not
establish a consistent speed advantage.

With Clang 18.1.3 targeting x86-64-v3, LLVM reported 21 spills in both
builds and 79 vs 61 reloads. Static stack usage fell from 200 to 184
bytes. To inspect a host.py output directory, run this from its blocks
subdirectory with the same Clang used to build Arvel's object.

```bash
clang -O3 -march=x86-64-v3 -fPIC -c -x ir obj/*/block.arvel.impl.ll \
  -o probe.o -Wno-override-module -fstack-usage -fsave-optimization-record \
  -foptimization-record-passes=regalloc
cmp Arvel.o probe.o && cat probe.su && grep -A15 SpillReloadCopies probe.opt.yaml
```

### Paired native schedules

The standalone host.py run includes Late (guarded probe after hash-table
writes), TopDown and BottomUp alongside the original six libraries.
The last two use the current Arvel source with different LLVM scheduling
directions. The harness checks identical input IR for these two, verifies
all libraries against stock and randomizes the order within every round.
Compare the same seed and round on one host. Identical object hashes are
a noise control. Linux x86-64 also prints per-function resource reports.
The unmodified six-library suite remains available via build_blocks.py.
See [LLVM's scheduler](https://github.com/llvm/llvm-project/blob/llvmorg-18.1.8/llvm/lib/CodeGen/MachineScheduler.cpp).

The standalone probe also measures Literal32, an experimental pair of
16-byte copies for 17–32 literal bytes. Both accesses stay inside the
literal span. Overlapping destination bytes receive the same values.
Eight extra periodic inputs exercise sizes around both thresholds, for
219 input/level pairs including 127 active pairs and 1,447 blocks per
replacement. The default kernel retains its original copy strategy.
