# Score pipeline results

## Linux x86-64 with 128-score blocks

Arvel had the lowest median in all three runs on the real model scores,
the native SQLite query and Linux TCP. Its median time for the model scores
was 11.4% lower than C++, the fastest alternative in the summary. The native
SQLite and TCP differences were smaller (4.0% and 1.5% respectively).
These are observations from one shared WSL host. They do not establish
statistical significance or superiority across machines.

The isolated selector took 5.302 µs, about 0.04% of the 13,085.700 µs
inference pipeline. Eliminating its cost entirely would have little effect
on inference. DuckDB, Redis, Zstandard and full inference showed no
consistent Arvel lead. Redis illustrates why the run count matters.
Arvel had the lowest median of medians but placed first in only one run.

Each cell shows the median of three run medians in microseconds per batch.
The last column counts strict first places against all four alternatives.
The [three raw logs](measurements/) contain 21 randomized rounds per run.
Use `python report.py measurements/linux-*.csv` from this directory on Linux
to reproduce this table.

| Batch | C | C++ | Rust | Zig | Arvel | Arvel first |
|---|---:|---:|---:|---:|---:|---:|
| random 64x512 | 2.618 | 2.789 | 2.791 | 4.810 | 2.136 | 3/3 |
| random 64x4096 | 23.873 | 23.217 | 22.693 | 35.971 | 21.784 | 3/3 |
| random 64x32000 | 673.311 | 700.163 | 739.602 | 796.643 | 703.150 | 1/3 |
| scores only | 6.248 | 5.982 | 6.179 | 9.686 | 5.302 | 3/3 |
| SQLite native UDF | 34.421 | 33.235 | 32.941 | 39.185 | 31.620 | 3/3 |
| DuckDB native UDF | 782.754 | 769.079 | 811.581 | 847.970 | 802.280 | 1/3 |
| llama.cpp eval | 13406.918 | 13202.506 | 13215.207 | 13062.198 | 13085.700 | 0/3 |
| SQLite | 42.102 | 41.702 | 42.302 | 45.302 | 41.803 | 2/3 |
| SQLite SQL UDF | 933.050 | 959.752 | 930.049 | 960.652 | 933.850 | 1/3 |
| DuckDB | 521.827 | 508.726 | 518.026 | 515.626 | 539.928 | 1/3 |
| DuckDB SQL UDF | 2017.108 | 1900.099 | 1930.300 | 1960.604 | 1938.303 | 1/3 |
| Zstd decompress | 237.413 | 245.713 | 238.413 | 254.814 | 244.013 | 0/3 |
| Redis GET | 389.320 | 392.521 | 387.721 | 408.522 | 386.221 | 1/3 |
| Linux TCP | 146.207 | 144.508 | 144.807 | 148.408 | 142.307 | 3/3 |

The two unqualified database labels mean BLOB retrieval followed by selection.
Native UDFs run prepared SQL through the database C API, including result
retrieval. SQL UDFs without the native qualifier include Python callbacks.
Each log includes all workloads, including the random inputs.

The host was an Intel Core i5-9400F under WSL2 Linux 6.6.87.2. Each run used
logical CPU 4, one model thread, Clang and Clang++ 18.1.3, rustc 1.100.0,
Zig 0.14.1 and this Arvel release build. Libraries included Python 3.12.3,
NumPy 2.5.5, llama-cpp-python 0.3.24, SQLite 3.45.1, DuckDB 2.0.1,
Redis 7.0.15 and Zstandard 1.6.0. The 128×512 scores had SHA-256
`9b09a91fd6782533a5a16ea188ce93e305070f1a9b73407320472aa45f101fd9`
in all three runs. This differs from the older Windows data. The same
input was used for all languages within each run.

## Earlier Windows x86-64 results

These historical measurements predate the blocked algorithm and native SQL
drivers. They use a different llama.cpp build and should be compared only
within the Windows table.

Arvel led all four comparators in each run on the synthetic 64×4096 array.
It did not do so on any application workload across all three runs. The
fastest selector on actual llama.cpp scores changed from C to C++ to Rust.
A faster selector can save only a small fraction of the time spent in
inference, SQL callbacks or network transfers.

The table gives the median of three run medians in microseconds per batch.
Lower is better. Each run used 21 timed rounds after warm-up. See
[all run medians](runs.csv) and the [method and commands](README.md).
The host was not isolated. For instance, the Arvel TCP result varied from
388 to 1466 µs. Small differences do not establish a reliable ranking.

| Batch, µs | C | C++ | Rust | Zig | Arvel |
|---|---:|---:|---:|---:|---:|
| Random 64×512 | 6.473 | 5.696 | 5.961 | 8.874 | 6.759 |
| Random 64×4096 | 36.712 | 42.658 | 41.061 | 41.531 | 28.067 |
| Random 64×32000 | 1093.55 | 823.9 | 1081.838 | 1031.737 | 887.062 |
| Model scores only | 16.589 | 14.207 | 16.523 | 15.649 | 15.171 |
| llama.cpp evaluation + selection | 29950.1 | 30308.9 | 26044.6 | 27733.8 | 27662.1 |
| SQLite fetch + selection | 48.9 | 49.5 | 47.4 | 49.2 | 47.9 |
| SQLite SQL UDF | 1128.9 | 1122.8 | 1459.5 | 1343 | 1087.4 |
| DuckDB fetch + selection | 944.3 | 1073.8 | 1058.4 | 1010.5 | 980.7 |
| DuckDB SQL UDF | 2475.1 | 2503.7 | 2076.8 | 2580.2 | 2522.9 |
| Zstd decompress + selection | 354.9 | 343.8 | 344.3 | 349.2 | 351 |
| Redis GET + selection | 1242.2 | 1367.9 | 1552.5 | 1825 | 1616 |
| Windows TCP + selection | 476.1 | 468.9 | 569.6 | 515.2 | 537.6 |

## Environment and checks

* Intel Core i5-9400F, Windows x64, Clang and Clang++ 22.1.0, rustc 1.93.1,
  Zig 0.14.1, local Arvel release build with the SIMD changes in this tree.
* Python 3.12.15, NumPy 2.5.5, SQLite 3.53.1, DuckDB 2.0.1, Redis 7.4.2
  (Windows MSYS2 port), Zstandard 1.6.0, llama-cpp-python 0.3.2.
* Model output was 128 rows of 512 float32 values. Its SHA-256 was
  `b117c9db9a2be1d45bff47fcdc85feaaabee033e5289dfbd6031238fc02e6c26`
  in all three runs. The differential cases and application checks passed.
* Windows loopback results describe only this machine and OS.
