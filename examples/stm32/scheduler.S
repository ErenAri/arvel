.syntax unified
.thumb
.section .vectors,"a",%progbits
.word 0x20002000, reset
.rept 12
.word fail
.endr
.word pend_sv, end_slice
.text
.globl reset
.thumb_func
reset:
    ldr r2, =0xe000ed20
    ldr r3, =0x80ff0000
    str r3, [r2]
    ldr r2, =0x20000000
    movs r3, #0
    str r3, [r2]
    str r3, [r2, #4]
    str r3, [r2, #8]
    str r3, [r2, #12]
    str r3, [r2, #24]
    // Seed task 1's software frame and basic hardware exception frame.
    ldr r0, =0x20000fc0
    str r0, [r2, #20]
    movs r1, #64
zero:
    subs r1, #4
    str r3, [r0, r1]
    bne zero
    adds r2, #4
    str r2, [r0, #32]
    ldr r1, =fail
    str r1, [r0, #52]
#ifdef STALL
    ldr r1, =stall
#else
    ldr r1, =run_task
#endif
    bic r1, r1, #1
    str r1, [r0, #56]
    mov r1, #0x01000000
    str r1, [r0, #60]
    ldr r0, =0x20000800
    msr psp, r0
    movs r0, #2
    msr control, r0
    isb
    bl arm_slice
    ldr r0, =0x20000000
    movs r1, #0
    bl run_task
    b fail
stall:
    b stall
.thumb_func
pend_sv:
    mrs r0, psp
    stmdb r0!, {r4-r11}
    movs r1, #0
    push {r3, lr}
    bl pick_next
    cbz r0, fail
    cmp r0, #1
    beq success
    mov r4, r0
    bl arm_slice
    mov r0, r4
    pop {r3, lr}
    ldmia r0!, {r4-r11}
    msr psp, r0
    bx lr
success:
    ldr r1, =0x20026
    b exit
.thumb_func
fail:
    ldr r1, =0x20023
exit:
    movs r0, #0x18
    bkpt #0xab
    b .
