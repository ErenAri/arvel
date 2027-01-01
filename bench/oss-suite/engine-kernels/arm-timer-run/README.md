# Intel i5-9400F under Ubuntu WSL

The [paired native probe](paired.csv) measured 93 calls per implementation.
Median times in ns were 44,002 for the new baseline reduction, 55,303 with
loop scans disabled, 49,202 for GCC, 49,003 for G++, 70,303 for Clang,
55,502 for Rust and 69,903 for Zig. [Another run](intel.csv) without the
plain control showed substantial host variance. These are same-host
measurements on one input. Run bash bench/native-probe/run.sh with a fresh
output directory to repeat.

## Engine measurements

Follow the [engine setup](../README.md) and build the complete DoubleFast
libraries via dfast/build_blocks.py. Run from the engine directory with
the work directory and model set in the shell:

```sh
python3 dfast/verify.py "$work" "$work/blocks"
for seed in 1601 1602 1603; do
    taskset -c 2 python3 run.py "$work" "$model" "$seed.csv" --double-fast "$work/blocks" --seed "$seed" --rounds 21
done
python3 report.py --double-fast 160?.csv
```

The model SHA-256 was 270cba1bd5109f42d03350f60406024560464db173c0e387d91f0426d3bd256d.
All 195 compression input and level pairs passed, including 111 exercising
DoubleFast. The [report](report.md) gives median times in microseconds.
Redis led all peers in three runs and DuckDB in one. Neither llama.cpp
nor Zstandard swept the peers in any run. These are kernel substitutions
in existing engines. The x86-64-v3 engines use a separate path from the
baseline reduction. Rebuilding after the compiler changes reproduced
the same Arvel library text and DoubleFast object byte for byte.
