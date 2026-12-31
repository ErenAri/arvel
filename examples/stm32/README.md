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
