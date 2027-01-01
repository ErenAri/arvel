#!/usr/bin/env bash
set -euo pipefail
driver=$(cd "$(dirname "$0")" && pwd)
arvel=${ARVEL:-"$driver/../../target/release/arvel"}
mkdir -p "$1"
out=$(realpath "$1")
for mode in tier1 release plain; do
    flags=("--$mode")
    if [[ $mode == plain ]]; then flags=(--release --no-loop-scans); fi
    ARVEL_BUILD_DIR="$out/build-$mode" "$arvel" build "$driver/operators" --lib "${flags[@]}" \
        --out "$out/$mode.so" --emit-c-header "$out/ops.h" --emit-llvm-dir "$out/ir-$mode"
done
if [[ $(uname -m) == x86_64 ]]; then
    grep -q 'call i64 @arvel.mixed.sum' "$out/ir-release/"*.ll
    grep -q 'call float @arvel.ordered.sum' "$out/ir-release/"*.ll
fi
printf '#include "ops.h"\nstatic_assert(sizeof(Packet)==15, "layout");\n' >"$out/test.cpp"
clang++ -std=c++11 -fsyntax-only "$out/test.cpp"
python3 "$driver/check-operators.py" "$out"
mkdir -p "$out/invalid"
cp "$driver/operators/ops.arvel.impl" "$out/invalid/"
for bad in 's/tag: u8/tag: f32/' 's/@packed/@packed(2)/' 's/@packed/@packed @soa/'; do
    sed "$bad" "$driver/operators/ops.arvel.api" >"$out/invalid/ops.arvel.api"
    if ARVEL_BUILD_DIR="$out/bad" "$arvel" build "$out/invalid" --lib --release --out "$out/bad.so" 2>"$out/bad.log"; then
        echo "unexpected packed record acceptance for $bad" >&2
        exit 1
    fi
    grep -Fq '@packed' "$out/bad.log"
done
