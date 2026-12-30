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

# Compare with the same compiler's generic loop and check each tail at
# an inaccessible page boundary. Use separate objects for the control.
ARVEL_BUILD_DIR="$out/plain" "${ARVEL:-target/release/arvel}" build examples/byte-scans \
    --lib --release --no-loop-scans --out "$out/plain.so"
python3 "$driver/measure.py" "$out"
for tier in tier1 release plain; do
    clang -O2 "$driver/bounds.c" "$out/$tier.so" -o "$out/bounds"
    "$out/bounds"
done
"${ARVEL:-target/release/arvel}" build "$driver/layout" --lib --release \
    --emit-c-header "$out/layout.h" --out "$out/layout.so"
printf '#include "layout.h"\n' >"$out/check.c"
clang -std=c11 -fsyntax-only "$out/check.c"
clang++ -x c++ -std=c++11 -fsyntax-only "$out/check.c"
if clang -std=c11 -fpack-struct=1 -fsyntax-only "$out/check.c" 2>"$out/packed.log"; then
    echo "unexpected packed ABI acceptance" >&2
    exit 1
fi
grep -Fq 'RegisterBlock.counter offset' "$out/packed.log"
