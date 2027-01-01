# Internal engine measurements

**No consistent sweep.** Arvel placed first twice in Redis and once in
llama.cpp. DuckDB improved over the stock implementation in every run,
but a competing language was faster each time. The Zstandard replacement
was slower than stock in all three runs. Keep these integrations experimental.

## Wall time

Values are medians of three run medians, in microseconds per operation.
Lower is faster. The last column counts runs where Arvel's median strictly
beat stock and every other candidate. Each run has one warm-up and 21
timed samples per implementation, shuffled with seeds 111, 112 and 113.

| Engine | Stock | C | C++ | Rust | Zig | Arvel | Arvel first |
|---|---:|---:|---:|---:|---:|---:|---:|
| llama.cpp | 13052.29 | 12660.24 | 12342.79 | 12376.69 | 12539.52 | 12291.18 | 1/3 |
| DuckDB | 5622.03 | 4246.35 | 4418.28 | 4453.18 | 4405.44 | 4395.27 | 0/3 |
| Zstandard | 31328.36 | 35897.96 | 35311.24 | 32485.24 | 30205.89 | 35940.65 | 0/3 |
| Redis | 840.97 | 646.90 | 585.19 | 577.37 | 638.72 | 538.08 | 2/3 |

* **Redis** had the clearest gain. Arvel used 36.0% less time than stock
  and 6.8% less than Rust in the summary. The server-side result below
  shows that the gain also appeared inside the command.
* **llama.cpp** was 0.42% below C++ in the summary. The first-place
  implementation changed each run. This is too close to claim a reliable lead.
* **DuckDB** used 21.8% less time than stock. C was 3.4% faster than Arvel.
* **Zstandard** took 14.7% longer than stock. The modified path pays a
  cross-library call for long-match candidates, while stock can inline the
  entire match loop. This comparison does not isolate the cost of that call.

## CPU and server timing

The first three rows show process CPU microseconds for the operation.
Redis reports server command microseconds from the change in
`INFO commandstats`, divided by five commands per sample. These are
whole operation timings and include other engine work.

| Engine | Stock | C | C++ | Rust | Zig | Arvel | Arvel first |
|---|---:|---:|---:|---:|---:|---:|---:|
| llama.cpp | 13057.00 | 12663.80 | 12348.30 | 12384.00 | 12543.90 | 12299.60 | 1/3 |
| DuckDB | 5633.30 | 4257.80 | 4430.20 | 4461.40 | 4420.20 | 4412.90 | 0/3 |
| Zstandard | 31336.10 | 35902.70 | 35325.00 | 32490.90 | 30213.80 | 35952.60 | 0/3 |
| Redis | 692.20 | 487.80 | 430.80 | 436.40 | 484.80 | 410.20 | 2/3 |

## Scope and checks

* Intel Core i5-9400F under Ubuntu WSL2, logical CPU 2, Linux 6.6.87.2.
  The machine was shared. For example, Arvel Redis medians ranged from
  436 to 2,647 µs. Neither a ranking nor small percentage differences
  establish significance on this host.
* Python 3.12, Clang and Clang++ 18.1.3, Rust 1.100.0, Zig 0.14.1, local
  Arvel release build targeting x86-64-v3. See [build instructions](README.md)
  for the pinned packages, kernel boundaries and stock dispatch paths.
* The tiny stories model produced 128×512 logits. Each replacement handled
  40,960 single-row float32 dot products per evaluation. Every logit matched
  stock bit for bit. This does not cover quantized or half-precision inference.
* The other engines used 5,170,146 bytes of Redis C source excluding the
  patched bitops file, SHA-256
  `b2e6a490b1e8fa3581f1c486c1b504d33bd3b2c50053f7645a2a40916c3ec356`.
  DuckDB returned 5,049 positions. Compression made 69,939 calls to the
  long-match function. Redis ran five full-key bit counts per sample.
* All timed non-stock checks passed without fallback. In the logs, stock
  GGML dispatches appear as fallbacks by design. Redis calls are verified
  through command counts plus the kernel-entry marker, not an in-process
  Python counter.
* A separate correctness run in a fresh process without the bridge matched
  the Arvel process. The SHA-256 of the logits was
  `9b09a91fd6782533a5a16ea188ce93e305070f1a9b73407320472aa45f101fd9`.
  The SHA-256 of the Python string representation of the ordered DuckDB
  result was `12844136aba3c18c249f22d63b4cd97e0badc6c462d793c24b80210f4abb3f25`.
* These results apply to the selected model, query, level-3 compression
  corpus and bit-count command. They do not predict other workloads.

Audit the [first](measurements/run1.csv), [second](measurements/run2.csv)
and [third](measurements/run3.csv) raw logs with `report.py`.
