# ARVEL V2-BOOTSTRAP-01 Gate Report (Full-Source 0/1 Bootstrap Part 1)

- **Gate:** `V2-BOOTSTRAP-01` (`Stage 0 hex0 -> Stage 1 arvel-asm -> Stage 2 arvel-min + V1 Reference Oracle Diff`)
- **Repository:** `https://github.com/ErenAri/arvel` (branch `main`)
- **Git Commit:** `31b4b56`
- **Live CI Run:** GitHub Actions Run **`49603555290`** — **100% GREEN** across all 3 jobs:
  - **`bootstrap-01-linux-elf`** (`ID 152753144259`, 1m2s): Pure 0/1 bootstrap (`hex0 -> arvel-asm -> arvel-min`, 0 external compilers/linkers/libc) + 12 `arvel-asm` unit tests + **28-program `BOOT == V1_ORACLE` differential matrix (0 divergences)** + Stage 2 native `struct` field R/W test (**29/29 PASS**)
  - **`windows-msvc-clang`** (`ID 152753144785`, 1m16s): `clippy -D warnings` + all 323 V1 workspace tests
  - **`linux-elf-tpde-mold`** (`ID 152753145116`, 3m7s): Live C++20 `TPDE-LLVM` + `mold` + 323 workspace tests + 1,030-program diff fuzzer + TSan stress gate (0 data races) + V1 benchmarks

---

## 1. Trusting-Trust Zero-External-Toolchain Verification

In `.github/workflows/ci.yml` (`bootstrap-01-linux-elf`), the **very first step** executes `sh bootstrap/build_bootstrap.sh /tmp/arvel_bootstrap_out` **BEFORE** Rust, Clang, or `mold` is installed on the `ubuntu-24.04` runner.
- **Zero external compilers, assemblers, linkers, or `libc` invoked:** Neither `gcc`, `clang`, `rustc`, `ld`, `mold`, `as`, `nasm`, `python`, nor `libc` is invoked anywhere in `bootstrap/seed_hex0.sh`, `bootstrap/build_bootstrap.sh`, `bootstrap/stage0/hex0.hex0`, `bootstrap/stage1/arvel-asm.hex0`, `bootstrap/stage2/arvel-min.asm`, or any Stage-2 compiled user binary.
- Every binary emitted by Stage 0, Stage 1, and Stage 2 is a standalone, static Linux x86-64 ELF64 executable using direct `syscall` instructions (`read=0`, `write=1`, `brk=12`, `exit=60`).

---

## 2. Stage 0 -> Stage 1 -> Stage 2 Binary Sizes, Build Times & Fixed-Point Proof

Verbatim output from GitHub Actions Run **`49603555290`** (`ID 152753144259`):

| Stage | Artifact | Source | Built By | Binary Size | Build Time (CI) |
| --- | --- | --- | --- | ---: | ---: |
| Stage 0 | `hex0` (`hex0_seed` / `gen1` / `gen2`) | `bootstrap/stage0/hex0.hex0` | POSIX `seed_hex0.sh` -> self | **256 bytes** (`<= 1024B` limit) | **52 ms** (all 3 gens) |
| Stage 1 | `arvel-asm` | `bootstrap/stage1/arvel-asm.hex0` | `hex0_gen2` | **11,422 bytes** | **33 ms** |
| Stage 2 | `arvel-min` | `bootstrap/stage2/arvel-min.asm` | `arvel-asm` | **14,127 bytes** | **2 ms** |
| **Total** | Full 0/1 Chain | Pure source (`hex0` -> `asm`) | Zero external tools | **25,805 bytes** | **87 ms** |

### Stage 0 Fixed-Point Self-Assembly SHA-256 Log (Verbatim CI)
```text
[Stage 0] hex0 size: 256 bytes (limit <= 1024 bytes) [time: 52 ms]
e4782a058855395070f016730b675432771983743dbfd7aebad951517bb09be4  /tmp/arvel_bootstrap_out/hex0_seed
e4782a058855395070f016730b675432771983743dbfd7aebad951517bb09be4  /tmp/arvel_bootstrap_out/hex0_gen1
e4782a058855395070f016730b675432771983743dbfd7aebad951517bb09be4  /tmp/arvel_bootstrap_out/hex0_gen2
[Stage 0] FIXED-POINT VERIFIED: sha256(hex0_seed) == sha256(hex0_gen1) == sha256(hex0_gen2)
```

