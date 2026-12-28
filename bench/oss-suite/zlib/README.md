# Running Arvel inside zlib

The harness links the system's static zlib archive and uses GNU ld's
`--wrap=adler32` to switch between its original checksum and an Arvel shared
library. Both paths run the same zlib compression and decompression code.
The original archive stays unchanged.

## Reproduce

Use Linux x86-64-v3 (including WSL) with Rust, Clang, mold, a C compiler,
GNU binutils and zlib development files (`zlib1g-dev` on Ubuntu).
Run from the repository root.

```sh
cargo build --release -p arvel-cli
bash bench/oss-suite/zlib/run.sh
bash bench/oss-suite/zlib/run.sh /usr/bin/bash
```

Set `ARVEL` to select another compiler binary. The optional input must be
a nonempty file up to 64 MiB. Relative paths resolve from the repository root.
The script prints the input hash because line endings and binary versions vary.

The test checks zero, all-255 and patterned data at 32 alignments, lengths
0–128, boundaries around 5552 and 65536 bytes, and incremental updates.
It verifies that zlib invokes the wrapper in both directions, produces
identical compressed bytes at level 6, recovers the input, and rejects a
damaged checksum. A zlib build that bypasses the wrapper fails the test.

## Local measurements

Intel Core i5-9400F, Ubuntu under WSL, zlib 1.3, GCC 13.3 harness, Clang 18.1.3
and Arvel release targeting x86-64-v3. Each invocation alternates execution
order across nine timed batches and reports median microseconds per call.
The table gives original time divided by time with Arvel. File I/O is excluded.

| Input | Adler-32 | compress2 | uncompress |
| --- | ---: | ---: | ---: |
| Compiler source, initial run | 6.182× | 1.031× | 1.092× |
| Compiler source, repeat 1 | 2.282× | 1.012× | 1.099× |
| Repeat 2 | 2.369× | 1.043× | 1.105× |
| Repeat 3 | 2.352× | 1.012× | 1.126× |
| Repeat 4 | 2.224× | 1.028× | 1.088× |
| Repeat 5 | 2.320× | 1.013× | 1.091× |
| Bash executable, one run | 2.325× | 1.005× | 1.069× |

The default input was `crates/arvel-llvm-bridge/src/llvm_ir.rs` (125,468 bytes,
SHA-256 `327db331888e87c1fcdeaba21d91d5f342ef9d63d6c6b359494507279683f6a9`).
Bash was 1,446,024 bytes (SHA-256
`bc5945feb8bd26203ebfafea5ce1878bb2e32cb8fb50ab7ae395cfb1e1aaaef1`).

The first stock checksum took 110.49 µs versus 38.68–39.85 µs on repeat
runs. Its cause is unknown. The five repeats give a median ratio of
2.32× for the checksum and 1.099× for decompression. Compression differences
are small enough to treat as inconclusive. This compares a SIMD implementation
with the installed zlib build. It does not isolate language effects or
establish performance against other optimized libraries or CPUs.
