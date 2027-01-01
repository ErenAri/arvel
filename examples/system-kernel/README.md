# Boot the Arvel system kernel

One [Arvel implementation](src/system.arvel.impl) runs on QEMU virt for
RV64 and ARM64. The assembly files handle startup, stacks, privileged
instructions and exception entry. There is no guest OS or C runtime.

On Ubuntu 24.04 with Rust, Clang, LLD, binutils, qemu-system-misc and
qemu-system-arm installed, run from the repository root:

```sh
cargo build --release --locked -p arvel-cli
bash examples/system-kernel/boot.sh
```

Set ARVEL, CLANG or LD_LLD to override tool paths. The script builds with
`--release --no-alloc` and `--freestanding=riscv64` or
`--freestanding=aarch64`. The pool is reserved by the linker. The source
contract checks for calls to allocating APIs and permits manual management
of reserved memory. The shared operations deliberately fail `--no-block`.

Replay the four-CPU images from the output directory:

```sh
cd target/system-kernel
qemu-system-riscv64 -M virt -cpu rv64 -bios none -m 128M -smp 4 -accel tcg -display none -monitor none -serial stdio -nic none -no-reboot -kernel riscv64-4.elf
qemu-system-aarch64 -M virt -cpu cortex-a72 -m 128M -smp 4 -accel tcg -display none -monitor none -serial stdio -nic none -no-reboot -kernel aarch64-4.elf
```

Expected serial output in order:

```text
ARVEL RV64 PAGES=16 CPU=4 IRQ=3 SV39 RO-FAULT OK
ARVEL ARM64 PAGES=16 CPU=4 SLC=4 MMU RO-FAULT SWITCH OK
```

Match the CPU count to the image suffix. The harness checks serial output
and exit status because ARM PSCI power-off exits zero even on guest failure.
It compares two Arvel builds and their linked images with the same startup
object, checks ELF metadata and boots each target with 1, 2 and 4 CPUs.

## What runs

* The boot CPU manages 16 frames of 4096 bytes plus a metadata page.
  Tests exercise alignment, exhaustion, invalid and duplicate frees and
  zeroing on reuse. Each CPU has a 16 KiB stack, adds to a shared counter
  1024 times and publishes a completion marker. The shared intrinsics
  require aligned 64-bit words in coherent RAM. Device I/O uses volatile
  accesses. ARM starts secondary CPUs with PSCI and prints through PL011.
* RV64 handles three machine timer events in an idle loop.
  Arvel programs the comparator and builds Sv39 tables. Supervisor code
  checks two aliases of one frame, writes through the writable address,
  then attempts to store through the read-only address at 0x40000000.
  The machine handler checks the fault and resumes execution. The harness
  checks the QEMU interrupt trace as well as the guest result.
* On ARM64, Arvel builds EL1 translation tables with 4 KiB aliases at
  0x80000000 and 0x80001000. The exception handler checks the faulting PC,
  address, exception class and level-3 write permission syndrome.
  GICv2 delivers physical timer interrupt 30 to CPU 0. Two Arvel tasks
  run on separate stacks with no voluntary context switches. The scheduler
  requires progress in four alternating slices, resuming each task once.
  A timer already pending on exception return can cause a zero-work IRQ.
  Eight consecutive misses fail the boot. The trace must contain one data
  abort and at least four IRQs.
* Both targets reject undersized pools and writable substitutes for their
  read-only aliases. The ARM stalled-task variant must fail on IRQ eight.

## ARM64 context layout

Each 16-byte-aligned 272-byte frame stores x0 through x30 at offsets
0 through 240 in eight-byte steps, ELR at 248 and SPSR at 256. The stack
pointer is implicit in the frame address. The compiler uses integer
registers only. The scheduler's eight words are two counters, two previous
samples, the completed slice count, two saved stack pointers and a retry
counter. The linker checks stack and scheduler alignment.

The fixed mappings provide no process isolation. Only CPU 0 schedules,
the allocator has one owner and RV64 still handles interrupts in idle.
The ARM test assumes QEMU virt EL1, GICv2 and one cluster. Physical board
validation and floating-point context switching remain open.

## Hardware references

See the RISC-V privileged specification for [machine timers](https://docs.riscv.org/reference/isa/v20260120/priv/machine.html)
and [Sv39](https://docs.riscv.org/reference/isa/v20260120/priv/supervisor.html).
The device addresses depend on QEMU 8.2.2's [RISC-V board](https://github.com/qemu/qemu/blob/v8.2.2/hw/riscv/virt.c),
[ACLINT](https://github.com/qemu/qemu/blob/v8.2.2/include/hw/intc/riscv_aclint.h)
and [ARM board](https://github.com/qemu/qemu/blob/v8.2.2/hw/arm/virt.c).
Consult the [ARM virt guide](https://www.qemu.org/docs/master/system/arm/virt.html)
before changing machine versions, plus the [PL011](https://github.com/qemu/qemu/blob/v8.2.2/hw/char/pl011.c)
and [PSCI](https://github.com/qemu/qemu/blob/v8.2.2/target/arm/tcg/psci.c) implementations.
