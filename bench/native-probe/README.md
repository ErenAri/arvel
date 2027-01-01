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

## V1.1 regression check

The hosted comparison uses GCC and G++ 13.3.0, Clang 18.1.3, Rust 1.101.0
and Zig 0.14.1. The script checks these versions and logs the revision.
For a separate local run set PROBE_RUST to the exact installed rustc version
and label the result separately. Use a Linux image with Clang 18 as clang
and without clang-22, which the Arvel driver would prefer. All timed
implementations use the platform baseline, optimized shared libraries,
no profile input, no cross-language LTO and one pinned thread.
Use the same ABI and input for every library. The generic targets may
still make different tuning choices. The plain loop and tier 1 are controls.
Only the plain loop participates in timing.

The [calibration table](calibration.csv) contains three series medians
per job from four independent workflow runs. Rebuild it with

```bash
for id in 53173921946 53178262177 53178648490 53183596526; do
    gh run download "$id" -p 'probe-*' -D "$id"
done
python3 -B bench/native-probe/calibrate.py 53173921946 53178262177 53178648490 53183596526
```

[gate.py](gate.py) validates all 651 samples before comparing the Arvel
release median with the same-series Clang median. The per-vendor ceiling is
1.10 times the greater of parity and the worst observed ratio. Two of
three series over the ceiling fail. Each vendor needs at least two runs.
This is a coarse relative slowdown alarm. Shared slowdowns, smaller
regressions and other workloads can escape it. A new vendor needs review.
CI verifies rejection of a deliberately wrong library and a separate
threefold slowdown injected into a copy of the samples.

The probe artifact includes timings.csv, summary.csv (median, median
absolute deviation and sample variance), host.txt and counters.csv.
Each event is counted separately outside the timed loop. A blank value
and nonzero errno mean the event was unavailable or multiplexed.
Only compare valid counters. Hosted VMs can restrict perf_event_open.
