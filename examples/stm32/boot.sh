#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-"$here/../../target/stm32"}
mkdir -p "$out"
out=$(realpath "$out")
arvel=${ARVEL:-"$here/../../target/release/arvel"}
ARVEL_BUILD_DIR="$out/build" "$arvel" build "$here/src" --release --freestanding=thumbv7m --no-alloc --out "$out/uart.o"
# Check the function-level contract without the whole-build --no-alloc flag.
mkdir -p "$out/allocating"
cp "$here/src/uart.arvel.api" "$out/allocating/"
sed '/^fn systick()/a\    pal_alloc(let 16);' "$here/src/uart.arvel.impl" > "$out/allocating/uart.arvel.impl"
if ARVEL_BUILD_DIR="$out/allocating-build" "$arvel" build "$out/allocating" --release \
    --freestanding=thumbv7m --out "$out/allocating.o" 2>"$out/allocating.log"; then
    echo "Unexpected success for allocating handler" >&2
    exit 1
fi
grep -Eq '@no_alloc: .*::systick .*pal_alloc' "$out/allocating.log"
mkdir -p "$out/disabled"
cp "$here/src/uart.arvel.api" "$out/disabled/"
# Negative control leaves the counter running with TICKINT disabled.
sed 's/let timer, let 7);/let timer, let 5);/' "$here/src/uart.arvel.impl" > "$out/disabled/uart.arvel.impl"
ARVEL_BUILD_DIR="$out/disabled-build" "$arvel" build "$out/disabled" --release --freestanding=thumbv7m --no-alloc --out "$out/disabled.o"
for family in f1 f2f4; do
    addr=0x40013800
    boards=(stm32vldiscovery)
    if [[ $family == f2f4 ]]; then
        addr=0x40011000
        boards=(netduino2 netduinoplus2 olimex-stm32-h405)
    fi
    "${CLANG:-clang}" --target=thumbv7m-none-eabi -mcpu=cortex-m3 -DUSART1="$addr" -c "$here/reset.S" -o "$out/reset.o"
    for variant in uart disabled; do
        file="$out/$family"
        if [[ $variant == disabled ]]; then file="$out/disabled/$family"; fi
        "${LD_LLD:-ld.lld}" --gc-sections --no-undefined -T "$here/memory.ld" "$out/reset.o" "$out/$variant.o" -o "$file.elf"
        test -z "$(nm -u "$file.elf")"
        for board in "${boards[@]}"; do
            log="$(dirname "$file")/$board"
            rc=0
            timeout 10 qemu-system-arm -M "$board" -display none -monitor none -serial stdio -nic none \
                -d int -D "$log.trace" -semihosting-config enable=on,target=native \
                -kernel "$file.elf" </dev/null >"$log.log" || rc=$?
            if [[ $variant == uart ]]; then
                test "$rc" = 0
                printf 'ARVEL OK\n' | cmp - "$log.log"
                test "$(grep -c 'taking pending .*exception 15$' "$log.trace")" -eq 4
                test "$(grep -c 'previous exception 15$' "$log.trace")" -eq 4
            else
                test "$rc" = 1
                test ! -s "$log.log"
                if grep -q 'exception 15$' "$log.trace"; then exit 1; fi
            fi
            echo "$board $variant passed"
        done
    done
done

ARVEL_BUILD_DIR="$out/tasks-build" "$arvel" build "$here/tasks" --release --freestanding=thumbv7m --no-alloc --out "$out/tasks.o"
for variant in scheduler stalled cross-read cross-write kernel-read kernel-write; do
    flags=()
    slices=8
    expected=0
    if [[ $variant == stalled ]]; then flags=(-DSTALL); slices=2; expected=1; fi
    case "$variant" in
        cross-*) flags=(-DFAULT_ADDRESS=0x20000400); slices=1 ;;
        kernel-*) flags=(-DFAULT_ADDRESS=0x20000018); slices=1 ;;
    esac
    if [[ $variant == *-write ]]; then flags+=(-DFAULT_WRITE); fi
    "${CLANG:-clang}" --target=thumbv7m-none-eabi -mcpu=cortex-m3 "${flags[@]}" -c "$here/scheduler.S" -o "$out/$variant.o"
    "${LD_LLD:-ld.lld}" --gc-sections --no-undefined -T "$here/memory.ld" "$out/$variant.o" "$out/tasks.o" -o "$out/$variant.elf"
    test -z "$(nm -u "$out/$variant.elf")"
    for board in stm32vldiscovery netduino2 netduinoplus2 olimex-stm32-h405; do
        log="$out/$board-$variant"
        rc=0
        timeout 10 qemu-system-arm -icount shift=3,sleep=off -M "$board" -display none -monitor none -serial stdio -nic none \
            -d int -D "$log.trace" -semihosting-config enable=on,target=native \
            -kernel "$out/$variant.elf" </dev/null >"$log.log" || rc=$?
        test "$rc" = "$expected"
        test "$(grep -c 'taking pending .*exception 15$' "$log.trace")" -eq "$slices"
        test "$(grep -c 'taking pending .*exception 14$' "$log.trace")" -eq "$slices"
        returns=$((slices - 1))
        if [[ $slices == 1 ]]; then
            returns=1
            test "$(grep -c 'taking pending .*exception 4$' "$log.trace")" -eq 1
        fi
        test "$(grep -c 'magic PC fffffffd previous exception 14$' "$log.trace")" -eq "$returns"
        echo "$board $variant passed"
    done
done
