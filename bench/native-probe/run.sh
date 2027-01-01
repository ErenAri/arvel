#!/usr/bin/env bash
set -euo pipefail
out=$(mkdir "$1" && realpath "$1")
driver=bench/native-probe
export LC_ALL=C
# Keep the backend selected by detect_clang and the C reference identical.
if command -v clang-22 >/dev/null; then echo "Use a Clang 18 toolchain for this probe" >&2; exit 1; fi
test "$(gcc-13 -dumpfullversion)" = 13.3.0
test "$(g++-13 -dumpfullversion)" = 13.3.0
clang --version | grep -F "clang version 18.1.3"
test "$(python3 -m ziglang version)" = 0.14.1
test "$(rustc -V | cut -d' ' -f2)" = "${PROBE_RUST:-1.101.0}"

{ uname -m; lscpu | grep -E 'Model name|Vendor ID|Architecture|CPU family'; clang --version; gcc-13 --version; rustc -Vv; python3 -m ziglang version; git rev-parse HEAD; } | tee "$out/host.txt"
export ARVEL_BUILD_DIR="$out/objects"
for tier in tier1 release; do
  "${ARVEL:-target/release/arvel}" build examples/byte-scans --lib "--$tier" --no-alloc --no-block --out "$out/$tier.so"
done
gcc-13 -O3 -shared -fPIC "$driver/sum.c" -o "$out/GCC.so"
clang -O3 -shared -fPIC "$driver/sum.c" -o "$out/Clang.so"
g++-13 -O3 -shared -fPIC "$driver/sum.c" -o "$out/Cpp.so"
rustc -Copt-level=3 -Clto=off --crate-type=cdylib "$driver/sum.rs" -o "$out/Rust.so"
python3 -m ziglang build-lib -dynamic -O ReleaseFast -mcpu baseline "$driver/sum.zig" -femit-bin="$out/Zig.so"

# Compare with the same compiler's generic loop and check each tail at
# an inaccessible page boundary. Use separate objects for the control.
ARVEL_BUILD_DIR="$out/plain" "${ARVEL:-target/release/arvel}" build examples/byte-scans \
    --lib --release --no-loop-scans --out "$out/plain.so"
clang -O2 -fPIC -shared "$driver/pmu.c" -o "$out/pmu.so"
# Verify that a wrong result fails the exact same comparison as production.
mkdir "$out/negative"
for name in tier1 plain GCC Clang Cpp Rust Zig; do
    ln -s "../$name.so" "$out/negative/$name.so"
done
printf 'long sum_i32(const void *p, long n) { return n == 0; }\n' |
    clang -x c -fPIC -shared - -o "$out/negative/release.so"
if python3 "$driver/measure.py" "$out/negative" 2>"$out/negative.log"; then
    echo "incorrect reduction escaped verification" >&2
    exit 1
fi
grep -Fq "ValueError: ('release', 0)" "$out/negative.log"
python3 "$driver/measure.py" "$out"
python3 -B "$driver/gate.py" "$out"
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
