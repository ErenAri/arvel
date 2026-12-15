#!/bin/sh
# ARVEL Stage 1 `arvel-asm` Unit Test Suite (12 tests)
# Usage: sh bootstrap/tests/asm_tests.sh <path-to-arvel-asm> <tmp-dir>
set -eu

ASM="$1"
TMP="${2:-/tmp/arvel_asm_tests}"
mkdir -p "$TMP"
PASS=0
FAIL=0

run_asm_test() {
    NAME="$1"
    EXP_EXIT="$2"
    EXP_OUT="$3"
    SRC="$TMP/${NAME}.asm"
    BIN="$TMP/${NAME}.bin"
    cat > "$SRC"
    if ! "$ASM" < "$SRC" > "$BIN"; then
        echo "  [FAIL] $NAME (arvel-asm failed to assemble)"
        FAIL=$((FAIL + 1))
        return
    fi
    chmod +x "$BIN"
    set +e
    OUT=$("$BIN")
    EC=$?
    set -e
    if [ "$EC" -eq "$EXP_EXIT" ] && [ "$OUT" = "$EXP_OUT" ]; then
        echo "  [PASS] $NAME (exit=$EC, out='$OUT')"
        PASS=$((PASS + 1))
    else
        echo "  [FAIL] $NAME (got exit=$EC out='$OUT', expected exit=$EXP_EXIT out='$EXP_OUT')"
        FAIL=$((FAIL + 1))
    fi
}

echo "=== Running Stage 1 arvel-asm Unit Test Suite (12 tests) ==="

run_asm_test 01_hello_world 0 "Hello, ARVEL!" << 'EOF'
# Test 01: Hello World syscall + forward lea + .ascii
movi rax, 1
movi rdi, 1
lea rsi, msg
movi rdx, 14
syscall
movi rax, 60
movi rdi, 0
syscall
:msg
.ascii "Hello, ARVEL!\n"
EOF

run_asm_test 02_exit_code_42 42 "" << 'EOF'
movi rax, 60
movi rdi, 42
syscall
EOF

run_asm_test 03_loop_sum_1_to_10 55 "" << 'EOF'
movi rcx, 1
movi rdi, 0
:loop
cmpi rcx, 10
jg done
add rdi, rcx
addi rcx, 1
jmp loop
:done
movi rax, 60
syscall
EOF

run_asm_test 04_recursive_fib_10 55 "" << 'EOF'
movi rdi, 10
call fib
mov rdi, rax
movi rax, 60
syscall

:fib
cmpi rdi, 2
jge fib_rec
mov rax, rdi
ret
:fib_rec
push rbx
push rdi
subi rdi, 1
call fib
mov rbx, rax
pop rdi
push rbx
subi rdi, 2
call fib
pop rbx
add rax, rbx
pop rbx
ret
EOF

run_asm_test 05_forward_backward_jumps 77 "" << 'EOF'
movi rax, 5
movi rbx, 10
cmp rax, rbx
jl step1
jmp bad
:step2
cmp rbx, rax
jg ok
jmp bad
:step1
cmp rax, rax
je step2
:bad
movi rax, 60
movi rdi, 1
syscall
:ok
movi rax, 60
movi rdi, 77
syscall
EOF

run_asm_test 06_alu_mul_div_mod 16 "" << 'EOF'
# (-100 / 7) = -14, rem = -2; (-14) + (-2) = -16; neg(-16) = 16
movi rax, -100
movi rbx, 7
cqo
idiv rbx
add rax, rdx
neg rax
mov rdi, rax
movi rax, 60
syscall
EOF

run_asm_test 07_bitwise_and_shifts 42 "" << 'EOF'
# ((5 << 3) | 2) = 42
movi rax, 5
shli rax, 3
movi rbx, 2
or rax, rbx
mov rdi, rax
movi rax, 60
syscall
EOF

run_asm_test 08_memory_ld_st_all_widths 63 "" << 'EOF'
# Test st64/ld64, st32/ld32, st16/ld16, st8/ld8 on [rbp-disp] & [rsp+disp] (SIB!)
push rbp
mov rbp, rsp
subi rsp, 64
movi rax, 30
st64 [rbp-8], rax
movi rax, 20
st32 [rsp+16], rax
movi rax, 10
st16 [rbp-16], rax
movi rax, 3
st8 [rsp+0], rax
ld64 r8, [rbp-8]
ld32 r9, [rsp+16]
ld16 r10, [rbp-16]
ld8 r11, [rsp+0]
add r8, r9
add r8, r10
add r8, r11
mov rdi, r8
movi rax, 60
syscall
EOF

run_asm_test 09_setcc_all_conditions 6 "" << 'EOF'
movi r12, 0
movi rax, 5
movi rbx, 5
cmp rax, rbx
sete rcx
add r12, rcx
movi rbx, 6
cmp rax, rbx
setne rcx
add r12, rcx
cmp rax, rbx
setl rcx
add r12, rcx
cmp rax, rbx
setle rcx
add r12, rcx
cmp rbx, rax
setg rcx
add r12, rcx
cmp rbx, rax
setge rcx
add r12, rcx
mov rdi, r12
movi rax, 60
syscall
EOF

run_asm_test 10_overflow_flag_jo 101 "" << 'EOF'
movi rax, 0x7fffffffffffffff
addi rax, 1
jo trapped
movi rax, 60
movi rdi, 0
syscall
:trapped
movi rax, 60
movi rdi, 101
syscall
EOF

run_asm_test 11_data_directives 99 "" << 'EOF'
lea rbx, dat
ld64 rax, [rbx+0]
ld8 rcx, [rbx+8]
add rax, rcx
mov rdi, rax
movi rax, 60
syscall
:dat
.quad 90
.byte 9
.zero 7
EOF

run_asm_test 12_indirect_callr 88 "" << 'EOF'
lea rbx, helper
callr rbx
mov rdi, rax
movi rax, 60
syscall
:helper
movi rax, 88
ret
EOF

echo "=== arvel-asm Unit Tests: $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]
