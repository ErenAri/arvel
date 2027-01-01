# DuckDB BLOB search by chunk

Borrowing DuckDB's descriptors reduced the number of C-to-kernel calls
from 5,049 to three per query. The timing advantage was small and inconsistent.
The native Arvel path led two of the three run medians and 6 of 24 individual
key/run medians. It beat the per-row Arvel path in 271 of 504 paired queries.

| Variant | Run 731 ms | Run 732 ms | Run 733 ms |
|---|---:|---:|---:|
| Arvel per row | 2.1418 | 2.1129 | 2.3587 |
| Arvel packed chunk | 2.1381 | 2.1224 | 2.4787 |
| Arvel packed, prepared key | 2.1213 | 2.1195 | 2.4287 |
| Arvel native, prepared key | 2.0703 | 2.0786 | 2.3997 |
| C native | 2.1430 | 2.1030 | 2.3577 |
| C++ native | 2.1702 | 2.1094 | 2.3891 |
| Rust native | 2.1869 | 2.1406 | 2.4043 |
| Zig native | 2.1004 | 2.0966 | 2.3900 |

Each cell is the median over eight keys and 21 randomized rounds in one
single-threaded process on the same i5-9400F WSL host. Earlier packed-only
pilots are preserved as 721–723. [report.py](report.py) validates 731–733.
All native paths take DuckDB's existing string descriptors. The other
languages reuse their existing search algorithms inside a chunk loop.
C and C++ share source. Only Arvel explicitly prepares its key once per
chunk. C, C++, Rust and Zig compilers may hoist invariant work.

The [adapter](../batch_driver.c) uses the pinned 2.0.1 C API. It checks
the 16-byte little-endian string layout at compile time. Native Arvel reads
inline values up to 12 bytes and borrowed pointers for longer values.
Chunks with nulls use the fallback path. The adapter preallocates scratch
space and includes descriptor packing, dispatch counters, SQL sorting and
result transfer in the timing. Only the Arvel library has effect checks.
The [runner](../batch.py) checks every offset against Python bytes.find,
including nulls, empty keys, embedded zeros, UTF-8 bytes and inline boundaries.
These are zero-based BLOB offsets with −1 for absent and a separate SQL null.
The earlier [instr test](../duck-search/README.md) returned character positions
using a different query and driver. Its absolute times are not comparable.

## Isolated fusion check

The [byte-scan example](../../../../examples/byte-scans/README.md) processed
5,170,146 bytes of Redis source and returned 185,422 commas and line feeds.
Across 63 randomized pairs the shared-borrow version took 1.069 ms median
versus 1.472 ms for separate inputs pointing to identical bytes. It won all
63 pairs. The [measurements](counts.csv) include the extra argument and
validation for the second borrow. This is separate from the DuckDB timings.

## Reproduce

Follow the [suite setup](../README.md) using a newly built Arvel compiler
and a fresh private work directory. From the engine-kernels directory run

```sh
set -e
curl -fsSL https://raw.githubusercontent.com/duckdb/duckdb/v2.0.1/src/include/duckdb.h -o "$work/duckdb.h"
echo "1c79e6def4d34d0053d0976b292dd7ca558355dd62cd9d6242ff0cf3dfdd1f99  $work/duckdb.h" | sha256sum -c -
clang -I"$work" -Wall -Wextra -Werror -fPIC -O3 -shared batch_driver.c \
    "$(python -c 'import _duckdb;print(_duckdb.__file__)')" -o "$work/scan.so"
for seed in 731 732 733; do
    taskset -c 2 python -B batch.py "$work" "$work/$seed.csv" --seed "$seed"
done
python -B batch-results/report.py "$work"
```

Omit the directory argument to validate the archived measurements.
For the isolated scan test, use the [example build](../../../../examples/byte-scans/README.md)
and generate the input with

```sh
python -B -c 'from run import Path,source_data; import sys; w=Path(sys.argv[1]); (w/"sources.bin").write_bytes(source_data(w))' "$work"
taskset -c 2 python -B ../../../examples/byte-scans/check.py ../../../target/scans.so "$work/sources.bin" "$work/counts.csv"
```
