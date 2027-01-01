.syntax unified
.thumb
.section .vectors,"a",%progbits
.word 0x20002000, reset
.rept 14
.word fail
.endr
.text
.globl reset
.thumb_func
reset:
    movs r0, #0
    movs r1, #0
    ldr r2, =USART1
    movs r3, #0
    bl transmit
    cbnz r0, fail
    movw r0, #65535
    movs r1, #0
    ldr r2, =USART1
    movs r3, #0
    bl transmit
    cmp r0, #1
    bne fail
    ldr r1, =0x20026
    b exit
.thumb_func
fail:
    ldr r1, =0x20023
exit:
    movs r0, #0x18
    bkpt #0xab
    b .
