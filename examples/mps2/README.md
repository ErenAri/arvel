# Cortex-M UART smoke test

Build the release CLI, then run `bash examples/mps2/boot.sh` from the
repository root on Linux with clang, lld, binutils and qemu-system-arm.
The harness builds one Thumbv7-M image and checks its output on
mps2-an385, mps2-an386 and mps2-an500. It requires an ELF32 image with
no undefined symbols. A separate negative compilation rejects the
system kernel's shared 64-bit operations.

The vector table and reset code establish the stack and use semihosting
only to exit QEMU. Arvel programs the CMSDK UART at 0x40004000, tests
zero polling budget, then sends `ARVEL M3 OK` via device registers.
This example uses 64-bit integer arguments and 32-bit device addresses.
The caller must supply addresses in range. Wider integers can truncate
when converted to a pointer. Native shared 64-bit operations, a hosted
runtime, interrupts and unwinding are outside this test.

See the [QEMU board guide](https://www.qemu.org/docs/master/system/arm/mps2.html),
[board map](https://github.com/qemu/qemu/blob/v8.2.2/hw/arm/mps2.c)
and [UART registers](https://github.com/qemu/qemu/blob/v8.2.2/hw/char/cmsdk-apb-uart.c).
