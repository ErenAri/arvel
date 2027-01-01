# Profile-guided Arvel builds inside DuckDB

The same Arvel BLOB search kernel was built twice at release optimization
for x86-64-v3. Only the second build used a merged execution profile.
Training used Zstandard compression sources and eight training keys.
Evaluation used 5,049 Redis source chunks of up to 1,024 bytes and eight
different keys. Both phases also run the same synthetic correctness checks.
The [driver](../batch.py) checks every position against Python bytes.find.

| Seed | Ordinary median | Profiled median | Reduction | Faster query pairs |
|---|---:|---:|---:|---:|
| [761](761.csv) | 1.2325 ms | 1.2045 ms | 2.27% | 119/168 |
| [762](762.csv) | 1.5597 ms | 1.4797 ms | 5.13% | 106/168 |
| [763](763.csv) | 1.2197 ms | 1.1789 ms | 3.35% | 121/168 |

Each seed covers 21 rounds with randomized execution order per key.
The medians include SQL execution and result transfer. All timed queries
borrowed three DuckDB chunks. These are repeated measurements of one query
family on one WSL host. Variation between runs exceeded the effect size.
The experiment compares two Arvel builds and says nothing about a lead
over C, C++, Rust or Zig.

## Reproduce

From the engine-kernels directory, run `python -B pgo-results/report.py`
to validate the archived CSVs. For a new run follow the
[suite setup](../README.md) and [adapter build](../batch-results/README.md)
through creation of `$work/scan.so`. Set ARVEL to the absolute path to the
new release compiler. Use Clang 18 with its matching compiler-rt profile
runtime and llvm-profdata-18. For a locally extracted runtime, set
`ARVEL_CLANG_RESOURCE_DIR` to the Clang resource directory containing lib/linux.

```bash
set -eu
p="$work/pgo"
mkdir "$p"
build_kernel() {
    local name="$1"
    shift
    (cd ../../..
     ARVEL_BUILD_DIR="$p/obj-$name" "$ARVEL" build bench/oss-suite/engine-kernels/arvel \
         --lib --release --no-block --no-alloc --target-cpu=x86-64-v3 --out "$p/$name.so" "$@")
}
build_kernel baseline
build_kernel train --profile-generate
LLVM_PROFILE_FILE="$p/duck-%m-%p.profraw" taskset -c 2 python -B batch.py \
    "$work" "$p/training.csv" --pgo train --rounds 4
llvm-profdata-18 merge "$p"/duck-*.profraw -o "$p/duck.profdata"
llvm-profdata-18 show --all-functions --counts "$p/duck.profdata"
build_kernel optimized --profile-use "$p/duck.profdata"
for seed in 761 762 763; do
    taskset -c 2 python -B batch.py "$work" "$p/$seed.csv" --pgo evaluate --seed "$seed"
done
python -B pgo-results/report.py "$p"
```

Use a fresh directory for each training run. Keep the source, target and
optimization settings fixed between builds. LLVM can diagnose missing
functions and changed control flow but cannot detect every source change.
The training build writes counters and profile files. Effect checks apply
to Arvel code before instrumentation and exclude the profiling runtime.
Only the ordinary and profile-use builds enter the timed comparison.
