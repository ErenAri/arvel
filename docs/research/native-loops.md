# Working closer to the hardware

The [scheduling trials](../../bench/oss-suite/engine-kernels/metal-results/README.md)
ran in user space on an Intel Core i5-9400F under WSL. The goal here is to
understand the instructions between function entry and return. This work
does not establish that Arvel can boot on a board without an operating system.

## Follow the data dependencies

Local Firecrawl retrieved the Coffee Lake instruction measurements from
uops.info. The register form of [packed FP32 FMA](https://uops.info/html-instr/VFMADD231PS_YMM_YMM_YMM.html)
has four cycles of accumulator latency and measured throughput of 0.5
cycles per instruction. These figures describe different limits. A chain of
dependent updates waits for its previous result. Independent chains can
overlap, subject to loads, available execution units and register pressure.
The figures do not predict the speed of the memory-operand form in a real loop.

The [dot kernel](../../bench/oss-suite/engine-kernels/arvel/kernels.arvel.impl)
retains the four independent accumulators and the engine's reduction order.
Splitting them into eight would change rounding. Its ordered tail runs four
independent multiplies at once and adds the results sequentially. Repeating
the loop body four times did not break that dependency. Disabling that
unroll and removing separate 32- and 64-element implementations reduced
the measured engine_dot symbol from 999 to 503 bytes. Check the actual
binary with `nm -S` and `objdump -d --disassemble=engine_dot`.

For Zstandard, [VPMOVMSKB](https://uops.info/html-instr/VPMOVMSKB_R32_YMM.html)
extracts the byte comparison mask. On mismatch, inversion followed by
[TZCNT](https://uops.info/html-instr/TZCNT_R64_R64.html) finds the first
unequal byte. Of 69,939 calls, 62,567 ended inside the first 32 bytes.
In the final binary that path falls through both conditional branches.
The engine passes two readable ranges. The native adapter checks the
length before the first load and validates borrowed slices for the rest.
Callers must honor the raw pointer contract.

## Inspect a path instead of counting source operations

Run this on the Linux x86-64-v3 build. Check the printed assembly first.
The extraction assumes the first return still belongs to the first-vector
mismatch path. Internal labels and block order can change across compilers.

```sh
objdump -d --no-show-raw-insn --disassemble=engine_prefix "$work/Arvel.so" |
  awk '/<engine_prefix>:/ {copy=1;next} copy {
    sub(/^.*:\t/,""); sub(/[0-9a-f]+ <engine_prefix.*>/,".Lother")
    print; if ($1=="ret") exit
  }' > "$work/early.s"
cat "$work/early.s"
llvm-mca-18 -mcpu=skylake -iterations=100 "$work/early.s"
```

The recorded build had 13 instructions along that path. The Skylake model
estimated 3.7 cycles of reciprocal block throughput. This is a static
estimate under the [LLVM MCA model](https://llvm.org/docs/CommandGuide/llvm-mca.html).
It excludes the real mix of branches, misses and caller work. Use the
paired replay and full application timings to decide what to ship.

## Measured counters and next experiment

The [replay counter logs](../../bench/oss-suite/engine-kernels/metal-results/README.md#hardware-counters)
show fewer retired instructions and cycles per call for both kernels
in the Linux guest. First-mismatch branch misses hardly changed.

Use a physical Linux host with hardware counters available. Record cycles,
retired instructions, branch misses and cache misses for the same input
and CPU affinity. Measure both the compressor and the isolated prefix
replay. If the prefix consumes a small fraction of compression time, profile
match selection and sequence encoding before spending more effort on that
loop. For a future freestanding target, separately verify the object file's
undefined symbols, startup, trap handling, memory layout and target ISA.
