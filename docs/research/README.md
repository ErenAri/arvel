# Arvel systems research index

[Working closer to the hardware](native-loops.md) connects measured instruction
costs, disassembly and replay of actual engine calls to the scheduling trials.

The [four-engine follow-up](../../bench/oss-suite/engine-kernels/followup/README.md)
tests the first read-only buffer views and a compiler check for heap operations.
The original measurements below predate those changes. The notes summarize selected
papers and compiler documentation. Firecrawl Local retrieved the arXiv abstract
pages for the follow-up. These summaries do not constitute a full-text corpus.

Search these notes offline with `python docs/research/search.py SIMD` or `python docs/research/search.py Redis AVX2`. Use `python docs/research/search.py --rounds` to reproduce the counts below from the [engine logs](../../bench/oss-suite/engine-kernels/measurements/).

| Engine | Arvel faster than stock | Arvel faster than all five alternatives |
|---|---:|---:|
| Redis | 55/63 | 26/63 |
| DuckDB | 52/63 | 14/63 |
| llama.cpp | 44/63 | 12/63 |
| Zstandard | 15/63 | 6/63 |

The [original report](../../bench/oss-suite/engine-kernels/RESULTS.md) compares medians. Here a win means a lower elapsed time per operation within the same randomized round. The 63 rounds are nested in three runs on one shared WSL machine. Treat these as descriptive counts. They are not independent replications or a probability of winning on another machine.

Public source pages were retrieved through a loopback Firecrawl instance. This is a curated index of eight papers and one comparator document. It stores citations and engineering notes, not full texts. The proposed experiments below are Arvel-specific hypotheses. Paper results do not transfer automatically.

## Measuring performance

