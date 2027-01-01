# STM32 USART1 in QEMU

Build arvel-cli in release mode, then run `bash examples/stm32/boot.sh`.
The same Arvel Thumb object sends `ARVEL OK` on four emulated machines.
The reset stub selects 0x40013800 for [STM32F100](https://github.com/qemu/qemu/blob/v8.2.2/hw/arm/stm32f100_soc.c)
and 0x40011000 for [STM32F205](https://github.com/qemu/qemu/blob/v8.2.2/hw/arm/stm32f205_soc.c)
and [STM32F405](https://github.com/qemu/qemu/blob/v8.2.2/hw/arm/stm32f405_soc.c).
The stub first checks that zero polling budget returns failure.
The harness checks the exact serial bytes, an empty undefined symbol list
and a successful semihosting exit. This example targets QEMU's
[USART model](https://github.com/qemu/qemu/blob/v8.2.2/hw/char/stm32f2xx_usart.c).
Physical hardware requires clock, GPIO, baud and boot setup specific to
the board and a replacement for semihosting exit.

## SysTick interrupts

The reset stub rejects reload requests outside 2–16,777,216 cycles and
then requests a 50,000-cycle period. Exception vector 15 points directly
to Arvel's `systick`. The handler increments the first SRAM word, stops
the timer and clears a pending exception on the fourth tick. The stub
checks the stopped control register before allowing the UART test.
The [CMSIS definitions](https://github.com/ARM-software/CMSIS_5/blob/develop/CMSIS/Core/Include/core_cm3.h)
and [QEMU SysTick implementation](https://github.com/qemu/qemu/blob/v8.2.2/hw/timer/armv7m_systick.c)
describe the registers and interrupt behavior.

The harness counts four exception entries and returns per positive
image. Disabling TICKINT must instead yield exit 1, no SysTick entry
and an empty UART log. A timeout fails both variants. An allocating
handler must be rejected by the function's own @no_alloc contract
without the whole-build flag. This checks a specific Thumb handler
under emulation. It does not establish interrupt latency on silicon.

## Preemptive scheduling

The same boot script builds a separate image for each of six scenarios.
In the positive image, two non-yielding Arvel loops share the CPU for
eight slices. SysTick stops the timer and requests PendSV. The assembly
entry saves r4–r11 on the process stack. Arvel checks the frame bounds,
alignment and task progress, then selects the other saved frame.
The first seven switches must return to thread mode on PSP (FFFFFFFD).
The eighth progress check exits through QEMU semihosting. The negative
image replaces the second task with a spin loop and must fail on slice two.

The tasks run unprivileged. The MPU maps 128 KiB of read-only executable
flash and just the active 1 KiB read/write, execute-never SRAM region.
Each region starts with a counter and ends at its stack top (SRAM offsets
0x800 and 0x1000). MSP starts at offset 0x2000. Only the privileged
handlers have access to the default map and scheduler state at offsets
8–27. PendSV masks configurable interrupts while saving the outgoing
frame, updating shared state, switching the MPU region and restoring PSP.
DSB and ISB synchronize the MPU changes. This protects the switch on a
single core, with no synchronization against NMI, DMA or other CPUs.

In four negative images, task 1 attempts to read or write either task 0's
counter or the privileged scheduler state. Success requires
a MemManage fault with DACCVIOL and MMARVALID set, MMFAR equal to
0x20000400 or 0x20000018 respectively, and one switch. The next tick is deliberately left disarmed.
The scheduler tests use QEMU instruction counting for repeatability.
Only basic integer frames are supported. The counter shares the stack
region, so this does not guarantee stack overflow detection.

See the [Cortex-M context switch walkthrough](https://interrupt.memfault.com/blog/cortex-m-rtos-context-switching),
[MPU configuration](https://interrupt.memfault.com/blog/fix-bugs-and-secure-firmware-with-the-mpu)
and [FreeRTOS Cortex-M3 port](https://github.com/FreeRTOS/FreeRTOS-Kernel/blob/main/portable/GCC/ARM_CM3/port.c).
