// Each hart owns 64 KiB. The first two 16 KiB ranges are private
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
    li a0, 0x2000
    call spin_task
    ecall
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
    li a0, 16384
    add a0, a0, s1
    la a1, __user
    li a2, 12288
    add a2, a2, s1
    call rv_space
    beqz a0, fail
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
    li t3, 8192
    add t0, t0, t3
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
    la s1, __arenas
    slli t0, s0, 16
    add s1, s1, t0
    csrr t0, mcause
    li t1, 13
    beq t0, t1, fault
    li t1, 0x8000000000000007
    bne t0, t1, fail
    mv a0, s1
    call rv_dispatch
    li t0, 2
    beq a0, t0, complete
    bgtu a0, t0, fail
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

complete:
    li t0, 32768
    add t0, s1, t0
    ld t1, 40(t0)
    li t2, 2
    bne t1, t2, fail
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
