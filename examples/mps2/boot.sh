#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-"$here/../../target/mps2"}
mkdir -p "$out"
out=$(realpath "$out")
arvel=${ARVEL:-"$here/../../target/release/arvel"}
export ARVEL_BUILD_DIR="$out/build"
flags=(--release --freestanding=thumbv7m --no-alloc)
"$arvel" build "$here/src" "${flags[@]}" --out "$out/uart.o"
if "$arvel" build "$here/../system-kernel/src" "${flags[@]}" --out "$out/bad.o" 2>"$out/negative.log"; then exit 1; fi
grep -q 'lacks native 64-bit shared atomics' "$out/negative.log"
"${CLANG:-clang}" --target=thumbv7m-none-eabi -mcpu=cortex-m3 -c "$here/reset.S" -o "$out/reset.o"
"${LD_LLD:-ld.lld}" --gc-sections --no-undefined -T "$here/memory.ld" "$out/reset.o" "$out/uart.o" -o "$out/mps2.elf"
readelf -hld "$out/mps2.elf" > "$out/mps2.txt"
grep -Eq 'Class: +ELF32' "$out/mps2.txt"
test -z "$(nm -u "$out/mps2.elf")"
for board in mps2-an385 mps2-an386 mps2-an500; do
    timeout 10 qemu-system-arm -M "$board" -display none -monitor none -serial stdio -nic none \
        -semihosting-config enable=on,target=native -kernel "$out/mps2.elf" </dev/null >"$out/$board.log"
    printf 'ARVEL M3 OK\n' | cmp - "$out/$board.log"
    echo "$board passed"
done