### Stage 0 `hex0.hex0` Instruction Audit (256 bytes = 0x00..0xFF)
- `0x00..0x3F` (64B): ELF64 header (`ET_EXEC`, `EM_X86_64`, `e_entry = 0x400078`, `e_phoff = 64`, `e_phnum = 1`).
- `0x40..0x77` (56B): Single `PT_LOAD` (`PF_R|PF_W|PF_X`, `p_vaddr = 0x400000`, `p_filesz = p_memsz = 256`).
- `0x78..0xFF` (136B): Stack scratch `sub rsp, 16`, `read(0, rsp, 1)` loop, `#`/`;` line-comment skipper, `'0'..'9'` / `'A'..'F'` / `'a'..'f'` nibble accumulator (`r12` toggle, `r13` byte), `write(1, rsp, 1)` byte emitter, `exit(0)` on EOF.

---

## 3. Stage 1 `arvel-asm` Unit Test Results (12/12 PASS — Exceeds `>= 10` Gate)

Verbatim output from CI Run **`49603555290`**:
```text
=== arvel-asm Unit Tests: 12 passed, 0 failed ===
  [PASS] 01_hello_world (exit=0, out='Hello, ARVEL!')
  [PASS] 02_exit_code_42 (exit=42, out='')
  [PASS] 03_loop_sum_1_to_10 (exit=55, out='')
  [PASS] 04_recursive_fib_10 (exit=55, out='')
  [PASS] 05_forward_backward_jumps (exit=77, out='')
  [PASS] 06_alu_mul_div_mod (exit=16, out='')
  [PASS] 07_bitwise_and_shifts (exit=42, out='')
  [PASS] 08_memory_ld_st_all_widths (exit=63, out='')
  [PASS] 09_setcc_all_conditions (exit=6, out='')
  [PASS] 10_overflow_flag_jo (exit=101, out='')
  [PASS] 11_data_directives (exit=99, out='')
  [PASS] 12_indirect_callr (exit=88, out='')
```

---

## 4. Stage 2 `arvel-min` vs V1 Reference Oracle Differential Matrix (28/28 Bit-Exact + Struct Test = 29/29 PASS, 0 Divergences)

Every program `01`..`28` is valid ARVEL Spec 01/02/04 source compiled and executed through BOTH:
1. **0/1 Bootstrap Chain:** `arvel-min | arvel-asm -> prog_boot` (zero libc, direct Linux syscalls)
2. **V1 Reference Oracle:** `arvel build -> prog_v1` (Rust frontend + LLVM + `mold`)

