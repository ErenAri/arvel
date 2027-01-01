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
