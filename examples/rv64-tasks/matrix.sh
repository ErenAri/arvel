#!/usr/bin/env bash
# Run boot.sh first. Each positive image also has per-hart checks there.
set -euo pipefail
out=${1:-"$(dirname "$0")/../../target/rv64-tasks"}
cd "$out"
read -r generations < generations.txt
[[ $generations =~ ^([1-9]|[12][0-9]|3[0-2])$ ]]
for cpu in rv64 sifive-u54 thead-c906 veyron-v1 max; do
    for thread in single multi; do
        for n in 1 2 4; do
            for r in 1 2; do
                tag=$cpu-$thread-$n-$r
                timeout 15 "${QEMU_RV:-qemu-system-riscv64}" -accel tcg,thread="$thread" \
                    -M virt -cpu "$cpu" -bios none -m 128M -smp "$n" -display none \
                    -monitor none -serial stdio -nic none -no-reboot -kernel "kernel-$n.elf" \
                    -d int -D "$tag.trace" </dev/null >"$tag.log" 2>"$tag.err"
                printf 'ARVEL RV64 CPU=%s USER OK\n' "$n" | cmp - "$tag.log"
                for ((hart=0; hart<n; hart++)); do
                    test "$(grep -Ec "hart:$hart, .*tval:0x0*3000, desc=load_page_fault" "$tag.trace")" -eq "$((generations+1))"
                    test "$(grep -Ec "hart:$hart, .*cause:0*8," "$tag.trace")" -eq "$((7*generations+2))"
                    test "$(grep -Ec "hart:$hart, .*desc=m_timer" "$tag.trace")" -ge "$((4*generations))"
                done
                echo "$tag PASS"
            done
        done
    done
done
