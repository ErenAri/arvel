#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
src=bench/oss-suite/zlib
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
input=${1:-crates/arvel-llvm-bridge/src/llvm_ir.rs}
"${ARVEL:-target/release/arvel}" build "$src" --release --target-cpu=x86-64-v3 \
    --lib --crate-type=cdylib --emit-c-header "$work/adler.h" --out "$work/libadler.so"
"${CC:-cc}" -O3 -std=c11 -Wall -Wextra -Werror -I"$work" "$src/check.c" \
    -Wl,--wrap=adler32 -Wl,-Bstatic -lz -Wl,-Bdynamic -L"$work" -ladler \
    -Wl,-rpath,"$work" -o "$work/check"
sha256sum "$input"
"$work/check" "$input"
