.section .text.boot,"ax",@progbits
.globl _start
_start:
    ldr x0, =__stacks + 16384
    mov sp, x0
    ldr x0, =__zero
    ldr x1, =__zero_end
1:  str xzr, [x0], #8
    cmp x0, x1
    b.lo 1b
    dsb sy
    // QEMU virt, one cluster. PSCI CPU_ON takes MPIDR, entry and context.
    mov x19, #1
.Lstart:
    cmp x19, #HARTS
    b.hs .Lprimary
    movz x0, #0xc400, lsl #16
    movk x0, #3
    mov x1, x19
    adr x2, .Lsecondary
    mov x3, x19
    hvc #0
    cbnz x0, .Lfail
    add x19, x19, #1
    b .Lstart
.Lsecondary:
    mov x1, x0
    ldr x2, =__stacks + 16384
    add x2, x2, x1, lsl #14
    mov sp, x2
    ldr x0, =__shared
    bl worker
.Lpark:
    wfi
    b .Lpark
.Lprimary:
    mov x0, #40
    mov x1, #2
    bl add_registers
    cmp x0, #42
    b.ne .Lfail
    ldr x0, =__shared
    mov x1, #0
    bl worker
    ldr x0, =__shared
    mov x1, #HARTS
    bl check_workers
    cbz x0, .Lfail
    ldr x0, =__pool
    ldr x1, =__pool_end
    mov x2, #2
    bl prepare_memory
    cbz x0, .Lfail
    msr daifset, #15
    adr x1, vectors
    msr vbar_el1, x1
    dsb sy
    msr ttbr0_el1, x0
    mov x0, #0xff00
    msr mair_el1, x0
    ldr x0, =0x803519
    msr tcr_el1, x0
    isb
    tlbi vmalle1
    dsb sy
    isb
    mrs x0, sctlr_el1
    orr x0, x0, #1
    msr sctlr_el1, x0
    isb
    mov x0, #0x80000000
    ldr x1, [x0]
    cmp x1, #42
    b.ne .Lfail
    mov x1, #123
    str x1, [x0, #4096]
    dsb sy
    ldr x2, [x0]
    cmp x2, x1
    b.ne .Lfail
    mov x19, #0
.Lprobe:
    str xzr, [x0]
    cbz x19, .Lfail
    ldr x2, [x0]
    cmp x2, #123
    b.ne .Lfail

    // GICv2 distributor, banked PPI 30 and CPU interface.
    mov x0, #0x08000000
    mov w1, #1
    str w1, [x0]
    mov w2, #0x40000000
    str w2, [x0, #0x100]
    mov x0, #0x08010000
    mov w2, #255
    str w2, [x0, #4]
    str w1, [x0]
    dsb sy
    ldr x0, =__sched
    ldr x1, =__tasks + 16384
    mov sp, x1
    adr x30, .Lfail
    adr x1, spin_task
    msr elr_el1, x1
    mov x1, #0x345
    msr spsr_el1, x1
    b .Larm
.Labort:
    mrs x3, esr_el1
    lsr x4, x3, #26
    cmp x4, #0x25
    b.ne .Lfail
    and x3, x3, #0x7f
    cmp x3, #0x4f
    b.ne .Lfail
    mrs x3, far_el1
    cmp x3, x0
    b.ne .Lfail
    mrs x3, elr_el1
    adr x4, .Lprobe
    cmp x3, x4
    b.ne .Lfail
    add x3, x3, #4
    msr elr_el1, x3
    mov x19, #1
    eret

// Frames are 16-byte aligned. Save every integer register before using
// scratch registers. The bare compiler disables FP and SIMD registers.
.equ FRAME, 272
.Lirq:
    sub sp, sp, #FRAME
    stp x0, x1, [sp, #0]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x19, [sp, #144]
    stp x20, x21, [sp, #160]
    stp x22, x23, [sp, #176]
    stp x24, x25, [sp, #192]
    stp x26, x27, [sp, #208]
    stp x28, x29, [sp, #224]
    mrs x1, elr_el1
    mrs x2, spsr_el1
    stp x30, x1, [sp, #240]
    str x2, [sp, #256]
    mov x0, #0x08010000
    ldr w1, [x0, #12]
    cmp w1, #30
    b.ne .Lfail
    msr cntp_ctl_el0, xzr
    isb
    str w1, [x0, #16]
    dsb sy
    ldr x19, =__sched
    ldr x1, [x19, #32]
    and x2, x1, #1
    add x20, x19, #40
    mov x3, sp
    str x3, [x20, x2, lsl #3]
    mov x0, x19
    bl schedule
    cmp x0, #2
    b.eq .Lcomplete
    b.hi .Lfail
    ldr x1, [x20, x0, lsl #3]
    cbnz x1, .Lrestore
    // First dispatch of the second task.
    ldr x1, =__tasks + 32768
    mov sp, x1
    add x0, x19, #8
    adr x30, .Lfail
    adr x1, spin_task
    msr elr_el1, x1
    mov x1, #0x345
    msr spsr_el1, x1
    b .Larm
.Lrestore:
    mov sp, x1
    ldp x30, x1, [sp, #240]
    ldr x2, [sp, #256]
    msr elr_el1, x1
    msr spsr_el1, x2
    ldp x0, x1, [sp, #0]
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldp x6, x7, [sp, #48]
    ldp x8, x9, [sp, #64]
    ldp x10, x11, [sp, #80]
    ldp x12, x13, [sp, #96]
    ldp x14, x15, [sp, #112]
    ldp x16, x17, [sp, #128]
    ldp x18, x19, [sp, #144]
    ldp x20, x21, [sp, #160]
    ldp x22, x23, [sp, #176]
    ldp x24, x25, [sp, #192]
    ldp x26, x27, [sp, #208]
    ldp x28, x29, [sp, #224]
    add sp, sp, #FRAME
.Larm:
    // Use the free padding word below SP while programming the timer.
    str x1, [sp, #-16]!
    mov x1, #0x50000
    msr cntp_tval_el0, x1
    mov x1, #1
    msr cntp_ctl_el0, x1
    isb
    ldr x1, [sp], #16
    eret
.Lcomplete:
    mov x0, #1
    b .Lreport
.Lfail:
    mov x0, #0
.Lreport:
    msr daifset, #15
    ldr x1, =__stacks + 16384
    mov sp, x1
    mov x1, #1
    mov x2, #HARTS
    bl report
    movz x0, #0x8400, lsl #16
    movk x0, #8
    hvc #0
    b .Lpark
.ltorg
.balign 2048
vectors:
.rept 4
    b .Lfail
    .balign 128
.endr
    b .Labort
    .balign 128
    b .Lirq
    .balign 128
.rept 10
    b .Lfail
    .balign 128
.endr
