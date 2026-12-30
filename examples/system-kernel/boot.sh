#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-"$here/../../target/system-kernel"}
mkdir -p "$out"
out=$(realpath "$out")
arvel=${ARVEL:-"$here/../../target/release/arvel"}
cc=${CLANG:-clang}
ld=${LD_LLD:-ld.lld}
rv=${QEMU_RV:-qemu-system-riscv64}
arm=${QEMU_ARM:-qemu-system-aarch64}
common=(-machine virt -accel tcg -m 128M -display none -serial stdio -monitor none -nic none -no-reboot)

compile() {
    ARVEL_BUILD_DIR="$out/build-$1-$2" "$arvel" build "${3:-$here/src}" --release --no-alloc \
        --freestanding="$1" --out "$out/$1-$2.o" --emit-llvm-dir "$out/ir"
}
image() {
    local name=$1 heap=$2 tag=$3
    "$ld" -T "$here/memory.ld" --no-relax --gc-sections --no-undefined \
        --defsym=RAM_BASE="$base" --defsym=POOL_BYTES="$heap" --defsym=CPUS="$n" \
        "$out/$name.reset.o" "$out/$arch-$tag.o" "$out/$arch-asm.o" -o "$out/$name.elf"
    nm -u "$out/$name.elf" >"$out/$name.undefined"
    test ! -s "$out/$name.undefined"
    readelf -hld "$out/$name.elf" >"$out/$name.txt"
    grep -Eq "Machine: +$machine" "$out/$name.txt"
    grep -Eq "Entry point address: +$base$" "$out/$name.txt"
    if grep -Eq 'INTERP|DYNAMIC|NEEDED' "$out/$name.txt"; then exit 1; fi
}
boot() {
    local name=$1 cpus=$2 expected=$3 want=$4 rc=0
    timeout 20 "${emulator[@]}" "${common[@]}" -smp "$cpus" \
        -d int -D "$out/$name.trace" -kernel "$out/$name.elf" </dev/null >"$out/$name.log" || rc=$?
    echo "$name (exit $rc) $(cat "$out/$name.log")"
    if [[ "$rc" != "$want" ]] || ! printf '%s\n' "$expected" | cmp - "$out/$name.log"; then
        echo "unexpected $name result" >&2
        exit 1
    fi
}
for arch in riscv64 aarch64; do
    if [[ $arch == riscv64 ]]; then
        flags=(--target=riscv64-unknown-elf -march=rv64imac_zicsr -mabi=lp64 -mcmodel=medany)
        base=0x80000000 machine=RISC-V label=RV64 fail=1
        emulator=("$rv" -bios none)
        suffix=' IRQ=3 SV39 RO-FAULT'
    else
        flags=(--target=aarch64-none-elf)
        base=0x40000000 machine=AArch64 label=ARM64 fail=0
        emulator=("$arm" -cpu cortex-a72)
        suffix=' SLC=4 MMU RO-FAULT SWITCH'
    fi
    # Assembly is a separate trust boundary. Resource contracts must reject it.
    ARVEL_BUILD_DIR="$out/inline-$arch" "$arvel" build "$here/inline" --release \
        --freestanding="$arch" --out "$out/$arch-asm.o"
    if ARVEL_BUILD_DIR="$out/negative" "$arvel" build "$here/inline" --release --no-alloc \
        --freestanding="$arch" --out "$out/bad.o" 2>"$out/asm-contract.txt"; then exit 1; fi
    grep -q 'cannot certify rt_asm_i64' "$out/asm-contract.txt"
    mkdir -p "$out/bad-asm"
    cp "$here/inline/add.arvel.api" "$out/bad-asm/"
    sed 's/~{memory}/~{bad}/' "$here/inline/add.arvel.impl" >"$out/bad-asm/add.arvel.impl"
    if ARVEL_BUILD_DIR="$out/negative" "$arvel" build "$out/bad-asm" --release \
        --freestanding="$arch" --out "$out/bad.o" 2>"$out/asm-constraint.txt"; then exit 1; fi
    grep -q 'unsupported assembly clobber' "$out/asm-constraint.txt"
    sed 's/\$2"/\$3"/' "$here/inline/add.arvel.impl" >"$out/bad-asm/add.arvel.impl"
    if ARVEL_BUILD_DIR="$out/negative" "$arvel" build "$out/bad-asm" --release \
        --freestanding="$arch" --out "$out/bad.o" 2>"$out/asm-operand.txt"; then exit 1; fi
    grep -q 'assembly operand out of range' "$out/asm-operand.txt"
    compile "$arch" initial
    compile "$arch" second
    cmp "$out/$arch-initial.o" "$out/$arch-second.o"
    # An atomic operation can pass an allocation check. Its synchronization
    # cost is not classified for the no-block promise.
    if ARVEL_BUILD_DIR="$out/negative" "$arvel" build "$here/src" --release --no-block \
        --freestanding="$arch" --out "$out/negative.o" 2>"$out/$arch.diagnostic"; then
        echo 'unexpected no-block success' >&2
        exit 1
    fi
    grep -Eq 'cannot certify rt_shared_(add|read)64' "$out/$arch.diagnostic"
    for n in 1 2 4; do
        name=$arch-$n
        "$cc" "${flags[@]}" -DHARTS="$n" -c "$here/$arch.S" -o "$out/$name.reset.o"
        image "$name" 69632 initial
        cp "$out/$name.reset.o" "$out/rebuild.reset.o"
        image rebuild 69632 second
        cmp "$out/$name.elf" "$out/rebuild.elf"
        boot "$name" "$n" "ARVEL $label PAGES=16 CPU=$n$suffix OK" 0
        if [[ $arch == riscv64 ]]; then
            test "$(grep -c 'desc=m_timer' "$out/$name.trace")" -ge 3
            test "$(grep -Ec 'cause:0*f,.*tval:0x0*40000000,' "$out/$name.trace")" -eq 1
        else
            test "$(grep -Fc '[IRQ] on CPU 0' "$out/$name.trace")" -ge 4
            test "$(grep -Fc '[Data Abort]' "$out/$name.trace")" -eq 1
            grep -Fq 'FAR 0x80000000' "$out/$name.trace"
        fi
    done
    cp "$out/$name.reset.o" "$out/$arch-small.reset.o"
    image "$arch-small" 65536 initial
    boot "$arch-small" "$n" "ARVEL $label FAIL" "$fail"
    if [[ $arch == riscv64 ]]; then
        # Change just the read-only leaf to writable. The guest must detect
        # that the store succeeded, and QEMU must not log the expected fault.
        mkdir -p "$out/writable"
        cp "$here/src/system.arvel.api" "$out/writable/"
        sed 's/(data >> 2) | 67)/(data >> 2) | 199)/' "$here/src/system.arvel.impl" \
            >"$out/writable/system.arvel.impl"
        compile "$arch" writable "$out/writable"
        cp "$out/$name.reset.o" "$out/writable.reset.o"
        image writable 69632 writable
        boot writable "$n" 'ARVEL RV64 FAIL' 1
        if grep -Eq 'cause:0*f,' "$out/writable.trace"; then exit 1; fi
    else
        # Remove the RO permission, then separately stop task progress.
        for variant in arm-write stalled; do
            mkdir -p "$out/$variant"
            cp "$here/src/system.arvel.api" "$out/$variant/"
            pattern='s/data | 1927/data | 1799/'
            if [[ $variant == stalled ]]; then pattern='/fn spin_task/,/^}/s/ticks = ticks +% 1/ticks = ticks +% 0/'; fi
            sed "$pattern" "$here/src/system.arvel.impl" >"$out/$variant/system.arvel.impl"
            compile "$arch" "$variant" "$out/$variant"
            cp "$out/$name.reset.o" "$out/$variant.reset.o"
            image "$variant" 69632 "$variant"
            boot "$variant" "$n" 'ARVEL ARM64 FAIL' 0
        done
        if grep -Fq '[Data Abort]' "$out/arm-write.trace"; then exit 1; fi
        test "$(grep -Fc '[IRQ] on CPU 0' "$out/stalled.trace")" -eq 8
    fi
done
