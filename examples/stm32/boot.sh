#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-"$here/../../target/stm32"}
mkdir -p "$out"
out=$(realpath "$out")
arvel=${ARVEL:-"$here/../../target/release/arvel"}
ARVEL_BUILD_DIR="$out/build" "$arvel" build "$here/src" --release --freestanding=thumbv7m --no-alloc --out "$out/uart.o"
for family in f1 f2f4; do
    addr=0x40013800
    boards=(stm32vldiscovery)
    if [[ $family == f2f4 ]]; then
        addr=0x40011000
        boards=(netduino2 netduinoplus2 olimex-stm32-h405)
    fi
    "${CLANG:-clang}" --target=thumbv7m-none-eabi -mcpu=cortex-m3 -DUSART1="$addr" -c "$here/reset.S" -o "$out/reset.o"
    "${LD_LLD:-ld.lld}" --gc-sections --no-undefined -T "$here/memory.ld" "$out/reset.o" "$out/uart.o" -o "$out/$family.elf"
    test -z "$(nm -u "$out/$family.elf")"
    for board in "${boards[@]}"; do
        timeout 10 qemu-system-arm -M "$board" -display none -monitor none -serial stdio -nic none \
            -semihosting-config enable=on,target=native -kernel "$out/$family.elf" </dev/null >"$out/$board.log"
        printf 'ARVEL OK\n' | cmp - "$out/$board.log"
        echo "$board passed"
    done
done
