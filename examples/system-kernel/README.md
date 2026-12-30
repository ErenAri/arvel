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
ARVEL ARM64 PAGES=16 CPU=4 OK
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
* RV64 alone handles three machine timer events in an idle loop.
  Arvel programs the comparator and builds Sv39 tables. Supervisor code
  checks two aliases of one frame, writes through the writable address,
  then attempts to store through the read-only address at 0x40000000.
  The machine handler checks the fault and resumes execution. The harness
  checks the QEMU interrupt trace as well as the guest result.
* Both targets must report failure with a 64 KiB pool. A third negative
  boot makes the read-only leaf writable. It must fail without a store
  page fault. The harness generates this variant in the output directory.

These are fixed board tests. The allocator has a single owner, timer
interrupts do not preempt Arvel frames and the identity mappings and PMP
configuration provide no process isolation. ARM timer and MMU support,
physical boards and general-purpose scheduling remain open.

## Hardware references

See the RISC-V privileged specification for [machine timers](https://docs.riscv.org/reference/isa/v20260120/priv/machine.html)
and [Sv39](https://docs.riscv.org/reference/isa/v20260120/priv/supervisor.html).
The device addresses depend on QEMU 8.2.2's [RISC-V board](https://github.com/qemu/qemu/blob/v8.2.2/hw/riscv/virt.c),
[ACLINT](https://github.com/qemu/qemu/blob/v8.2.2/include/hw/intc/riscv_aclint.h)
and [ARM board](https://github.com/qemu/qemu/blob/v8.2.2/hw/arm/virt.c).
Consult the [ARM virt guide](https://www.qemu.org/docs/master/system/arm/virt.html)
before changing machine versions, plus the [PL011](https://github.com/qemu/qemu/blob/v8.2.2/hw/char/pl011.c)
and [PSCI](https://github.com/qemu/qemu/blob/v8.2.2/target/arm/tcg/psci.c) implementations.