[**Rigorous Benchmarking in Reasonable Time**](https://kar.kent.ac.uk/33611/) · Tomas Kalibera and Richard Jones · ISMM 2013 · [full text](https://kar.kent.ac.uk/33611/45/p63-kaliber.pdf)

The authors separate sources of timing variation and use repetition at multiple levels to estimate uncertainty. For Arvel, measure variance across independent builds and fresh processes before buying more repetitions inside one process. Report paired time ratios and uncertainty by machine, including regression cases. Freeze workloads and comparison rules before tuning. Use held-out inputs and retain every run.

## Memory safety at the C boundary

[**RustBelt: Securing the Foundations of the Rust Programming Language**](https://plv.mpi-sws.org/rustbelt/popl18/) · Ralf Jung, Jacques-Henri Jourdan, Robbert Krebbers and Derek Dreyer · POPL 2018

RustBelt formalizes a Rust subset and studies the obligations of libraries that use unsafe operations internally. Arvel's [kernel API](../../bench/oss-suite/engine-kernels/arvel/kernels.arvel.api) passes addresses and lengths as independent integers. Define validity, lifetime, alignment, exclusivity and bounds for borrowed buffers. Keep pointer conversion in an explicit trusted adapter. Test use after release, aliasing and out-of-bounds tails. A wrapper cannot prove the foreign caller supplied valid memory.

## Allocation and blocking effects

[Verified Low-Level Programming Embedded in F*](https://arxiv.org/abs/1703.00053)
motivates explicit memory operations. Arvel's first step is a much narrower
library build check. `--no-alloc` examines lowered library bodies, rejects
unclassified calls and permits an enumerated set of reviewed leaves.
It provides no lifetime proof, blocking guarantee or bound on stack usage.
The Redis and DuckDB kernels now pair address and length in a read-only
`BorrowedBytes` parameter. The foreign caller must still supply valid storage.

[**Clang Function Effect Analysis**](https://clang.llvm.org/docs/FunctionEffectAnalysis.html) · LLVM project · compiler documentation, not a research paper

Clang already supports analysis of nonallocating and nonblocking functions, including constraints on indirect calls. Benchmark against that capability. For Arvel, carry effect summaries in public interfaces. In strict mode reject unknown effects, including unannotated foreign calls. Test nested calls, callbacks, destructors and error paths. Distinguish verified Arvel code from trusted foreign declarations. Neither annotation bounds execution time or proves a deadline.

## Allocation reuse

[**Perceus: Garbage Free Reference Counting with Reuse**](https://www.microsoft.com/en-us/research/publication/perceus-garbage-free-reference-counting-with-reuse/) · Alex Reinking, Ningning Xie, Leonardo de Moura and Daan Leijen · extended version of PLDI 2021

Perceus studies precise reference counting and storage reuse in a functional language. For Arvel, compare reuse and fresh allocation on a consumed tree or buffer, measuring allocations and peak bytes. Require evidence of unique ownership before reuse. This work does not establish the safety of Arvel's allocator or shared references.

## Redis bit counting

The [first Redis experiment](../../bench/oss-suite/engine-kernels/redis-results/README.md)
compares Arvel's new block reduction with its previous loop and matched AVX2 C.
The largest input needs replication. Typed borrowing and effect checks remain open.

[**Faster Population Counts Using AVX2 Instructions**](https://arxiv.org/abs/1611.07612) · Wojciech Muła, Nathan Kurz and Daniel Lemire · arXiv version · [algorithm and experiments](https://arxiv.org/pdf/1611.07612)

The paper compares scalar population counts and vector approaches including Harley–Seal. Compare explicit AVX2 Harley–Seal with the current LLVM-vectorized loop and scalar POPCNT. Sweep tiny through cache-exceeding bitmaps, offset ranges, density and alignment. Inspect generated instructions and measure both Redis command time and socket latency. Pick dispatch thresholds on training data only.

## DuckDB substring search

The [eight-string replication and priorities](../../bench/oss-suite/engine-kernels/duck-search/README.md)
found that Arvel led stock in 24/24 run medians and led every alternative
in 8/24. The next experiment should vary the unit of work from a single
string to a batch while keeping the search algorithm constant.

## Batch processing and query fusion

The [DuckDB batch trial](../../bench/oss-suite/engine-kernels/batch-results/README.md)
reduced dispatch from 5,049 calls to three. Packing descriptors had mixed
results. Borrowing the native layout led 6/24 key/run medians. The separate
[two-count scan](../../examples/byte-scans/README.md) provides a narrower
case where a shared input permits automatic fusion.

[Building Efficient Query Engines in a High-Level Language](https://arxiv.org/abs/1612.05566)
explores whole-query generation and data layout. [Push vs. Pull-Based Loop
Fusion in Query Engines](https://arxiv.org/abs/1610.09166) relates query
pipelines to removing intermediate collections. Test batching and fusion
independently so their effects can be distinguished. Neither paper predicts
an Arvel speedup. Use [DuckDB's execution formats](https://duckdb.org/docs/current/internals/vector)
to design tests for flat, constant and dictionary inputs and the
[upstream benchmark suite](https://duckdb.org/docs/current/dev/benchmark)
to look for regressions.

[Tell-Tale Tail Latencies](https://arxiv.org/abs/2107.11607) motivates
recording individual response times under load. The current single-client
Redis batch averages cannot answer a p99 latency question.

Before extending pointer lowering, audit the [LLVM argument attribute
contracts](https://llvm.org/docs/LangRef.html#parameter-attributes).
In particular, check the aliasing rules for locations written during a
call. A read-only view alone cannot establish disjoint writable storage.

[Technology Beats Algorithms (in Exact String Matching)](https://arxiv.org/abs/1612.01506)
motivates ordering comparisons by selectivity. The Arvel experiment tries
the penultimate byte for a final space, control byte or repeated endpoint.
This cheap heuristic does not estimate frequencies. Differential tests cover
false positives, binary needles and overlapping final vectors. A broader
corpus is needed to test whether the heuristic generalizes.

[**Fast Packed String Matching for Short Patterns**](https://arxiv.org/abs/1209.6449) · Simone Faro and M. Oğuzhan Külekci · arXiv version

The paper studies short-pattern matching with packed SIMD instructions. Compare that strategy with Arvel's first/last-byte filtering, especially when many candidates survive. Sweep needle lengths, repetitive inputs, misses, UTF-8 and page boundaries. Check every SQL position and count candidate verifications. One seven-byte needle cannot establish general superiority.

## llama.cpp numeric correctness

[uiCA](https://arxiv.org/abs/2107.14210) studies basic-block throughput
prediction on Intel CPUs. Use instruction counts to form a hypothesis,
then time the surrounding application. The [decode trials](../../bench/oss-suite/engine-kernels/focus/README.md)
compare normal LLVM unrolling with a smaller loop that preserves all four
accumulation chains. The smaller loop lost most paired comparisons.

[Not All Dot Products Are Equal](https://arxiv.org/abs/2612.26952) examines
quantized GPU inference. It motivates an output check, without predicting CPU
speed. The CPU trial specializes one- and two-block rows, preserving the
four FMA chains and ordered reduction. Compare all output logit bytes.

[**LifeJacket: Verifying precise floating-point optimizations in LLVM**](https://arxiv.org/abs/1603.09290) · Andres Nötzli and Fraser Brown · arXiv version

The authors use automated reasoning to check LLVM floating-point rewrites. Document the contraction and addition order that each Arvel intrinsic promises. Exercise cancellation, signed zeros, subnormal values, infinities and NaN handling as well as the 172-element model path. Separate strict and relaxed arithmetic tests. Exact logits on one prompt are useful regression evidence, not a general proof.

## Zstandard and cross-module inlining

The [cross-language experiment](../../bench/oss-suite/engine-kernels/focus/README.md)
compares the bridge, direct calls and whole-function LLVM IR inlining.
It uses llvm-link on individual hot compilation units. ThinLTO motivated
the experiment, and its scalability claims do not apply to this build.

[Faster Longest Common Extension Queries in Strings over General Alphabets](https://arxiv.org/abs/1602.00447)
studies repeated prefix queries. Its indexing assumptions differ from an
online compressor. We tried an eight-byte rejection before entering the SIMD
loop. It lost all three run medians against the earlier kernel. The next
version moves the first 32-byte comparison outside the loop. Both versions
must produce identical compressed bytes and pass decompression.

[**ThinLTO: Scalable and incremental LTO**](https://research.google/pubs/thinlto-scalable-and-incremental-lto/) · Teresa Johnson, Mehdi Amini and Xinliang David Li · Google Research publication record

ThinLTO provides a model for importing functions across compilation units. The current Zstandard benchmark contrasts an inline stock loop with a dynamically dispatched replacement. First run the same C algorithm inline and through the bridge. Then compare C and Arvel using equivalent direct calls and compatible link-time optimization. Verify actual inlining in assembly, compare compressed bytes and measure binary size. Until then, the cause of the regression remains open.

## Portable kernel scheduling

[**Exo 2: Growing a Scheduling Language**](https://arxiv.org/abs/2411.07211) · Yuka Ikarashi et al. · [ASPLOS 2025 publication record](https://dspace.mit.edu/entities/publication/a69989d9-d724-44a9-828b-5a0d0191ca8f)

Exo 2 explores programmable transformations for high-performance kernels. Prototype one scalar reference plus explicit schedules for tiling and vectorization. Check legality and output equivalence before comparing AVX2 and ARM NEON. Measure tuning effort and compile time too. A fixed vector width tuned for one processor is insufficient evidence for portability.
