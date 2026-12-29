# Arvel RV64 kernel

This is a single-hart machine-mode boot test for the QEMU RISC-V
`virt` board. It boots directly, checks the heap, writes a line to
the UART and asks the emulator to shut down. There is no guest OS,
OpenSBI, libc, Arvel host runtime or C entry point.

## Build and test

On Ubuntu 24.04 with Rust installed, run from the repository root

```sh
sudo apt-get install clang lld binutils qemu-system-misc
cargo build --release --locked -p arvel-cli
bash examples/rv64-kernel/boot.sh
```

The normal image prints `ARVEL RV64 BOOT OK` and exits with status 0.
The script also boots the same object with only 16 heap bytes. That
image must print `ARVEL RV64 BOOT F` and exit with status 1. Both
outputs must match exactly. A timeout, undefined symbol, dynamic
dependency, wrong entry address or nonidentical rebuild fails the test.
The final probes check rejection of an allocation in a restricted
function and an unsupported x86 stack promise.

To boot only the normal image, run

```sh
qemu-system-riscv64 -machine virt -accel tcg -m 128M -smp 1 -bios none \
  -display none -monitor none -serial stdio -nic none -no-reboot \
  -kernel target/rv64-kernel/kernel.elf
```

Pass an output directory as the first argument to `boot.sh`. The script
accepts `ARVEL`, `CLANG` (reset assembler), `LD_LLD` and `QEMU` overrides.
The Arvel compiler itself discovers Clang on PATH. The tested local
configuration used Clang and LLD 18.1.3 and QEMU 8.2.2. The normal image
had 1,230 bytes of text, a 4 KiB heap and a 16 KiB stack reservation.
Identical builds are checked within a toolchain, not across LLVM releases.

## Boot path

1. [virt.ld](virt.ld) places the entry at 0x80000000. The first 16 MiB
   of guest RAM are available to the image. The linker reserves the
   heap and a 16-byte-aligned downward-growing stack.
2. [reset.S](reset.S) parks secondary harts, initializes the stack,
   clears BSS and passes heap start, exclusive limit and hart ID in
   a0, a1 and a2 to `kernel_main`. Linker relaxation is disabled.
3. [kernel.arvel.impl](src/kernel.arvel.impl) implements the bump
   allocator, rejects an oversized allocation, checks independent
   payloads through volatile loads, polls a UART with a bounded retry
   count and signals success or failure through the test device.

## Compiler and hardware boundaries

`arvel build examples/rv64-kernel/src --release --freestanding=riscv64 --out kernel.o`
emits one relocatable RV64IMAC LP64 object. Supply a single implementation
module and link it with your own entry and linker script. The compiler
skips the hosted runtime and linker. An arbitrary program may still
reference trap handlers, library functions or compiler helpers. The
final static link must resolve every reference. This example uses
wrapping arithmetic after range checks and requires no such helpers.

The board-specific [intrinsics](../../crates/arvel-llvm-bridge/src/rv64_mmio.ll)
issue volatile byte reads and writes, 32-bit writes and 64-bit reads
and writes. The caller must supply a valid address, the correct access
width and natural alignment. Volatile accesses provide no mutual
exclusion. `rt_io_fence()` emits a RISC-V `fence iorw, iorw` with a
compiler memory clobber. This example does not enable interrupts,
configure memory protection or implement a scheduler.

The source [resource checks](../../docs/RESOURCE_CONTRACTS.md) run before
cross compilation. They classify known runtime operations. A custom
cursor over statically reserved RAM is outside the allocation checker.
The host's machine-code contracts are refused on RV64. Physical boards,
interrupt handlers and multi-hart operation remain untested.

## Board references

The [QEMU virt guide](https://www.qemu.org/docs/master/system/riscv/virt.html)
describes firmware options. QEMU 8.2.2's [board map](https://github.com/qemu/qemu/blob/v8.2.2/hw/riscv/virt.c)
places UART0 at 0x10000000 and the test device at 0x100000.
The [serial model](https://github.com/qemu/qemu/blob/v8.2.2/hw/char/serial.c)
defines the transmit-ready bit. The [test device](https://github.com/qemu/qemu/blob/v8.2.2/include/hw/misc/sifive_test.h)
defines the success and failure values. These addresses and the
shutdown protocol are specific to this simulated board.
