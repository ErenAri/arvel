#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
arvel=${ARVEL:-"$here/../../target/release/arvel"}
out=${1:-"$here/../../target/rv64-kernel"}
cc=${CLANG:-clang}
ld=${LD_LLD:-ld.lld}
qemu=${QEMU:-qemu-system-riscv64}
export LC_ALL=C
mkdir -p "$out"
out=$(realpath "$out")
export ARVEL_BUILD_DIR="$out/obj"

compile() {
    "$arvel" build "$here/src" --release --freestanding=riscv64 \
        --no-alloc --no-block --emit-llvm-dir "$out/ir" --out "$1"
}
link() {
    "$ld" -m elf64lriscv --gc-sections --no-relax --no-undefined \
        --defsym="HEAP_BYTES=$1" -T "$here/virt.ld" \
        "$out/reset.o" "$2" -o "$3"
}
boot() {
    local status=0
    timeout 15 "$qemu" -machine virt -accel tcg -m 128M -smp 1 -bios none \
        -display none -monitor none -serial stdio -nic none -no-reboot \
        -kernel "$out/$1.elf" >"$out/$1.log" || status=$?
    cat "$out/$1.log"
    if [[ $status != "$2" ]] || ! printf '%s\n' "$3" | cmp - "$out/$1.log"; then
        echo "unexpected $1 boot result (QEMU status $status)" >&2
        exit 1
    fi
}

compile "$out/kernel.o"
"$cc" --target=riscv64-unknown-elf -march=rv64imac -mabi=lp64 -mcmodel=medany \
    -c "$here/reset.S" -o "$out/reset.o"
link 4096 "$out/kernel.o" "$out/kernel.elf"
nm -u "$out/kernel.elf" >"$out/undefined.txt"
test ! -s "$out/undefined.txt"
readelf -h -l -d "$out/kernel.elf" >"$out/elf.txt"
grep -Eq 'Machine: +RISC-V' "$out/elf.txt"
grep -Eq 'Entry point address: +0x80000000$' "$out/elf.txt"
if grep -Eq 'INTERP|DYNAMIC|NEEDED' "$out/elf.txt"; then
    echo "unexpected dynamic dependency" >&2
    exit 1
fi
nm --defined-only "$out/kernel.elf" >"$out/symbols.txt"
grep -q ' T kernel_main$' "$out/symbols.txt"
grep -q 'load volatile i8' "$out/ir/freestanding.rv64.ll"
grep -q 'store volatile i32' "$out/ir/freestanding.rv64.ll"

# Recompile in a different directory. Do not reuse the first object's bytes.
export ARVEL_BUILD_DIR="$out/rebuild"
compile "$out/rebuilt.o"
link 4096 "$out/rebuilt.o" "$out/rebuilt.elf"
cmp "$out/kernel.elf" "$out/rebuilt.elf"
sha256sum "$out/kernel.elf"
boot kernel 0 'ARVEL RV64 BOOT OK'
link 16 "$out/kernel.o" "$out/small-heap.elf"
boot small-heap 1 'ARVEL RV64 BOOT F'

# Verify source effects survive cross compilation. A host-only stack
# promise must never silently transfer to a different ABI.
mkdir -p "$out/reject"
reject() {
    printf 'api module bare::probe;\n%s pub fn probe(let n: i64) -> i64;\n' "$1" >"$out/reject/probe.arvel.api"
    printf 'impl module bare::probe;\nfn probe(let n: i64) -> i64 { return %s; }\n' "$2" >"$out/reject/probe.arvel.impl"
    if "$arvel" build "$out/reject" --release --freestanding=riscv64 --out "$out/rejected.o" 2>"$out/diagnostic"; then
        echo "unexpected success for $1" >&2
        exit 1
    fi
    grep -Fq "$3" "$out/diagnostic" || { cat "$out/diagnostic" >&2; exit 1; }
}
reject '@no_alloc' 'pal_alloc(let n)' 'cannot certify pal_alloc'
reject '@max_stack(256)' 'n' 'machine contracts require native Linux x86-64 objects'
echo 'PASS: identical rebuild, static RV64 ELF, normal boot and expected small-heap failure'