| # | Program | Exit Code | Output (Bit-Exact `BOOT == V1_ORACLE`) | Category |
| --- | --- | ---: | --- | --- |
| 01 | `01_const_ret` | 0 | `0x000000000000002a` | Constant return |
| 02 | `02_arith_precedence` | 0 | `0x0000000000000025` | Precedence (`+ - * / %`) |
| 03 | `03_wrapping_arith` | 0 | `0x8000000000000000` | Wrapping `+%` / `-%` at `INT64_MAX` |
| 04 | `04_bitwise_shifts` | 0 | `0x00000000000000f5` | `& | ^ << >>` |
| 05 | `05_comparisons_short_circuit` | 0 | `0x0000000000000007` | Comparisons + short-circuit `&&`/`||` |
| 06 | `06_if_else_chain` | 0 | `0x000000000000012c` | Nested `if / else if / else` |
| 07 | `07_while_break_continue` | 0 | `0x000000000000009b` | `while` + `break` + `continue` |
| 08 | `08_loop_countdown` | 0 | `0x00000000000001f4` | `loop` + `+=` / `-=` |
| 09 | `09_fib_recursive` | 0 | `0x0000000000001a6d` | Recursive `fib(20) = 6765` |
| 10 | `10_ackermann` | 0 | `0x00000000000000fd` | Doubly-recursive `ack(3, 5) = 253` |
| 11 | `11_gcd_euclid` | 0 | `0x0000000000000015` | Recursive Euclidean GCD (`21`) |
| 12 | `12_prime_sieve_bump` | 0 | `0x00000000000000a8` | Sieve of Eratosthenes (`brk` bump alloc, 168 primes) |
| 13 | `13_bubblesort_bump` | 0 | `0x000000000000003f` | Bubblesort over 64 `i64` elements |
| 14 | `14_quicksort_bump` | 0 | `0x000000000001402f` | Recursive Quicksort over 128 `i64` elements |
| 15 | `15_binary_search` | 0 | `0x0000000000000059` | Binary search (`idx = 89`) |
| 16 | `16_fnv1a_hash` | 0 | `0x0000000000000000` | 256-byte buffer FNV-1a |
| 17 | `17_fnv1a_exact_64bit` | 0 | `0x02b4afe32b631483` | 64-bit FNV-1a with `*%` wrapping |
| 18 | `18_collatz_steps` | 0 | `0x00000000000020e2` | Collatz step sum `1..200` (`8418`) |
| 19 | `19_matrix_mul_4x4` | 0 | `0x0000000000000b3c` | 4x4 matrix multiply (`2876`) |
| 20 | `20_mini_lexer_tokenizer` | 0 | `0x0000000000000000` | Mini-lexer/tokenizer written in ARVEL-Min |
| 21 | `21_rpn_eval_stack` | 0 | `0x000000000000001e` | Stack-based RPN evaluator (`30`) |
| 22 | `22_crc_mix` | 0 | `0x000000000000fc35` | Bitwise CRC-16 checksum |
| 23 | `23_multi_arg_6params` | 0 | `0x00000000000003e4` | 6-parameter call ordering (`996`) |
| 24 | `24_trap_add_overflow` | **101** | *(trapped)* | Deterministic `ARVEL_EXIT_TRAP_OVERFLOW` |
| 25 | `25_trap_mul_overflow` | **101** | *(trapped)* | Deterministic `ARVEL_EXIT_TRAP_OVERFLOW` |
| 26 | `26_trap_div_by_zero` | **102** | *(trapped)* | Deterministic `ARVEL_EXIT_TRAP_DIV_ZERO` |
| 27 | `27_trap_mod_by_zero` | **102** | *(trapped)* | Deterministic `ARVEL_EXIT_TRAP_DIV_ZERO` |
| 28 | `28_trap_i64_min_div_neg1` | **101** | *(trapped)* | Deterministic `INT64_MIN / -1` overflow trap |
| 29 | `29_arvel_min_struct_field_rw` | 0 | `0x00000000000000aa` | Stage-2 native `Point { x, y }` literal + `p.x = ...` (`170`) |

**Result:** **`29 passed, 0 failed` (`0 divergences` across all 28 Oracle-compared programs).**

---

## 5. Architectural Readiness for `V2-BOOTSTRAP-02` (Stage 3 `arvel-self`)

`arvel-min` already provides every primitive needed to write Stage 3 (`arvel-self`) cleanly in pure ARVEL-Min:
- `rt_alloc` (`SYS_brk` bump allocator) + `rt_load_u8`/`rt_store_u8`/`rt_load_i64`/`rt_store_i64` for SoA token streams, AST slabs, symbol tables, and output ELF64 buffers;
- `rt_read_byte` / `rt_write_byte` for stdin/stdout streaming compiler I/O;
- Full control flow (`if`/`else if`/`else`, `while`, `loop`, `break`, `continue`, multi-arg recursion) and `struct` field access;
- Both wrapping (`+%`, `-%`, `*%`) and deterministic trapping (`+`, `-`, `*`, `/`, `%`) integer semantics.

**Gate Lock Respected:** `V2-BOOTSTRAP-02` remains strictly **LOCKED** pending Supervisor verdict on `V2-BOOTSTRAP-01`.
