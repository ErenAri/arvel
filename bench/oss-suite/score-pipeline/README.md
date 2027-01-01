# Greedy token selection across five languages

This suite runs one application workload through several open-source projects.
A single-threaded llama.cpp model scores a prompt. For every position, the
native function returns the **first** index with the highest float32 score.
SQLite and DuckDB run the functions in SQL and also fetch whole batches.
The other tests read the same scores from Redis, decompress them with Zstandard,
or transfer them over TCP loopback before selecting tokens.

Only the token selector changes across languages. This is not a rewrite of
the inference, storage, compression or networking engines. The SQL callbacks
include Python and ctypes overhead. Retrieval tests include the host library
and copying costs. Inference measures a prompt evaluation followed by a batch
of selections, not autoregressive generation. TCP uses the host OS network
stack. Redis runs as a private, temporary process with persistence disabled,
using a Unix socket on Linux or authenticated loopback on Windows.

## Reproduce

Use an x86-64-v3 CPU, Python 3.12, Clang and Clang++, Rust, Redis and the
Arvel platform linker (mold on Linux or lld-link on Windows). In a Python
virtual environment, from the repository root:

```sh
cargo build --release -p arvel-cli --locked
python -m pip install numpy==2.5.5 duckdb==2.0.1 redis==8.2.1 zstandard==0.26.0 ziglang==0.14.1
python -m pip install llama-cpp-python==0.3.24 --only-binary=:all: --extra-index-url https://abetlen.github.io/llama-cpp-python/whl/cpu
curl -fL https://huggingface.co/ggml-org/models/resolve/main/tinyllamas/stories260K.gguf -o target/stories260K.gguf
python -B bench/oss-suite/score-pipeline/run.py --model target/stories260K.gguf --rounds 21
```

The tested [TinyLlama stories260K model](https://huggingface.co/ggml-org/models/tree/main/tinyllamas)
has SHA-256 `270cba1bd5109f42d03350f60406024560464db173c0e387d91f0426d3bd256d`.
Set `ARVEL` and `REDIS_SERVER` to absolute executable paths if needed.
Without `--model`, only the differential checks and random arrays run.
The example uses the Linux wheel. The historical Windows run used
llama-cpp-python 0.3.2. Use a compatible wheel for your host.

### Reproduce the native SQL runs on Linux

Install SQLite development headers and the shared SQLite 3 library.
The DuckDB driver links to the installed Python wheel's C API and requires
the matching header. These commands assume CPU 4 is available. Choose
another allowed CPU if necessary. Each log must have a new filename.

```sh
mkdir -p target/score-run
curl -fL https://raw.githubusercontent.com/duckdb/duckdb/v2.0.1/src/include/duckdb.h -o target/score-run/duckdb.h
echo '1c79e6def4d34d0053d0976b292dd7ca558355dd62cd9d6242ff0cf3dfdd1f99  target/score-run/duckdb.h' | sha256sum -c -
export CPATH="$PWD/target/score-run${CPATH:+:$CPATH}" OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
for i in 1 2 3; do
    taskset -c 4 python -B bench/oss-suite/score-pipeline/run.py \
        --model target/stories260K.gguf --native-sqlite --native-duckdb \
        --rounds 21 --csv "target/score-run/linux-$i.csv" || exit 1
done
python bench/oss-suite/score-pipeline/report.py target/score-run/linux-*.csv
```

The optional native adapters prepare the same ordered SQL query once per
language, then execute it 64 times per SQLite sample or eight times per
DuckDB sample. SQLite calls the selector once per row. DuckDB hands a
vector of rows to the callback. Both drivers check BLOB lengths and copy
unaligned rows into aligned storage before calling the same selector.
The clock includes query execution and reading token IDs. The native
measurements exclude preparing the statement and creating the database.

## Comparison design

* All five shared libraries expose the same ABI and run through one native
  batch driver. C and C++ compile the same AVX2 source separately with
  Clang -O3. Rust uses AVX2 intrinsics and opt-level 3. Zig uses vectors
  and ReleaseFast. Arvel builds the actual std/simd module in release mode.
  All target x86-64-v3. The C and C++ rows are not independent algorithms.
* Each implementation tracks the first 128-score block with the winning
  maximum, including any final partial block. It searches only that block
  for the first matching lane in groups of 32, groups of eight and a scalar tail.
  NaNs are outside the API contract. Ties include positive and negative zero.
* The differential test checks 17 rows at each of 143 widths, including zero,
  ties, infinities, non-vector-aligned starts and tails. NumPy is the oracle.
  Every timed result is checked. The runner verifies the retrieved bytes
  before timing each transport. A mismatch fails the run.
* Each row gets one warm-up per language. Timed rounds shuffle language
  order with a fixed seed. Results are medians in microseconds per batch.
  In-memory scans repeat inside the native driver for about 64 MiB per sample.
  Applications other than the native SQL drivers execute once per sample.
  Database setup, compression, Redis
  insertion and TCP connection establishment are outside the timer.

See [measurements](RESULTS.md) for machine details and limitations.
