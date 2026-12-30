# Resource contracts on the development branch

Run a full `arvel build` to enforce these attributes. Editor diagnostics,
`check`, the edit benchmark and the separate bootstrap compiler do not
establish these guarantees. Put attributes on top-level API declarations
or implementations. Requirements accumulate and the smallest byte limit wins.

```arvel
api module demo::math;
@no_alloc @no_block @no_hidden_copy @max_stack(256)
pub fn increment(let n: i64) -> i64;
```

```arvel
impl module demo::math;
fn increment(let n: i64) -> i64 { return n +% 1; }
```

## Lowered code

The [checker](../crates/arvel-cli/src/contracts.rs) follows direct calls
through private helpers, recursive cycles and exported definitions in
other packages. Failures include a path from a checked function. Unknown
foreign calls fail even if their names suggest that they are pure. The
trusted intrinsic list covers selected memory, scalar, slice and SIMD
operations. Changes to their runtime implementations require a fresh audit.

* `@no_alloc` rejects arena creation and insertion, explicit allocation calls
  and calls outside the trusted set without a checked body.
* `@no_block` additionally rejects unclassified synchronization and arena
  operations. This gives no latency bound or scheduling guarantee.
* `@no_hidden_copy` rejects implicit aggregate returns through `__sret` and
  arena element insertion. Explicit `pal_memcpy` remains visible and allowed.
  This limited check cannot rule out moves, spills or backend helper calls.

The library flags `--no-alloc` and `--no-block` still select all lowered
bodies unless narrowed by [effect roots](../examples/byte-scans/README.md).
An effect root never disables a source annotation.

## Linux x86-64 object checks

Use Clang and GNU objdump. The [object checker](../crates/arvel-cli/src/contracts/machine.rs)
examines compiler output before linking. It cannot account for later link
transformations, signal handlers or other threads. Missing required evidence
fails the build, including a required symbol removed by inlining.

| Attribute | Required evidence |
| --- | --- |
| `@max_frame(N)` | Clang reports static stack usage of at most N bytes for this function. Excludes callees and may exclude red-zone storage. |
| `@max_stack(N)` | For each reachable function add its static usage, 128 bytes for the SysV red zone, eight bytes for the incoming return address and the maximum bound of its callees. The entry bound must fit N. |

The stack checker accepts direct branches within a function and resolved
direct calls in the same object. It reads GNU objdump relocations so a
placeholder address cannot count as a known target. It rejects indirect
transfers, cross-symbol jumps, relocation-dependent calls, recursive call
cycles, dynamic or missing frames and unresolved targets. The checker
limits uncached descent to 256 functions. LLVM can inline a call or turn
tail recursion into a local loop before inspection. Only the resulting
machine code contributes to the bound. Stack usage remains specific to
the pre-link SysV object.
| `@require_vectorization` | Arvel recognized a vector scan or LLVM reported a vectorized loop, and the same symbol contains at least one supported packed instruction. This tests function-level evidence. It cannot identify which loop produced the instruction or guarantee a speedup. |

Use plain unsigned decimal byte counts. A vector failure distinguishes
a missing symbol, missing packed instructions and missing compiler evidence.
When available, the diagnostic lists LLVM loop-vectorizer remark names
for that function. For more detail, inspect
`--explain-scans` and the optimization records from a build without that
requirement. The opcode list covers a subset of AVX operations.

## Reproduce a report

From the repository root with a fresh output directory name, run

```sh
cargo build --locked --release -p arvel-cli
target/release/arvel build examples/byte-scans --lib --release \
  --target-cpu=x86-64-v3 --no-alloc --no-block \
  --resource-report target/scan-resources --out target/scans.so
cargo test --locked --release -p arvel-cli --test v5_perf_breakthrough_suite contracts
```

`functions.tsv` schema 1 has one row per lowered function. Use the header
to locate fields. `NA` means unavailable. The accompanying `.asm` and
`.opt.yaml` files preserve the disassembly and compiler remarks.

* `frame_bytes` comes from Clang. Instruction, RSP reference and packed
  operation counts are static disassembly counts, including possible padding.
  Stack references alone cannot identify spills.
* Spills, reloads, folded operations and virtual copies come from LLVM
  register allocation remarks. These counts do not measure runtime traffic.
* The scan and loop flags describe compiler decisions. The aggregate return
  flag, memcpy calls, arena allocation sites and direct callees describe
  lowered code, before backend optimization. Inspect callees for runtime
  allocation calls. Counts are local to each function.

`sites.tsv` schema 1 lists individual canonical IR operations by module,
function, block ID and zero-based instruction index within the block.
It identifies arena creation, insertion, selected runtime allocation calls,
explicit `pal_memcpy` and the implicit aggregate return parameter. The
parameter has no instruction index. These are potential sites, including
operations that later optimization can remove. This list does not estimate
bytes moved or classify arbitrary foreign allocators.

In one WSL x86-64 run with Clang 18 and the flags above, `count_separators`
had a 40-byte static frame. Replacing the input with
`bench/oss-suite/engine-kernels/arvel` gave eight bytes for `engine_dot`.
With `bench/oss-suite/engine-kernels/dfast/arvel`, `arvel_double_fast`
had a 184-byte frame, 21 spills and one folded spill. These observations
are compiler-specific and provide no comparative timing evidence.

