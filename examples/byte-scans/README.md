# Checked byte scans

Build the [example](scans.arvel.impl) from the repository root using a
fresh release compiler. On x86-64-v3 Linux, run

```sh
target/release/arvel build examples/byte-scans --release --lib --no-alloc --no-block \
    --explain-scans --emit-llvm-dir target/scan-ir --target-cpu=x86-64-v3 --out target/scans.so
python examples/byte-scans/check.py target/scans.so README.md target/counts.csv
```

The output CSV must be a new file. Two functions count commas and line
feeds without parsing quoted CSV fields. The third sums signed integers.

## Ordinary loops

The [sum_i32 example](scans.arvel.impl) uses a checked induction variable
and a wrapping sum. On an explicit x86-64-v3 or v4 target without debug
information, Arvel recognizes a zero-based index advancing by one under a
strict less-than guard. It removes redundant checks when the loop bound
is the borrowed element count or the length of the same slice. This also
works for consecutive single-block loops. A different length or an offset
index retains its check. LLVM decides whether to vectorize the resulting
loads and arithmetic. On the tested AVX2 machine the sum uses packed
sign extension and 64-bit vector addition.

Three more specific patterns have dedicated lowering in small functions
with one loop. These are wrapping byte popcount sums, first unequal byte
searches and ordered FP32 dot products. The last one multiplies four
independent pairs together and adds each product in source order. The
[engine kernels](../../bench/oss-suite/engine-kernels/arvel/kernels.arvel.impl)
show each pattern. Extra calls or changes to the recurrence can prevent
specialization. Checked sums retain their overflow behavior.

Use `--explain-scans` to see the compiler's decisions. A bounds proof alone
does not guarantee SIMD. To compare the same source and CPU target, add
`--no-loop-scans` to disable these ordinary-loop transformations. Explicit
SIMD, count fusion and LLVM's own optimizer remain enabled.

## Borrow contract

`rt_borrow_bytes(let address, let length)` creates an opaque function-local
borrow at a trusted boundary. It permits null only for an empty range, and
traps on negative lengths or unsigned address wrap. The caller must supply
live readable memory for the full length. The compiler cannot establish
the lifetime of storage behind a foreign integer address. Keep the input
stable during a scan. Do not free, resize or concurrently modify it.

| Operation | Result |
|---|---|
| `rt_bytes_len(let b)` | Byte length |
| `rt_bytes_get(let b, let i)` | Checked unsigned byte at zero-based offset i |
| `rt_bytes_word(let b, let i)` | Checked unaligned 8-byte little-endian read at byte offset i |
| `rt_bytes_count(let b, let value)` | Number of matching bytes, zero for values outside 0–255 |

The canonical IR verifier requires a direct local borrow for these operations.
It rejects returning or storing the handle, integer arithmetic on it, passing
it to arbitrary functions or merging distinct handles through a control-flow
join. This first implementation provides read-only access through the handle.
It does not enforce exclusivity of the original raw address or prevent other
aliases. Invalid indexing takes the runtime trap path.

## Numeric buffers

For native numeric data use `rt_borrow_i32`, `rt_borrow_i64`, `rt_borrow_f32`
or `rt_borrow_f64`. Lengths and indices count elements. For example, a
DuckDB adapter can read the first signed 32-bit field of a descriptor with

```arvel
let fields = rt_borrow_i32(let address, let elements);
let n = rt_i32_len(let fields);
let first = rt_i32_get(let fields, let 0);
```

This example requires at least one element. Substitute the same type in all
three calls. Loads accept unaligned addresses and use native byte order.
The i32 reader sign-extends to i64. The other readers preserve the element
type. Borrow creation checks the byte-size multiplication and address range.
The verifier rejects a mismatched reader and catches direct use after
`pal_free` when it sees the same address value in the same basic block.
Aliases and paths across blocks still require caller lifetime discipline.

## Fusion and diagnostics

For two adjacent independent counts on the same borrow in a basic block,
the compiler emits one loop with two counters. It can skip integer literals
and unused debug declarations. A memory operation, a different slice, a
dependency, an active debug use or a control-flow boundary prevents fusion.
This optimization does not fuse arbitrary user-written loops.

Explicit `--target-cpu=x86-64-v3` and `x86-64-v4` builds select a 32-byte
SIMD loop with a bounded scalar tail. The portable path remains available
with the default target. Choose a target supported by the deployment CPU.

`--explain-scans` prints decisions for these count operations. In the example
the compiler fuses `count_separators`. It keeps `count_separate` as two scans
because the caller can pass different inputs. The [timing check](check.py)
passes the same data for both pointers and checks the result against Python.

`--no-alloc` and `--no-block` apply to library builds. The latter uses the
same conservative set of reviewed leaf calls and also rejects unclassified
arena and atomic operations. By default both inspect all lowered library bodies and
reject unknown external calls. They do not bound execution time, prove
progress, or cover loader activity, page faults, runtime traps, foreign
symbol replacement or the caller. A rejected operation may be harmless
but has no reviewed effect classification yet.

## Checking selected entry points

When a library also has setup code that allocates, use one `--effect-root`
per exported function that needs a check. For example, from the repository
root with a current release compiler on Linux, run

```sh
target/release/arvel build examples/byte-scans --release --lib --no-alloc --no-block \
    --effect-root count_separators --effect-root sum_i32 --out target/selected.so
```

The compiler follows direct calls from those two exports, including private
helpers, cross-package calls and cycles. An unclassified call fails with
a path from a selected export. The check visits every branch in each
reachable lowered body. It cannot determine whether a particular caller
will take a branch. Unrelated exports such as `count_separate` are still
built and remain unchecked unless reachable from a selected root.

Use exact exported symbol names. Private and missing roots are errors.
The option requires `--no-alloc` or `--no-block` and narrows both checks
when combined. Omit it to retain whole-library coverage.
