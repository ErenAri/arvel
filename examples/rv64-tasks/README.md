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
defaults to three generations and requires 23 user environment calls,
four user load faults and at least twelve machine timer interrupts
**per hart**. Each negative build sets the user bit on the peer mapping,
so the load succeeds and reaches a failure ecall at 0x1008. A timeout or
unexpected fault fails the test.

## Task and privilege boundaries

Each hart starts with one parent in a 64 KiB arena. Only the parent at
the linked gate may issue a syscall. Register a7 selects spawn (1),
start timer (2), reap (3), finish (4) or status (5). Status takes the
generation in a6 and returns the slot state in a0. A ready child is 1,
a migrated or resumed pair is 2 and a retired child is 3. Empty slots,
stale handles and unknown calls return zero.
Spawn creates a child in a single bounded slot and returns its generation
in a0. Attempts to spawn into a live slot return zero. The child probes
the peer mapping before running. After four productive slices the scheduler
retires it, restores the parent mapping and resumes at the collect stub.
Reap requires a retired child and a matching generation in a6. It clears
the 16 KiB address space and 256-byte saved frame before releasing the slot.
The parent checks status, stale and duplicate reaps and the next
generation number. Finish checks the cleared storage word by word.
The kernel refuses to wrap a generation after the largest positive i64.

The boot harness accepts 1 through 32 generations to bound test time.
For example, run `GENERATIONS=8 bash examples/rv64-tasks/boot.sh` and then
`bash examples/rv64-tasks/matrix.sh`. The matrix reads the count saved by
the successful build. For G generations each hart must produce 7G + 2
environment calls, G + 1 peer faults and at least 4G timer interrupts.

[Arvel](../system-kernel/src/system.arvel.impl) builds a separate Sv39 root
for each task, programs that hart's CLINT compare register, samples the two
counters and selects the next task. Four productive slices must alternate.
After the first two productive slices of generation one the harts rendezvous using acquire/release
atomics on machine stacks outside the task frames. Hart i takes arena
(i + 1) modulo the hart count (1, 2 or 4). The new owner must advance
both saved counters again. Subsequent generations stay with that owner. Completion checks the arena index and waits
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
There is no generic process loader, arbitrary task count or physical board test.

See the RISC-V [machine control registers and timer](https://docs.riscv.org/reference/isa/v20260120/priv/machine.html)
and [Sv39 and translation fencing](https://docs.riscv.org/reference/isa/v20260120/priv/supervisor.html).