## Memory boundaries

The canonical verifier checks borrow lifetimes even when a source
contract fails. A valid borrow alone cannot establish the extent or
lifetime of storage addressed by an integer.

For raw loads, stores, scans and copies, the caller must keep each address
live for the entire access, supply readable or writable storage of the
full byte length, avoid address and length overflow, prevent conflicting
concurrent accesses and keep memcpy ranges disjoint. Resource annotations
cannot validate these conditions or transfer ownership across a C call.

Typed frozen pins rely on the semantic checker for arena identity,
exclusivity and non-escape. The native runtime checks the generation when
pinning. Native word reads check index, liveness and width and permit
unaligned storage. Raw pins carry only a slot index. C callers must use
the original live arena and keep it frozen until the last read. A recycled
slot at the same index can otherwise designate another object.

A native arena has one owner. Finish all writers before publishing it
to readers. Join the readers before inserting, removing, writing or
dropping. An element pointer expires at removal, growth or drop. The
insertion API can copy from a live slot in the same arena even during
growth. Reacquire the pointer after insertion. Two mutable output cells
must be distinct, writable and outside the arena. Native calls cannot
prove the lifetime of arbitrary input pointers or enforce synchronization.
The [sanitizer fixture](../runtime/arena_ownership_test.c) covers growth,
reader handoff and reuse. It does not prove freedom from races in clients.

```sh
cargo test --locked --release -p arvel-sema --test sema_suite
cargo test --locked --release -p arvel-llvm-bridge c_arena_validates_slots
cargo test --locked --release -p arvel-cli --test v5_perf_breakthrough_suite arena_word_and_pin
cargo run --locked --release -p arvel-fuzz -- --count 1000 --traps 30 --seed 91730641
```

The differential runner cycles through ten trap patterns, varying slot
widths for the arena cases. It saves failing API and implementation pairs
in `ARVEL_FUZZ_FAILURES` or the system temporary directory under
`arvel_fuzz_failures`. The directory name includes the decimal seed, batch
or trap index and process ID. Rerun with the original seed and counts
to reconstruct the batch driver. CI uploads the inputs on a reported
failure. For runtime disagreements the runner also tries deleting one
program at a time and replaying both tiers. It keeps a smaller batch
under a separate `-reduced` name when the exit codes, output comparison
and first differing ID still match. This leaves individual programs,
compilation failures and trap cases intact.

## Native boundaries

For stable ABI records composed entirely of fixed-width scalar fields,
generated C11 and C++11 headers assert size, alignment and every offset
against the ABI legalizer. The native probe checks a mixed-width record
and requires forced one-byte packing to fail. Earlier C dialects, nested
records and pointer-sized fields do not receive these assertions.

Use `@packed` on an API integer record to specify byte alignment and
declaration order. Fields must be i8, u8, i16, u16, i32, u32, i64 or u64.
Field writes take the low bits, signed reads sign-extend and unsigned
reads zero-extend. The target determines byte order. The compiler uses
unaligned loads and stores. Private stack temporaries round up to whole
words for internal copies. Their padding is outside the wire layout.
Do not serialize the stack allocation or assume a C calling convention
for aggregate arguments or returns. The header generator rejects direct
packed parameters and returns. The [native fixture](../bench/native-probe/operators)
checks a 15-byte record with offsets 0, 1, 5 and 7.


Freestanding code has two fixed inline assembly operations. Both take no
operands and return zero. `rt_io_fence()` issues a side-effecting ARM
DSB SY or RV64 FENCE IORW, IORW with a memory clobber. `rt_cpu_relax()`
issues ARM YIELD or RV64 NOP with no clobbers or ordering guarantee.
Shared reads use acquire
ordering and fetch-add uses acquire-release ordering on aligned
64-bit coherent memory on RV64 and ARM64.

### Inline assembly in freestanding modules

The full CLI supports one integer output and up to six i64 inputs on
RV64 and ARM64. The [boot probe](../examples/system-kernel/inline/add.arvel.impl)
uses the same instruction on both targets.

```arvel
return rt_asm_i64(let "add $0, $1, $2", let "=&r,r,r,~{memory}", let x, let y);
```

The first two arguments must be printable ASCII literals without quotes or
backslashes in their values. Use $0 for the output and $1 through $6 for
inputs. The output constraint is =r or early-clobber =&r. Every input
requires r. All operands must appear in the template. Optional trailing
clobbers are ~{memory}, ARM64 ~{cc}, ~{x9} through ~{x11}, or RV64
~{t0} through ~{t2}. See [LLVM assembler constraints](https://llvm.org/docs/LangRef.html#inline-assembler-expressions).

Assembly is trusted code. The author must preserve the stack, control flow,
ABI and undeclared registers, assign the output on every path, and declare
all side effects. The compiler checks the operand list and emits LLVM
sideeffect assembly. The assembler checks instruction syntax. Neither
proves the body obeys its declarations. Keep this code outside certified
resource roots. Opaque assembly fails the --no-alloc probe in CI.
