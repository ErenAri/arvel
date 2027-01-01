.syntax unified
.thumb
.section .vectors,"a",%progbits
.word 0x20002000, reset
.word fail, fail, memory_fault
.rept 9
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
    ldr r1, =0x20000400
    str r3, [r1]
    ldr r1, =0x20000c00
    str r3, [r1]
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
    ldr r2, =0x20000c00
    str r2, [r0, #32]
    ldr r1, =fail
    str r1, [r0, #52]
#ifdef FAULT_ADDRESS
    ldr r1, =probe_access
#elif defined(STALL)
    ldr r1, =stall
#else
    ldr r1, =run_task
#endif
    bic r1, r1, #1
    str r1, [r0, #56]
    mov r1, #0x01000000
    str r1, [r0, #60]
    // Region 0 maps 128 KiB read-only flash. Region 1 follows the task.
    cpsid i
    ldr r2, =0xe000ed90
    ldr r1, [r2]
    ubfx r1, r1, #8, #8
    cmp r1, #2
    blo fail
    ldr r1, =0x08000010
    str r1, [r2, #12]
    ldr r1, =0x06020021
    str r1, [r2, #16]
    ldr r0, =0x20000400
    bl map_task
    ldr r2, =0xe000ed24
    ldr r1, [r2]
    orr r1, #0x10000
    str r1, [r2]
    ldr r2, =0xe000ed94
    movs r1, #5
    str r1, [r2]
    dsb
    isb
    ldr r0, =0x20000800
    msr psp, r0
    movs r0, #2
    msr control, r0
    isb
    bl arm_slice
    cpsie i
    movs r0, #3
    msr control, r0
    isb
    ldr r0, =0x20000400
    movs r1, #0
    bl run_task
    b fail
stall:
    b stall
#ifdef FAULT_ADDRESS
probe_access:
    ldr r0, =FAULT_ADDRESS
#ifdef FAULT_WRITE
    str r1, [r0]
#else
    ldr r1, [r0]
#endif
    b fail
#endif

// r0 is inside the next task's region. Only privileged handlers can
// access the default map. Keep the update inside the masked switch.
.thumb_func
map_task:
    dsb
    lsrs r0, #10
    lsls r0, #10
    orr r0, #0x11
    ldr r1, =0xe000ed9c
    str r0, [r1]
    ldr r0, =0x13030013
    str r0, [r1, #4]
    dsb
    isb
    bx lr
.thumb_func
memory_fault:
#ifdef FAULT_ADDRESS
    ldr r0, =0xe000ed28
    ldr r1, [r0]
    cmp r1, #0x82
    bne fail
    ldr r1, [r0, #12]
    ldr r0, =FAULT_ADDRESS
    cmp r0, r1
    beq success
#endif
    b fail
.thumb_func
pend_sv:
    cpsid i
    mrs r0, psp
    stmdb r0!, {r4-r11}
    movs r1, #0
    push {r3, lr}
    bl pick_next
    cbz r0, fail
    cmp r0, #1
    beq success
    mov r4, r0
    bl map_task
#ifndef FAULT_ADDRESS
    bl arm_slice
#endif
    mov r0, r4
    pop {r3, lr}
    ldmia r0!, {r4-r11}
    msr psp, r0
    cpsie i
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
