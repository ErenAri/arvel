#!/usr/bin/env bash
set -euo pipefail
out=$(mkdir "$1" && realpath "$1")
driver=bench/native-probe
{ uname -m; lscpu | grep -E 'Model name|Vendor ID|Architecture|CPU family'; clang --version; gcc --version; rustc -Vv; python3 -m ziglang version; git rev-parse HEAD; } | tee "$out/host.txt"
export ARVEL_BUILD_DIR="$out/objects"
for tier in tier1 release; do
  "${ARVEL:-target/release/arvel}" build examples/byte-scans --lib "--$tier" --no-alloc --no-block --out "$out/$tier.so"
done
gcc -O3 -shared -fPIC "$driver/sum.c" -o "$out/GCC.so"
clang -O3 -shared -fPIC "$driver/sum.c" -o "$out/Clang.so"
g++ -O3 -shared -fPIC "$driver/sum.c" -o "$out/Cpp.so"
rustc -O --crate-type=cdylib "$driver/sum.rs" -o "$out/Rust.so"
python3 -m ziglang build-lib -dynamic -O ReleaseFast -mcpu baseline "$driver/sum.zig" -femit-bin="$out/Zig.so"
python3 "$driver/measure.py" "$out"
