# Native unaligned reduction

Run `cargo build --locked --release -p arvel-cli` and
`bash bench/native-probe/run.sh /tmp/fresh-probe` on Linux with mold,
GCC, G++, Clang, Rust and the ziglang 0.14.1 Python wheel installed.
The script uses default architecture targets, no PGO or LTO and a common
C ABI. Compiler defaults can differ. Each build checks signed sums over
73 lengths at byte offset one. The largest input contains 262,147
elements. Only optimized builds enter the timed comparison.

Each column reports median elapsed nanoseconds across 93 calls per build
in one pinned Python process, including ctypes dispatch. Each series
has four warmups and 31 randomly ordered rounds. The series share one
process and do not constitute independent host replications.

| CPU and raw samples | Arvel | GCC | Clang | G++ | Rust | Zig |
|---|---:|---:|---:|---:|---:|---:|
| [Neoverse-V3](results/ARM64.csv) | 20982 | 82414 | 20982 | 82419 | 20975 | 20994 |
| [Xeon 6973P-C](results/X64.csv) | 76890 | 63835 | 76815 | 63879 | 76951 | 77009 |
| [i5-9400F WSL](results/Intel-WSL.csv) | 86405 | 66504 | 86005 | 66204 | 71904 | 83605 |

The [hosted run](https://github.com/ErenAri/arvel/actions/runs/52527801459)
used the PR merge of 79926f1. The WSL pilot used f4fa494 with the new
probe before commit. See the [host and compiler records](results/).
Shared VMs are noisy. Small differences do not establish an advantage.
This checks one native library and both compilation tiers. The four
engine workloads and independent AMD hardware require separate runs.

## Optional emulated x86 compatibility

With the engine suite built for x86-64-v3, run the guard executable from
the [scheduling procedure](../oss-suite/engine-kernels/scheduling/README.md)
under QEMU user mode.

```sh
qemu-x86_64-static -cpu EPYC-Milan-v2 "$work/guard" "$work/Arvel.so"
```

QEMU 8.2.2 passed 525,825 prefix comparisons and 1,025 dot lengths
on the unmodified kernels. TCG warned that some requested CPU features
were unavailable. This covers the exercised instructions and memory
boundaries only. No AMD performance estimate follows from emulation.

The current runner includes a seventh timed implementation, plain,
compiled using --no-loop-scans. The x86-64 baseline backend recognizes
a zero-based wrapping signed i32 sum over a borrowed slice. It loads
16 elements at a time with alignment one, biases the sign bit, widens
to 64 bits and subtracts the accumulated bias modulo 2^64. Remaining
elements use signed scalar loads. This optimization requires the exact
loop shape and retains the original borrow check. The runner checks
three data patterns for lengths 0 through 1024 next to a guard page in
both tiers and plain mode. It also verifies stable ABI header assertions.
See [new timings](../oss-suite/engine-kernels/arm-timer-run/README.md).

## Packed fields and reductions

Run `bash bench/native-probe/operators.sh /tmp/arvel-ops` with a release
CLI. This checks packed integer mutation and generated C++ layout,
including rejection of unsupported field types and conflicting attributes.
It also compares three lowering modes at every length from 0 through
1024 with one-byte-offset inputs. The mixed i32 and i64 loop sign-extends
the narrower lanes before wrapping addition. The binary32 loop groups
loads by four but keeps each addition in source order, including the
initial negative zero. These checks establish correctness for the tested
patterns. The final instruction selection and speed depend on the backend.
