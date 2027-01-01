.section .text.boot,"ax",@progbits
.globl _start
_start:
    bnez a0, .Lpark
    mv a2, a0
    la sp, __stack_top
    la t0, __bss_start
    la t1, __bss_end
.Lzero:
    bgeu t0, t1, .Lenter
    sd zero, 0(t0)
    addi t0, t0, 8
    j .Lzero
.Lenter:
    la a0, __heap_start
    la a1, __heap_end
    call kernel_main
.Lpark:
    wfi
    j .Lpark
