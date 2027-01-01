.syntax unified
.thumb
.section .vectors,"a",%progbits
.word 0x20002000, reset
.rept 13
.word fail
.endr
.word systick
.text
.globl reset
.thumb_func
reset:
    // Reject an invalid reload before enabling the hardware.
    movs r0, #1
    movs r1, #0
    bl start_ticks
    cbnz r0, fail
    ldr r0, =0x01000001
    movs r1, #0
    bl start_ticks
    cbnz r0, fail
    movw r0, #50000
    movs r1, #0
    bl start_ticks
    cmp r0, #1
    bne fail
    ldr r2, =0x20000000
    ldr r3, =0x00400000
wait_ticks:
    ldr r0, [r2]
    cmp r0, #4
    beq stopped
    subs r3, #1
    bne wait_ticks
    b fail
stopped:
    ldr r2, =0xe000e010
    ldr r0, [r2]
    tst r0, #3
    bne fail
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
