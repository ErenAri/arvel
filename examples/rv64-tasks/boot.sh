#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-"$here/../../target/rv64-tasks"}
generations=${GENERATIONS:-3}
[[ $generations =~ ^([1-9]|[12][0-9]|3[0-2])$ ]] || { echo "GENERATIONS must be 1..32" >&2; exit 2; }
mkdir -p "$out/negative"
out=$(realpath "$out")
arvel=${ARVEL:-"$here/../../target/release/arvel"}
src="$here/../system-kernel/src"
cp "$src/system.arvel.api" "$out/negative/"
sed 's/(peer >> 2) | 67/(peer >> 2) | 83/' "$src/system.arvel.impl" >"$out/negative/system.arvel.impl"
for variant in kernel negative; do
    if [[ $variant == negative ]]; then src="$out/negative"; fi
    ARVEL_BUILD_DIR="$out/obj-$variant" "$arvel" build "$src" --release --no-alloc --freestanding=riscv64 --out "$out/$variant.o"
done
for n in 1 2 4; do
    "${CLANG:-clang}" --target=riscv64-unknown-elf -march=rv64imac_zicsr -mabi=lp64 \
        -mcmodel=medany -DHARTS="$n" -DGENERATIONS="$generations" -c "$here/entry.S" -o "$out/entry.o"
    for variant in kernel negative; do
        file="$out/$variant-$n"
        "${LD_LLD:-ld.lld}" -T "$here/memory.ld" --no-relax --gc-sections --no-undefined \
            "$out/entry.o" "$out/$variant.o" -o "$file.elf"
        test -z "$(nm -u "$file.elf")"
        rc=0
        timeout 15 "${QEMU_RV:-qemu-system-riscv64}" -M virt -accel tcg -bios none -cpu rv64 -m 64M -smp "$n" \
            -display none -monitor none -serial stdio -nic none -no-reboot -d int -D "$file.trace" \
            -kernel "$file.elf" </dev/null >"$file.log" || rc=$?
        if [[ $variant == kernel ]]; then
            test "$rc" = 0
            printf 'ARVEL RV64 CPU=%s USER OK\n' "$n" | cmp - "$file.log"
            for ((hart=0; hart<n; hart++)); do
                test "$(grep -Ec "hart:$hart, .*tval:0x0*3000, desc=load_page_fault" "$file.trace")" -eq "$((generations+1))"
                test "$(grep -Ec "hart:$hart, .*desc=m_timer" "$file.trace")" -ge "$((4*generations))"
                test "$(grep -Ec "hart:$hart, .*cause:0*8," "$file.trace")" -eq "$((7*generations+2))"
            done
        else
            test "$rc" = 1
            grep -Eq 'cause:0*8,.*epc:0x0*1008,' "$file.trace"
            if grep -q 'load_page_fault' "$file.trace"; then exit 1; fi
        fi
        echo "RV64 $variant harts=$n passed"
    done
done
printf "%s\n" "$generations" >"$out/generations.txt"
