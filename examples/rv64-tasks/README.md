# Preempted RV64 user tasks

Build the Rust CLI with `cargo build --locked --release -p arvel-cli`.
On Ubuntu 24.04 with Clang, LLD, binutils and qemu-system-misc, run
`bash examples/rv64-tasks/boot.sh`. This builds one-, two- and four-hart
images and negative controls under target/rv64-tasks. Run
`bash examples/rv64-tasks/matrix.sh` afterward for 60 additional boots
across CPU models and TCG modes. To replay a boot:

```sh
qemu-system-riscv64 -M virt -bios none -cpu rv64 -smp 4 -m 64M -display none -monitor none -serial stdio -nic none -no-reboot -kernel target/rv64-tasks/kernel-4.elf
```

Expected UART output is `ARVEL RV64 CPU=4 USER OK`. The QEMU harness
requires four user environment calls, two user load faults and at least four machine timer interrupts
**per hart**. Each negative build sets the user bit on the peer mapping,
so the load succeeds and reaches a failure ecall at 0x1008. A timeout or
unexpected fault fails the test.

## Task and privilege boundaries

Each hart starts with one parent in a 64 KiB arena. Only the parent at
the linked gate may issue a syscall. Register a7 selects spawn (1) or
start timer (2). Unknown calls return zero in a0. Spawn builds the child's
address space and saved frame once, returning one on success and zero
when occupied. The parent checks unknown, spawn, duplicate and timer in
order. Timer startup requires a live child. The child enters independently
and probes the peer mapping before running.
[Arvel](../system-kernel/src/system.arvel.impl) builds a separate Sv39 root
for each task, programs that hart's CLINT compare register, samples the two
counters and selects the next task. Four productive slices must alternate.
After two productive slices the harts rendezvous using acquire/release
atomics on machine stacks outside the task frames. Hart i takes arena
(i + 1) modulo the hart count (1, 2 or 4). The new owner must advance
both saved counters again. Completion checks the arena index and waits
for every hart. Single-hart runs resume locally.

| Virtual address | Page use | Access |
| --- | --- | --- |
| 0x1000 | Shared entry stub and spin_task | User read and execute |
| 0x2000 | Private counter and stack | User read and write |
| 0x3000 | Peer counter | Supervisor read only |

The ELF loader zeroes NOLOAD state. The linker isolates the code page and
asserts exact fault and resume offsets. The [assembly](entry.S) exchanges
the user stack pointer with mscratch on trap entry. A machine-only 256-byte
frame stores the PC then x1 through x31, including the interrupted stack
pointer. All tasks resume with a fixed user privilege and interrupt policy.
The switch flushes translations after changing satp, reusing ASID zero.
The test uses RV64IMAC without floating-point or vector state.

This is a fixed demonstration of access checks between tasks that share
trusted code. The machine handler and firmware memory layout are trusted.
There is no generic process loader, task reclamation or physical board test.

See the RISC-V [machine control registers and timer](https://docs.riscv.org/reference/isa/v20260120/priv/machine.html)
and [Sv39 and translation fencing](https://docs.riscv.org/reference/isa/v20260120/priv/supervisor.html).
