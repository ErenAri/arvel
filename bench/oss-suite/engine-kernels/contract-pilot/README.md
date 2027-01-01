# Experiment with shorter dot tails and an earlier repetition check

The [candidate](candidate.patch) dispatches four short dot tails with
constant lengths. The DoubleFast loop reads the repeat candidate before
the table writes and extracts the four input bytes from an existing
word. The default kernels remain unchanged.

Six randomized launches on an i5-9400F under Ubuntu WSL used CPU 2,
one warmup, 21 rounds per launch and the same stories260K
model fixture as the earlier scheduling test. The median of each
launch's percentage change relative to Control was positive for three
engines. A positive number means slower.

| Engine | Time change | Beats all four peers | Beats Control |
|---|---:|---:|---:|
| llama.cpp | +3.404% | 2/6 | 2/6 |
| DuckDB | +3.837% | 2/6 | 1/6 |
| Zstandard | +9.643% | 1/6 | 2/6 |
| Redis | -3.931% | 6/6 | 4/6 |

These exploratory launches had substantial variance, including variation
on unchanged code. Do not promote this candidate. The guard test passed
525,825 comparisons and 1,025 dot lengths. The codec check passed all
195 input and level pairs, including 1,429 blocks per replacement.

Use the [scheduling procedure](../scheduling/README.md) with 79926f1
as the unpatched control and apply the patch from the repository root
to the candidate. The pilot reused the existing pinned peers and stock
objects, using the local f4fa494 x86-64 compiler with x86-64-v3 flags.
Use seeds 1511 through 1516. Recompute the tables from the engine directory.

```sh
python3 report.py --with-control --double-fast contract-pilot/151?.csv
python3 regression.py --double-fast --limit-percent 10 contract-pilot/151?.csv
```
