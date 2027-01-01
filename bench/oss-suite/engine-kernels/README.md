# Internal kernel comparisons

See the [FP32 and DoubleFast follow-up](alias-run/README.md) for repeat measurements and the single-token profiling option.

See the [packed llama.cpp trial, Zstandard counters and four-engine repeat](quantized/README.md).

The [scheduling experiment](scheduling/README.md) combines `--with-control`
and `--double-fast` to compare two Arvel builds in each randomized round.

Use the [DoubleFast build](dfast/README.md) with `--double-fast` to replace
the whole level-3 no-dictionary block search in Zstandard. The default
measurement below still uses the smaller prefix-counting hook.

See the [native scheduling results](metal-results/README.md) for the
first-vector Zstandard path, ordered FP32 tail and direct-link experiments.

The [ordinary-loop trials](loop-results/README.md) compare the new compiler
pass with a same-source control, optimized peers and stock engines.

The [batch experiment](batch-results/README.md) compares per-row calls,
packed chunks and DuckDB's native BLOB descriptors across eight search keys.

The [Zstandard and llama.cpp experiments](focus/README.md) test direct linking,
cross-language inlining and FP32 dot-product scheduling on two model sizes.

See the [four-engine follow-up](followup/README.md) for the latest runs,
matched AVX2 C controls and the repeatability check.

This Linux x86-64-v3 experiment runs four upstream engines with the
[Arvel kernels](arvel/kernels.arvel.impl) and matched C, C++, Rust and Zig
implementations. All replacements run inside the engine process. They are
opt-in benchmarks and leave installed libraries, servers and user data alone.

| Engine | Replaced work | Correctness check |
|---|---|---|
| llama.cpp via llama-cpp-python 0.3.24 | GGML `ggml_vec_dot_f32` for single-row lengths divisible by four | Identical bytes for every float32 logit on a 128-token evaluation |
| DuckDB 2.0.1 | Byte-pointer overload of `duckdb::FindStrInStr` called by SQL `instr` | Every ordered position matches stock and Python's Unicode search |
| Zstandard 1.5.7 | `ZSTD_count` after the first eight bytes match and at least 32 bytes remain | Identical level-3 compressed bytes and stock decompression |
| Redis 7.2.4 | `redisPopcount` in the server's `BITCOUNT` command | Full key and offset range checked against Python's integer bit count |

The [original results](RESULTS.md) include regressions. The [Redis follow-up](redis-results/README.md)
compares the new block reduction with the original loop and a matched AVX2 C implementation.
These tests do not measure
all model types, query operators, compression levels or Redis commands.

## Reproduce

Use Python 3.12 in a virtual environment on Linux with AVX2, FMA, Clang,
Clang++, GNU Make, curl, Rust and mold. The build downloads and verifies the
upstream Redis and Zstandard archives, compiles their unmodified versions,
then patches only the extracted copies. Use a new private build directory.
On WSL put temporary Unix sockets on a Linux filesystem.

```sh
cargo build --release --locked -p arvel-cli
python -m pip install numpy==2.5.5 redis==8.2.1 duckdb==2.0.1 ziglang==0.14.1
python -m pip install 'https://github.com/abetlen/llama-cpp-python/releases/download/v0.3.24/llama_cpp_python-0.3.24-py3-none-manylinux_2_17_x86_64.manylinux2014_x86_64.whl#sha256=e119085abbad0038c16e696bb15444a1bdec423bcbc69533e346c3dbbcc456a3'
suite=bench/oss-suite/engine-kernels
work=$(mktemp -d)
curl -fLsS https://huggingface.co/ggml-org/models/resolve/main/tinyllamas/stories260K.gguf -o "$work/model.gguf"
echo "270cba1bd5109f42d03350f60406024560464db173c0e387d91f0426d3bd256d  $work/model.gguf" | sha256sum -c -
python -B "$suite/build.py" "$work"
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
for i in 1 2 3; do
    taskset -c 2 python -Bu "$suite/run.py" "$work" "$work/model.gguf" "$work/run$i.csv" \
        --rounds 21 --seed $((110+i)) || exit 1
done
python "$suite/report.py" "$work"/run*.csv
python "$suite/report.py" --internal "$work"/run*.csv
```

