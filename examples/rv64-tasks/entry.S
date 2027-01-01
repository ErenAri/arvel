// Each hart starts with 64 KiB. The first two 16 KiB ranges are private
// address spaces, followed by scheduler state and machine stacks.
.section .reset,"ax",@progbits
.globl _start
_start:
    j boot

.section .user.entry,"ax",@progbits
.option push
.option norvc
.globl user, probe, resume
user:
    li t0, 0x3000
probe:
    ld t1, 0(t0)
    // A successful load is a failure. The handler skips this ecall.
    ecall
resume:
    bnez a1, run
    li a7, 99
    jal ra, gate
    bnez a0, bad
    li a7, 1
    jal ra, gate
    li t0, 1
    bne a0, t0, bad
    jal ra, gate
    bnez a0, bad
    li a7, 2
    jal ra, gate
run:
    li a0, 0x2000
    call spin_task
bad:
    ecall
// The scheduler returns the parent here after the child retires.
collect:
    // s3 is the generation just retired. Check status and reject a stale reap.
    li a7, 5
    mv a6, s3
    jal ra, gate
    li t0, 3
    bne a0, t0, bad
    li a7, 3
    addi a6, s3, -1
    jal ra, gate
    bnez a0, bad
    mv a6, s3
    jal ra, gate
    bne a0, s3, bad
    jal ra, gate
    bnez a0, bad
    li t0, GENERATIONS
    beq s3, t0, finish
    li a7, 1
    jal ra, gate
    addi a6, s3, 1
    bne a0, a6, bad
    li a7, 5
    jal ra, gate
    li t0, 1
    bne a0, t0, bad
    li a7, 2
    jal ra, gate
    j run
finish:
    li a7, 4
    jal ra, gate
    j bad
gate:
    ecall
    ret
.option pop

.section .text.boot,"ax",@progbits
boot:
    csrr s0, mhartid
    li t0, HARTS
    bgeu s0, t0, park
    la s1, __arenas
    slli t0, s0, 16
    add s1, s1, t0
    li t0, 65536
    add sp, s1, t0
    la t0, trap
    csrw mtvec, t0
    mv a0, s1
    la a1, __user
    li a2, 28672
    add a2, a2, s1
    call rv_space
    beqz a0, fail
    la t0, __shared
    slli t1, s0, 3
    add t0, t0, t1
    sd s1, 72(t0)
    li t0, -1
    csrw pmpaddr0, t0
    li t0, 15
    csrw pmpcfg0, t0
    li t0, 40960
    add t0, t0, s1
    li t1, 0x1000
    li t2, 0x3000
    sd t1, 0(t0)
    sd t2, 16(t0)
    li a0, 0
    j choose

.balign 4
trap:
    csrrw sp, mscratch, sp
    sd x1, 8(sp)
    sd x3, 24(sp)
    sd x4, 32(sp)
    sd x5, 40(sp)
    sd x6, 48(sp)
    sd x7, 56(sp)
    sd x8, 64(sp)
    sd x9, 72(sp)
    sd x10, 80(sp)
    sd x11, 88(sp)
    sd x12, 96(sp)
    sd x13, 104(sp)
    sd x14, 112(sp)
    sd x15, 120(sp)
    sd x16, 128(sp)
    sd x17, 136(sp)
    sd x18, 144(sp)
    sd x19, 152(sp)
    sd x20, 160(sp)
    sd x21, 168(sp)
    sd x22, 176(sp)
    sd x23, 184(sp)
    sd x24, 192(sp)
    sd x25, 200(sp)
    sd x26, 208(sp)
    sd x27, 216(sp)
    sd x28, 224(sp)
    sd x29, 232(sp)
    sd x30, 240(sp)
    sd x31, 248(sp)
    csrr t0, mscratch
    sd t0, 16(sp)
    csrr t0, mepc
    sd t0, 0(sp)
    csrw mie, zero
    csrr s0, mhartid
    la s2, __shared
    slli t0, s0, 3
    add s2, s2, t0
    ld s1, 72(s2)
    csrr t0, mcause
    li t1, 8
    beq t0, t1, syscall
    li t1, 13
    beq t0, t1, fault
    li t1, 0x8000000000000007
    bne t0, t1, fail
    mv a0, s1
    call rv_dispatch
    li t0, 2
    beq a0, t0, retire
    bgtu a0, t0, fail
    li t0, 32768
    add t0, s1, t0
    ld t1, 32(t0)
    li t2, 2
    bne t1, t2, choose
    ld t1, 48(t0)
    beq t1, t2, choose
    sd t2, 48(t0)
    // Never touch the outgoing frame or its stack after publication.
    li sp, 65536
    add sp, s1, sp
    la a0, __shared
    addi a0, a0, 64
    mv a1, s0
    li a2, HARTS
    call rv_rotate
    li t0, HARTS
    bgeu a0, t0, fail
    la s1, __arenas
    slli t0, a0, 16
    add s1, s1, t0
    sd s1, 72(s2)
    li a0, 0
