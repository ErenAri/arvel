.section .data
.balign 8
ready: .dword 0
.section .text.boot,"ax",@progbits
.globl _start
_start:
    csrr s0, mhartid
    li t0, 4
    bgeu s0, t0, .Lpark
    la sp, __stacks
    addi t0, s0, 1
    slli t0, t0, 14
    add sp, sp, t0
    la t2, ready
    bnez s0, .Lwait
    la t0, __zero
    la t1, __zero_end
.Lclear:
    sd zero, 0(t0)
    addi t0, t0, 8
    bltu t0, t1, .Lclear
    fence rw, w
    li t0, 1
    sd t0, 0(t2)
.Lwait:
    ld t0, 0(t2)
    beqz t0, .Lwait
    fence r, rw
    la a0, __shared
    mv a1, s0
    call worker
    bnez s0, .Lpark
    la a0, __shared
    li a1, HARTS
    call check_workers
    beqz a0, .Lfail
    li a0, 40
    li a1, 2
    call add_registers
    li t0, 42
    bne a0, t0, .Lfail
    la a0, __pool
    la a1, __pool_end
    li a2, 1
    call prepare_memory
    beqz a0, .Lfail
    mv s1, a0

    # Interrupts are enabled only in this idle loop. The trap may clobber
    # caller-saved registers. No interrupted Arvel frame is live.
    la t0, .Ltrap
    csrw mtvec, t0
    la a0, __timer
    call timer_tick
    li t0, 128
    csrw mie, t0
    csrsi mstatus, 8
.Lidle:
    wfi
    j .Lidle
.Ltimed:
    csrci mstatus, 8
    # Give supervisor mode PMP access to physical RAM. Sv39 narrows it.
    li t0, -1
    csrw pmpaddr0, t0
    li t0, 15
    csrw pmpcfg0, t0
    srli t0, s1, 12
    li t1, 8
    slli t1, t1, 60
    or t0, t0, t1
    sfence.vma
    csrw satp, t0
    sfence.vma
    csrr t1, satp
    bne t0, t1, .Lfail
    li t0, 0x1800
    csrc mstatus, t0
    li t0, 0x800
    csrs mstatus, t0
    la t0, .Lsupervisor
    csrw mepc, t0
    li s2, 0
    mret
.Lsupervisor:
    la t0, __pool
    ld a0, 8(t0)
    call check_alias
    beqz a0, .Ldone
    li t0, 0x40000000
.Lreadonly:
    sd zero, 0(t0)
.Lresume:
    ld t1, 0(t0)
    li t2, 123
    sub t1, t1, t2
    seqz a0, t1
.Ldone:
    ecall
    j .Lpark

.balign 4
.Ltrap:
    csrr t3, mcause
    li t4, 0x8000000000000007
    beq t3, t4, .Ltimer
    li t4, 15
    beq t3, t4, .Lfault
    li t4, 9
    bne t3, t4, .Lfail
    beqz a0, .Lfail
    li t4, 1
    bne s2, t4, .Lfail
    li a0, 1
    j .Lreport
.Lfault:
    csrr t3, mepc
    la t4, .Lreadonly
    bne t3, t4, .Lfail
    csrr t3, mtval
    li t4, 0x40000000
    bne t3, t4, .Lfail
    addi s2, s2, 1
    la t3, .Lresume
    csrw mepc, t3
    mret
.Ltimer:
    la a0, __timer
    call timer_tick
    li t0, 3
    bltu a0, t0, .Lreturn
    csrw mie, zero
    la t0, .Ltimed
    csrw mepc, t0
.Lreturn:
    mret
.Lfail:
    li a0, 0
.Lreport:
    csrw mie, zero
    li a1, 0
    li a2, HARTS
    call report
    li t0, 0x100000
    li t1, 0x13333
    beqz a0, .Lexit
    li t1, 0x5555
.Lexit:
    sw t1, 0(t0)
.Lpark:
    wfi
    j .Lpark
