#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
arvel=${ARVEL:-"$here/../../target/release/arvel"}
mkdir -p "$1"
out=$(realpath "$1")
ARVEL_BUILD_DIR="$out/build" "$arvel" build "$here/../oss-suite/engine-kernels/quantized/arvel" \
    --lib --release --target-cpu=x86-64-v3 --no-alloc --no-block --crate-type=cdylib \
    --emit-c-header "$out/panel.h" --out "$out/libpanel.so"
clang -O2 -Wall -Wextra -Werror -I"$out" "$here/panel.c" -L"$out" -lpanel -lm \
    -Wl,-rpath,'$ORIGIN' -o "$out/panel"
"$out/panel"