choose:
    slli t0, a0, 14
    add t0, s1, t0
    srli t0, t0, 12
    li t1, 8
    slli t1, t1, 60
    or t0, t0, t1
    csrw satp, t0
    sfence.vma
    li t0, 40960
    add sp, s1, t0
    slli t0, a0, 13
    add sp, sp, t0
    ld t0, 0(sp)
    li t1, 0x1000
    beq t0, t1, restore
    j arm
fault:
    csrr t0, mtval
    li t1, 0x3000
    bne t0, t1, fail
    ld t0, 0(sp)
    # The linker asserts the virtual offsets below.
    li t1, 0x1004
    bne t0, t1, fail
    li t0, 0x100c
    sd t0, 0(sp)
    li t0, 32768
    add t0, s1, t0
    ld t1, 40(t0)
    addi t1, t1, 1
    sd t1, 40(t0)
    ld t0, 88(sp)
    beqz t0, restore
    j arm
syscall:
    la t0, gate
    la t1, __user
    sub t0, t0, t1
    li t1, 4096
    add t0, t0, t1
    ld t1, 0(sp)
    bne t0, t1, fail
    li t1, 40960
    add t1, t1, s1
    bne sp, t1, fail
    addi t0, t0, 4
    sd t0, 0(sp)
    ld a2, 136(sp)
    li t0, 2
    beq a2, t0, start_timer
    li t0, 4
    beq a2, t0, complete
    ld a3, 128(sp)
    mv a0, s1
    la a1, __user
    call rv_syscall
    sd a0, 80(sp)
    j restore
start_timer:
    li t0, 32768
    add t0, s1, t0
    ld t1, 48(t0)
    li t2, 1
    bne t1, t2, fail
    ld t1, 64(t0)
    li t2, 1
    beq t1, t2, arm
    li t2, 2
    sd t2, 48(t0)
arm:
    mv a0, s0
    call rv_alarm
    li t0, 128
    csrw mie, t0
restore:
    ld t0, 0(sp)
    csrw mepc, t0
    li t0, 0x80
    csrw mstatus, t0
    csrw mscratch, sp
    ld x1, 8(sp)
    ld x3, 24(sp)
    ld x4, 32(sp)
    ld x5, 40(sp)
    ld x6, 48(sp)
    ld x7, 56(sp)
    ld x8, 64(sp)
    ld x9, 72(sp)
    ld x10, 80(sp)
    ld x11, 88(sp)
    ld x12, 96(sp)
    ld x13, 104(sp)
    ld x14, 112(sp)
    ld x15, 120(sp)
    ld x16, 128(sp)
    ld x17, 136(sp)
    ld x18, 144(sp)
    ld x19, 152(sp)
    ld x20, 160(sp)
    ld x21, 168(sp)
    ld x22, 176(sp)
    ld x23, 184(sp)
    ld x24, 192(sp)
    ld x25, 200(sp)
    ld x26, 208(sp)
    ld x27, 216(sp)
    ld x28, 224(sp)
    ld x29, 232(sp)
    ld x30, 240(sp)
    ld x31, 248(sp)
    ld sp, 16(sp)
    mret

retire:
    li t0, 32768
    add t0, s1, t0
    ld t1, 48(t0)
    li t2, 2
    bne t1, t2, fail
    li t1, 3
    sd t1, 48(t0)
    ld s3, 64(t0)
    li t1, 40960
    add sp, s1, t1
    sd s3, 152(sp)
    li t1, 0x3000
    sd t1, 16(sp)
    la t1, collect
    la t2, __user
    sub t1, t1, t2
    li t2, 4096
    add t1, t1, t2
    sd t1, 0(sp)
    // Restore the parent mapping before touching the retired child.
    srli t0, s1, 12
    li t1, 8
    slli t1, t1, 60
    or t0, t0, t1
    csrw satp, t0
    sfence.vma
    j restore
complete:
    li t0, 32768
    add t0, s1, t0
    ld t1, 40(t0)
    li t2, GENERATIONS+1
    bne t1, t2, fail
    ld t1, 48(t0)
    bnez t1, fail
    ld t1, 64(t0)
    li t2, GENERATIONS
    bne t1, t2, fail
    // Inspect all reclaimed words, including the saved register frame.
    li t1, 16384
    add t1, t1, s1
check_pages:
    ld t2, 0(t1)
    bnez t2, fail
    addi t1, t1, 8
    bltu t1, t0, check_pages
    li t1, 49152
    add t1, t1, s1
    addi t0, t1, 256
check_frame:
    ld t2, 0(t1)
    bnez t2, fail
    addi t1, t1, 8
    bltu t1, t0, check_frame
    la t0, __arenas
    sub t0, s1, t0
    srli t0, t0, 16
    addi t1, s0, 1
    andi t1, t1, HARTS-1
    bne t0, t1, fail
    la a0, __shared
    mv a1, s0
    call worker
    bnez s0, park
    la a0, __shared
    li a1, HARTS
    call check_workers
    beqz a0, fail
    li a0, HARTS
    call rv_result
    li t1, 0x5555
    j exit
fail:
    li t1, 0x13333
exit:
    li t0, 0x100000
    sw t1, 0(t0)
park:
    wfi
    j park
