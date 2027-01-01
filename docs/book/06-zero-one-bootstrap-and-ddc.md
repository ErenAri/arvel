# Chapter 6: Full-Source Bootstrap & Diverse Double-Compiling

ARVEL can be built from a 256-byte hand-auditable seed without trusting any existing compiler, assembler, linker, or libc. CI runs this chain on every push (`bootstrap-01-to-03-linux-elf`), *before* Rust or Clang are installed on the runner.

## 6.1 The Chain

| Stage | Artifact | Built by |
| :--- | :--- | :--- |
| 0 | `hex0` (256 B) | Itself — `hex0_seed` → `hex0_gen1` → `hex0_gen2`, all byte-identical |
| 1 | `arvel-asm` | `hex0_gen2` |
| 2 | `arvel-min` | `arvel-asm` |
| 3 Gen0 | `arvel_self_gen0` | `arvel-min` / `arvel-asm` from `bootstrap/stage3/arvel_self.arvel.impl` |
| 3 Gen1 | `arvel_self_gen1` | `arvel_self_gen0` (emits ELF64 directly) |
| 3 Gen2 | `arvel_self_gen2` | `arvel_self_gen1` |

The script (`bootstrap/build_bootstrap.sh`) requires `sha256(arvel_self_gen1) == sha256(arvel_self_gen2)` — a fixed point: the self-hosted compiler reproduces itself exactly.

## 6.2 Wheeler Diverse Double-Compiling

To rule out a "Trusting Trust" backdoor, CI builds the same Stage 3 source a second, independent way: with the Rust-hosted reference compiler (`arvel build bootstrap/stage3 --tier1`). That binary then compiles `arvel_self.arvel.impl`, producing `arvel_self_ddc`. CI requires:

```text
sha256(arvel_self_ddc) == sha256(arvel_self_gen1) == sha256(arvel_self_gen2)
```

Two unrelated toolchains (hex0 → asm chain vs. Rust + LLVM) converging on the same bytes means neither could have inserted hidden code without the other reproducing it.

## 6.3 Conformance

`bootstrap/tests/stage3_suite.sh` runs 52 tests against the Stage 3 compiler.
They cover positive programs, safety rejections, traps, unsupported
attributes and differential checks against the Rust-hosted compiler.

| Capability | Rust-hosted CLI | Stage 3 bootstrap |
| --- | --- | --- |
| Inputs | Project sources including API declarations and implementations | One implementation stream on stdin |
| Output | Native objects, libraries and executables, plus RV64 freestanding objects | Direct x86-64 Linux ELF |
| Resource attributes | Checks [documented contracts](../RESOURCE_CONTRACTS.md) during full builds | Rejects attribute tokens with `E-BOOT-001` |
| QEMU RISC-V kernel | [Tested on virt](../../examples/rv64-kernel/README.md) | Unsupported |

Stage 3 does not read a neighboring API file. An annotation that appears
only in that file is invisible to it. Use the full CLI to enforce project
contracts. Stage 3's rejection of attributes in its input prevents them
from being silently discarded. An attribute inside a line comment is ignored.

## 6.4 Tier-1 / Tier-2 Agreement

The Rust-hosted compiler emits one canonical LLVM IR (no `undef`; explicit wrap/trap/saturate arithmetic; centralized ABI lowering in `arvel-abi`) that feeds both back ends: TPDE-LLVM (Tier-1, Linux ELF) and LLVM `-O2`/`-O3` (Tier-2). CI requires identical program output from both tiers on the 100K-LOC synthetic workspace, the three real-world benchmarks, and 1,030 generated programs from `arvel-fuzz`.