Use an available logical CPU in place of 2 if necessary. Set `ARVEL` to the
absolute path of the newly built compiler if using a custom Cargo target.

## Checking kernel allocation

The benchmark builds with `arvel build --lib --no-alloc --no-block`. This opt-in
check by default scans every lowered function in the library before object generation,
including private functions, other packages and release specializations.
It rejects arena creation and growth and calls outside the build unless
they are on the explicit list in [pipeline.rs](../../../crates/arvel-cli/src/pipeline.rs).
The list covers the loads, arithmetic and SIMD helpers used here. Calls
to other library functions pass because their bodies are checked too.
An unclassified external call fails even if it happens to allocate nothing.
The suite keeps this whole-library default. Mixed libraries can use
[`--effect-root`](../../../examples/byte-scans/README.md#checking-selected-entry-points)
to check the call graph of specific exports instead.

The check concerns explicit heap operations and calls in canonical IR.
Stack storage, generated machine code, linker interposition, loader activity,
trap handling and engine allocations are outside its scope. It gives no
latency guarantee. The [effect checks](../../../examples/byte-scans/README.md)
cover selected operations and known calls in Arvel. The read-only `BorrowedBytes` views in
Redis and DuckDB pair an address with its size. The FFI caller remains
responsible for the validity and lifetime of the memory.
The build and timing commands use local shared libraries. Only run binaries
from trusted builds. Logs are created exclusively and never overwritten.

## How the integrations work

* The Python runner loads [bridge.c](bridge.c) into its own process before
  importing either pinned wheel. The bridge resolves the two exported ELF
  symbols and forwards stock calls to the original addresses in those wheels.
  It requires these exact ABIs. Calls with unsupported GGML shapes fall back
  to stock. A non-stock timed sample with no calls or any fallback fails.
  The replacement combines four SIMD FMA accumulators in GGML's order,
  then performs ordered, separate multiplies and additions for the remainder.
  The model exercises a 172-float width including a 12-float remainder.
* DuckDB searches 1,024-byte pieces of source code for `return ` including
  its space. A pair of 32-byte equality masks selects candidate positions.
  Short needles use overlapping word loads and longer ones use prefix matching.
  All reads stay within the supplied lengths. The SQL result includes sorting
  and fetching all positions.
* The patched Zstandard library resolves `bench_long_match` from the same
  process-local bridge. The inline short rejection remains in upstream C.
  Direct comparison costs include the extra call boundary and instrumentation.
* Redis builds two private server binaries with libc allocation. Each candidate
  server loads its own kernel library on its first bit count. The harness checks
  the entry marker on shutdown and the server's per-sample command count.
  One full-key call dispatches once to the kernel. Each server uses a separate
  temporary Unix socket with persistence and TCP disabled.
* C and C++ compile the same AVX2 source separately with Clang -O3. Rust uses
  opt-level 3 and AVX2 intrinsics. Zig uses ReleaseFast and vectors. All target
  x86-64-v3. C and C++ are two compiler modes of the same algorithm. Arvel
  uses release mode with explicit unaligned byte loads and wrapping index
  arithmetic. All five use the same engine adapters.
* The differential checks include empty and unaligned buffers, tails, absent
  keys, the first mismatch at different offsets and random dot products.
  Model setup, database population, codec validation and server startup are
  outside the timers. Timing includes Python dispatch for each operation,
  plus a local socket round trip per Redis command.

## Screen for regressions against a control build

Use at least three independent launches of the same workload, host and
build configuration. Include the previous Arvel binary as Control in
every randomized launch. From this directory, replay the historical data with

```sh
python3 regression.py --limit-percent 10 metal-results/921.csv metal-results/922.csv metal-results/923.csv
python3 regression.py --limit-percent 10 --double-fast scheduling/140[1-6].csv
python3 test_regression.py
```

For each engine the script compares median elapsed time per operation
against Control within each launch. Positive percentages mean slower.
It exits 1 when a strict majority of launches for any engine exceed the
specified tolerance and 2 for invalid input. It checks the peer matrix,
fallbacks, repetitions and duplicate launch data. The operator must
verify hardware, build provenance and independence separately.

The 10 percent tolerance is a test fixture. Calibrate real limits on
independent machines before using them for release decisions. CI replays
archived data and injects a slowdown into one launch and then two.
This checks detection logic. It does not time the current compiler.
