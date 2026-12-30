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
    ldr x0, =__shared
    mov x1, #0
    bl worker
    ldr x0, =__shared
    mov x1, #HARTS
    bl check_workers
    cbz x0, .Lfail
    ldr x0, =__pool
    ldr x1, =__pool_end
    mov x2, #0
    bl prepare_memory
    cmp x0, #0
    cset x0, ne
    b .Lreport
.Lfail:
    mov x0, #0
.Lreport:
    mov x1, #1
    mov x2, #HARTS
    bl report
    // PSCI SYSTEM_OFF through the QEMU virt hypervisor conduit.
    movz x0, #0x8400, lsl #16
    movk x0, #8
    hvc #0
    b .Lpark
