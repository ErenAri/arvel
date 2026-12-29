#!/bin/sh
# =============================================================================
# ARVEL V2-BOOTSTRAP-02 Stage 3 Conformance, Safety & V1 Oracle Suite (52 Tests)
#   - 32 Positive Execution & Runtime-Trap Programs (`arvel_self_gen2 == V1_ORACLE`)
#     including non-zero 64-bit checksums, 64-bit generational Arena[T] + ABA +
#     freeze/PinnedHandle, saturating arith (+| -| *|), and traps 101/102/103
#   - 2 Stage-3 Syntax Tests (enum + match, Spec 01 Point.{ x, y } struct R/W)
#   - 18 Negative Static Safety, Contract & Syntax Rejection Tests
#     (E-SYN-001, E-SYN-002, E-SYN-004, E-SYN-005, E-MOD-001,
#      E-MEM-001, E-MEM-003, E-MEM-008)
# =============================================================================
set -eu

BOOT_DIR="${1:-/tmp/arvel_boot3}"
ARVEL_CLI="${2:-}"
TMP_DIR="${3:-/tmp/arvel_stage3_tests}"
mkdir -p "$TMP_DIR"

ARVEL_SELF="$BOOT_DIR/arvel_self_gen2"

POS_PASS=0
POS_FAIL=0
NEG_PASS=0
NEG_FAIL=0

run_pos_diff() {
    NAME="$1"
    EXP_EXIT="$2"
    CHECK_V1="$3"
    PDIR="$TMP_DIR/pos_$NAME"
    mkdir -p "$PDIR"
    API_FILE="$PDIR/mod.arvel.api"
    IMPL_FILE="$PDIR/mod.arvel.impl"

    cat > "$IMPL_FILE"
    MOD_LINE=$(head -n 1 "$IMPL_FILE" | sed 's/^impl /api /')
    cat > "$API_FILE" << EOF
$MOD_LINE
pub fn main() -> i64;
EOF

    # 1. Direct native ELF64 compilation via Stage 3 `arvel_self_gen2` (zero assembler/linker/libc!)
    if ! "$ARVEL_SELF" < "$IMPL_FILE" > "$PDIR/prog_self" 2> "$PDIR/self_err.log"; then
        echo "  [FAIL] $NAME (arvel_self_gen2 failed: $(cat "$PDIR/self_err.log"))"
        POS_FAIL=$((POS_FAIL + 1))
        return
    fi
    chmod +x "$PDIR/prog_self"
    set +e
    SELF_OUT=$("$PDIR/prog_self")
    SELF_EC=$?
    set -e

    if [ "$SELF_EC" -ne "$EXP_EXIT" ]; then
        echo "  [FAIL] $NAME (arvel_self_gen2 exit=$SELF_EC, expected $EXP_EXIT)"
        POS_FAIL=$((POS_FAIL + 1))
        return
    fi

    # 2. If V1 Reference Oracle provided and CHECK_V1=1, compile & verify bit-exact parity!
    if [ -n "$ARVEL_CLI" ] && [ "$CHECK_V1" -eq 1 ]; then
        if ! "$ARVEL_CLI" build "$PDIR" --tier1 --out "$PDIR/prog_v1" > "$PDIR/v1_build.log" 2>&1; then
            echo "  [FAIL] $NAME (V1 Reference Oracle 'arvel build' failed!)"
            cat "$PDIR/v1_build.log"
            POS_FAIL=$((POS_FAIL + 1))
            return
        fi
        set +e
        V1_OUT=$("$PDIR/prog_v1")
        V1_EC=$?
        set -e
        if [ "$SELF_EC" -ne "$V1_EC" ] || [ "$SELF_OUT" != "$V1_OUT" ]; then
            echo "  [DIVERGENCE] $NAME: SELF(exit=$SELF_EC out='$SELF_OUT') != V1_ORACLE(exit=$V1_EC out='$V1_OUT')"
            POS_FAIL=$((POS_FAIL + 1))
            return
        fi
        echo "  [PASS] $NAME (exit=$SELF_EC, out='$SELF_OUT', SELF_GEN2 == V1_ORACLE)"
    else
        echo "  [PASS] $NAME (exit=$SELF_EC, out='$SELF_OUT')"
    fi
    POS_PASS=$((POS_PASS + 1))
}

run_neg_reject() {
    NAME="$1"
    EXP_CODE="$2"
    PDIR="$TMP_DIR/neg_$NAME"
    mkdir -p "$PDIR"
    SRC="$PDIR/bad.arvel.impl"
    cat > "$SRC"
    set +e
    "$ARVEL_SELF" < "$SRC" > "$PDIR/out.bin" 2> "$PDIR/err.log"
    EC=$?
    set -e
    ERR=$(cat "$PDIR/err.log" | tr -d '\r\n')
    if [ "$EXP_CODE" = "E-BOOT-001" ] && [ -s "$PDIR/out.bin" ]; then
        echo "  [FAIL] $NAME emitted a binary despite the unsupported contract"
        NEG_FAIL=$((NEG_FAIL + 1))
        return
    fi
    if [ "$EC" -ne 0 ] && echo "$ERR" | grep -q "$EXP_CODE"; then
        echo "  [PASS] $NAME (rejected exit=$EC, diag='$ERR')"
        NEG_PASS=$((NEG_PASS + 1))
    else
        echo "  [FAIL] $NAME (got exit=$EC diag='$ERR', expected non-zero + '$EXP_CODE')"
        NEG_FAIL=$((NEG_FAIL + 1))
    fi
}

echo "=== Part A: Stage 3 Positive Execution & Trap Differential Suite (34 Programs) ==="

run_pos_diff 01_const_ret 0 1 << 'EOF'
impl module s3::p01;
// Attribute names such as @no_alloc in comments have no effect.
fn main() -> i64 { 42 }
EOF

run_pos_diff 02_arith_precedence 0 1 << 'EOF'
impl module s3::p02;
fn main() -> i64 {
    let a: i64 = 3 + 4 * 5;
    let b: i64 = (100 - 20) / 4;
    let c: i64 = 29 % 7;
    a + b - c - 5
}
EOF

run_pos_diff 03_wrapping_arith 0 1 << 'EOF'
impl module s3::p03;
fn main() -> i64 {
    let max: i64 = 9223372036854775807;
    let wrapped: i64 = max +% 1;
    let back: i64 = wrapped -% 1;
    back +% 1
}
EOF

run_pos_diff 04_bitwise_shifts 0 1 << 'EOF'
impl module s3::p04;
fn main() -> i64 {
    let a: i64 = (15 << 4) | 5;
    let b: i64 = (a ^ 0xFF) ^ 0xFF;
    (b << 2) >> 2
}
EOF

run_pos_diff 05_comparisons_short_circuit 0 1 << 'EOF'
impl module s3::p05;
fn main() -> i64 {
    var s: i64 = 0;
    if 3 < 5 && 5 <= 5 { s = s + 1; }
    if 9 > 4 && 9 >= 9 { s = s + 1; }
    if 7 == 7 && 7 != 8 { s = s + 1; }
    if 1 != 2 { s = s + 1; }
    if (1 == 2) && (1 / 0 == 0) { s = s + 100; } else { s = s + 1; }
    if (1 == 1) || (1 / 0 == 0) { s = s + 2; }
    s
}
EOF

run_pos_diff 06_if_else_chain 0 1 << 'EOF'
impl module s3::p06;
priv fn classify(let x: i64) -> i64 {
    var r: i64 = 200;
    if x < 0 { r = 10; }
    else if x == 0 { r = 20; }
    else if x < 50 { r = 100; }
    r
}
fn main() -> i64 {
    classify(-5) + classify(0) + classify(25) + classify(99) - 30
}
EOF

run_pos_diff 07_while_break_continue 0 1 << 'EOF'
impl module s3::p07;
fn main() -> i64 {
    var i: i64 = 0;
    var sum: i64 = 0;
    while i < 30 {
        i = i + 1;
        if (i % 2) == 0 { continue; }
        if i > 25 { break; }
        sum = sum + i;
    }
    sum - 14
}
EOF

run_pos_diff 08_loop_countdown 0 1 << 'EOF'
impl module s3::p08;
fn main() -> i64 {
    var n: i64 = 100;
    var acc: i64 = 0;
    loop {
        if n <= 0 { break; }
        acc += 5;
        n -= 1;
    }
    acc
}
EOF

run_pos_diff 09_fib_recursive 0 1 << 'EOF'
impl module s3::p09;
priv fn fib(let n: i64) -> i64 {
    if n < 2 { return n; }
    fib(n - 1) + fib(n - 2)
}
fn main() -> i64 { fib(20) }
EOF

run_pos_diff 10_ackermann 0 1 << 'EOF'
impl module s3::p10;
priv fn ack(let m: i64, let n: i64) -> i64 {
    if m == 0 { return n + 1; }
    if n == 0 { return ack(m - 1, 1); }
    ack(m - 1, ack(m, n - 1))
}
fn main() -> i64 { ack(3, 5) }
EOF

run_pos_diff 11_gcd_euclid 0 1 << 'EOF'
impl module s3::p11;
priv fn gcd(let a: i64, let b: i64) -> i64 {
    if b == 0 { return a; }
    gcd(b, a % b)
}
fn main() -> i64 { gcd(1071, 462) }
EOF

run_pos_diff 12_prime_sieve_bump 0 1 << 'EOF'
impl module s3::p12;
fn main() -> i64 {
    let limit: i64 = 1000;
    let flags: i64 = rt_alloc(limit);
    var p: i64 = 2;
    while p * p < limit {
        if rt_load_u8(flags + p) == 0 {
            var m: i64 = p * p;
            while m < limit {
                rt_store_u8(flags + m, 1);
                m = m + p;
            }
        }
        p = p + 1;
    }
    var count: i64 = 0;
    var i: i64 = 2;
    while i < limit {
        if rt_load_u8(flags + i) == 0 { count = count + 1; }
        i = i + 1;
    }
    count
}
EOF

run_pos_diff 13_bubblesort_bump 0 1 << 'EOF'
impl module s3::p13;
fn main() -> i64 {
    let n: i64 = 64;
    let arr: i64 = rt_alloc(n * 8);
    var i: i64 = 0;
    while i < n { rt_store_i64(arr + i * 8, (n - 1) - i); i = i + 1; }
    i = 0;
    while i < n {
        var j: i64 = 0;
        while j < n - 1 - i {
            let a: i64 = rt_load_i64(arr + j * 8);
            let b: i64 = rt_load_i64(arr + (j + 1) * 8);
            if a > b { rt_store_i64(arr + j * 8, b); rt_store_i64(arr + (j + 1) * 8, a); }
            j = j + 1;
        }
        i = i + 1;
    }
    rt_load_i64(arr + (n - 1) * 8)
}
EOF

run_pos_diff 14_quicksort_bump 0 1 << 'EOF'
impl module s3::p14;
priv fn qsort(let arr: i64, let lo: i64, let hi: i64) -> i64 {
    if lo >= hi { return 0; }
    let pivot: i64 = rt_load_i64(arr + hi * 8);
    var i: i64 = lo;
    var j: i64 = lo;
    while j < hi {
        let v: i64 = rt_load_i64(arr + j * 8);
        if v < pivot {
            let vi: i64 = rt_load_i64(arr + i * 8);
            rt_store_i64(arr + i * 8, v);
            rt_store_i64(arr + j * 8, vi);
            i = i + 1;
        }
        j = j + 1;
    }
    let vi2: i64 = rt_load_i64(arr + i * 8);
    rt_store_i64(arr + i * 8, pivot);
    rt_store_i64(arr + hi * 8, vi2);
    qsort(arr, lo, i - 1);
    qsort(arr, i + 1, hi);
    0
}
fn main() -> i64 {
    let n: i64 = 128;
    let arr: i64 = rt_alloc(n * 8);
    var rng: i64 = 1337;
    var i: i64 = 0;
    while i < n {
        rng = (rng *% 1103515245 +% 12345) & 0x7fffffff;
        rt_store_i64(arr + i * 8, rng % 1000);
        i = i + 1;
    }
    qsort(arr, 0, n - 1);
    var sum: i64 = 0;
    i = 0;
    while i < n {
        if i > 0 {
            if rt_load_i64(arr + (i - 1) * 8) > rt_load_i64(arr + i * 8) { return -1; }
        }
        sum = sum + rt_load_i64(arr + i * 8);
        i = i + 1;
    }
    sum + 18919
}
EOF

run_pos_diff 15_binary_search 0 1 << 'EOF'
impl module s3::p15;
priv fn bsearch(let arr: i64, let n: i64, let target: i64) -> i64 {
    var lo: i64 = 0;
    var hi: i64 = n - 1;
    while lo <= hi {
        let mid: i64 = (lo + hi) >> 1;
        let v: i64 = rt_load_i64(arr + mid * 8);
        if v == target { return mid; }
        if v < target { lo = mid + 1; } else { hi = mid - 1; }
    }
    -1
}
fn main() -> i64 {
    let n: i64 = 128;
    let arr: i64 = rt_alloc(n * 8);
    var i: i64 = 0;
    while i < n { rt_store_i64(arr + i * 8, i * 3 + 7); i = i + 1; }
    bsearch(arr, n, 89 * 3 + 7)
}
EOF

# Updated #16: emits real NON-ZERO 64-bit FNV-1a checksum!
run_pos_diff 16_fnv1a_hash_nonzero 0 1 << 'EOF'
impl module s3::p16;
fn main() -> i64 {
    let buf: i64 = rt_alloc(256);
    var i: i64 = 0;
    while i < 256 { rt_store_u8(buf + i, (i * 37 + 11) & 255); i = i + 1; }
    var h: i64 = 2166136261;
    i = 0;
    while i < 256 { h = (h ^ rt_load_u8(buf + i)) *% 16777619; i = i + 1; }
    h
}
EOF

run_pos_diff 17_fnv1a_exact_64bit 0 1 << 'EOF'
impl module s3::p17;
fn main() -> i64 {
    var h: i64 = 1469598103934665603;
    var i: i64 = 0;
    while i < 64 { h = (h ^ (i + 65)) *% 1099511628211; i = i + 1; }
    h
}
EOF

run_pos_diff 18_collatz_steps 0 1 << 'EOF'
impl module s3::p18;
priv fn collatz(let start: i64) -> i64 {
    var n: i64 = start;
    var steps: i64 = 0;
    while n > 1 {
        if (n & 1) == 0 { n = n >> 1; } else { n = n * 3 + 1; }
        steps = steps + 1;
    }
    steps
}
fn main() -> i64 {
    var total: i64 = 0;
    var i: i64 = 1;
    while i <= 200 { total = total + collatz(i); i = i + 1; }
    total
}
EOF

run_pos_diff 19_matrix_mul_4x4 0 1 << 'EOF'
impl module s3::p19;
fn main() -> i64 {
    let a: i64 = rt_alloc(16 * 8);
    let b: i64 = rt_alloc(16 * 8);
    let c: i64 = rt_alloc(16 * 8);
    var i: i64 = 0;
    while i < 16 { rt_store_i64(a + i * 8, i + 1); rt_store_i64(b + i * 8, 16 - i); i = i + 1; }
    var r: i64 = 0;
    while r < 4 {
        var col: i64 = 0;
        while col < 4 {
            var sum: i64 = 0;
            var k: i64 = 0;
            while k < 4 {
                sum = sum + rt_load_i64(a + (r * 4 + k) * 8) * rt_load_i64(b + (k * 4 + col) * 8);
                k = k + 1;
            }
            rt_store_i64(c + (r * 4 + col) * 8, sum);
            col = col + 1;
        }
        r = r + 1;
    }
    var tot: i64 = 0;
    i = 0;
    while i < 4 { tot = tot + rt_load_i64(c + (i * 4 + i) * 8); i = i + 1; }
    tot + 1880
}
EOF

# Updated #20: emits real NON-ZERO 64-bit token-stream hash!
run_pos_diff 20_mini_lexer_nonzero 0 1 << 'EOF'
impl module s3::p20;
priv fn is_alpha(let c: i64) -> i64 {
    if (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c == 95 { return 1; }
    0
}
priv fn is_digit(let c: i64) -> i64 {
    if c >= 48 && c <= 57 { return 1; }
    0
}
fn main() -> i64 {
    let src: i64 = rt_alloc(64);
    rt_store_u8(src + 0, 102); rt_store_u8(src + 1, 110); rt_store_u8(src + 2, 32);
    rt_store_u8(src + 3, 120); rt_store_u8(src + 4, 61);  rt_store_u8(src + 5, 52);
    rt_store_u8(src + 6, 50);  rt_store_u8(src + 7, 43);  rt_store_u8(src + 8, 37);
    rt_store_u8(src + 9, 55);  rt_store_u8(src + 10, 59);
    let len: i64 = 11;
    var pos: i64 = 0;
    var tok_count: i64 = 0;
    var tok_hash: i64 = 17;
    while pos < len {
        let c: i64 = rt_load_u8(src + pos);
        if c <= 32 { pos = pos + 1; continue; }
        if is_alpha(c) == 1 {
            while pos < len && (is_alpha(rt_load_u8(src + pos)) == 1 || is_digit(rt_load_u8(src + pos)) == 1) {
                tok_hash = tok_hash *% 31 +% rt_load_u8(src + pos);
                pos = pos + 1;
            }
            tok_count = tok_count + 1;
        } else if is_digit(c) == 1 {
            var v: i64 = 0;
            while pos < len && is_digit(rt_load_u8(src + pos)) == 1 {
                v = v * 10 + (rt_load_u8(src + pos) - 48);
                pos = pos + 1;
            }
            tok_hash = tok_hash *% 31 +% v;
            tok_count = tok_count + 1;
        } else if c == 43 && (pos + 1) < len && rt_load_u8(src + pos + 1) == 37 {
            tok_hash = tok_hash *% 31 +% 999;
            pos = pos + 2;
            tok_count = tok_count + 1;
        } else {
            tok_hash = tok_hash *% 31 +% c;
            pos = pos + 1;
            tok_count = tok_count + 1;
        }
    }
    tok_hash ^ (tok_count << 48)
}
EOF

run_pos_diff 21_rpn_eval_stack 0 1 << 'EOF'
impl module s3::p21;
fn main() -> i64 {
    let stk: i64 = rt_alloc(64);
    var sp: i64 = 0;
    rt_store_i64(stk + sp * 8, 3); sp = sp + 1;
    rt_store_i64(stk + sp * 8, 4); sp = sp + 1;
    sp = sp - 1; let b1: i64 = rt_load_i64(stk + sp * 8);
    sp = sp - 1; let a1: i64 = rt_load_i64(stk + sp * 8);
    rt_store_i64(stk + sp * 8, a1 + b1); sp = sp + 1;
    rt_store_i64(stk + sp * 8, 5); sp = sp + 1;
    sp = sp - 1; let b2: i64 = rt_load_i64(stk + sp * 8);
    sp = sp - 1; let a2: i64 = rt_load_i64(stk + sp * 8);
    rt_store_i64(stk + sp * 8, a2 * b2); sp = sp + 1;
    rt_store_i64(stk + sp * 8, 5); sp = sp + 1;
    sp = sp - 1; let b3: i64 = rt_load_i64(stk + sp * 8);
    sp = sp - 1; let a3: i64 = rt_load_i64(stk + sp * 8);
    a3 - b3
}
EOF

run_pos_diff 22_crc_mix 0 1 << 'EOF'
impl module s3::p22;
fn main() -> i64 {
    var crc: i64 = 0xFFFF;
    var i: i64 = 0;
    while i < 32 {
        crc = crc ^ (i * 13 + 7);
        var b: i64 = 0;
        while b < 8 {
            if (crc & 1) == 1 { crc = (crc >> 1) ^ 0xA001; } else { crc = crc >> 1; }
            b = b + 1;
        }
        i = i + 1;
    }
    crc & 0xFFFF
}
EOF

run_pos_diff 23_multi_arg_6params 0 1 << 'EOF'
impl module s3::p23;
priv fn weighted(let a: i64, let b: i64, let c: i64, let d: i64, let e: i64, let f: i64) -> i64 {
    a * 1 + b * 2 + c * 4 + d * 8 + e * 16 + f * 32
}
fn main() -> i64 { weighted(2, 3, 5, 7, 11, 23) }
EOF

run_pos_diff 24_trap_add_overflow 101 1 << 'EOF'
impl module s3::p24;
fn main() -> i64 { let x: i64 = 9223372036854775807; x + 1 }
EOF

run_pos_diff 25_trap_mul_overflow 101 1 << 'EOF'
impl module s3::p25;
fn main() -> i64 { let x: i64 = 3037000500; x * x }
EOF

run_pos_diff 26_trap_div_by_zero 102 1 << 'EOF'
impl module s3::p26;
fn main() -> i64 { let z: i64 = 0; 42 / z }
EOF

run_pos_diff 27_trap_mod_by_zero 102 1 << 'EOF'
impl module s3::p27;
fn main() -> i64 { let z: i64 = 0; 42 % z }
EOF

run_pos_diff 28_trap_i64_min_div_neg1 101 1 << 'EOF'
impl module s3::p28;
fn main() -> i64 { let m: i64 = -9223372036854775807 - 1; let d: i64 = -1; m / d }
EOF

# ---- New Stage-3 ARVEL Programs (#29..#34) ----

run_pos_diff 29_arena_insert_get_remove_aba 0 1 << 'EOF'
impl module s3::p29;
fn main() -> i64 {
    let a: i64 = rt_arena_new(32, 16, 7);
    let h1: i64 = rt_arena_insert4(a, 111, 222, 333, 444);
    let h2: i64 = rt_arena_insert4(a, 555, 666, 777, 888);
    let v1: i64 = rt_arena_get(a, h1, 0) + rt_arena_get(a, h2, 1);
    let rem_ok: i64 = rt_arena_remove(a, h1);
    let h3: i64 = rt_arena_insert4(a, 999, 1000, 0, 0);
    // ABA check: h1 must be stale (0), h3 reusing same slot must be live (1)!
    let c1: i64 = rt_arena_contains(a, h1);
    let c3: i64 = rt_arena_contains(a, h3);
    let v3: i64 = rt_arena_get(a, h3, 0);
    rt_arena_drop(a);
    v1 + rem_ok * 10000 + c1 * 100000 + c3 * 1000 + v3
}
EOF

run_pos_diff 30_arena_freeze_pinned_read 0 1 << 'EOF'
impl module s3::p30;
fn main() -> i64 {
    let a: i64 = rt_arena_new(32, 32, 3);
    let h0: i64 = rt_arena_insert4(a, 10, 20, 30, 40);
    let h1: i64 = rt_arena_insert4(a, 50, 60, 70, 80);
    var sum: i64 = 0;
    freeze (a as ro) {
        let p0: i64 = rt_arena_pin(ro, h0);
        let p1: i64 = rt_arena_pin(ro, h1);
        sum = rt_arena_get_pinned(ro, p0, 0) + rt_arena_get_pinned(ro, p0, 3) + rt_arena_get_pinned(ro, p1, 1) + rt_arena_get_pinned(ro, p1, 2);
    }
    rt_arena_drop(a);
    sum
}
EOF

run_pos_diff 31_trap_arena_stale_103 103 1 << 'EOF'
impl module s3::p31;
fn main() -> i64 {
    let a: i64 = rt_arena_new(32, 16, 5);
    let h1: i64 = rt_arena_insert4(a, 10, 20, 30, 40);
    rt_arena_remove(a, h1);
    rt_arena_get(a, h1, 0)
}
EOF

run_pos_diff 32_saturating_arith 0 1 << 'EOF'
impl module s3::p32;
fn main() -> i64 {
    let max: i64 = 9223372036854775807;
    let min: i64 = -9223372036854775807 - 1;
    let s1: i64 = max +| 500;
    let s2: i64 = min -| 500;
    let s3: i64 = 3037000500 *| 3037000500;
    let s4: i64 = 100 +| 23;
    (s1 & 255) + (s2 & 255) + (s3 & 255) + s4
}
EOF

run_pos_diff 33_enum_match_state_machine 0 0 << 'EOF'
impl module s3::p33;
enum Op { Add, Sub, Mul, Div }
priv fn apply(let op: i64, let a: i64, let b: i64) -> i64 {
    match op {
        Op::Add => a + b,
        Op::Sub => a - b,
        Op::Mul => a * b,
        _ => a / b,
    }
}
fn main() -> i64 {
    apply(Op::Add, 10, 5) + apply(Op::Sub, 20, 3) + apply(Op::Mul, 4, 6) + apply(Op::Div, 40, 8)
}
EOF

run_pos_diff 34_struct_point_dot_brace 0 0 << 'EOF'
impl module s3::p34;
pub struct Point { pub x: i64, pub y: i64 }
fn main() -> i64 {
    let p: Point = Point.{ x: 10, y: 20 };
    p.x = p.x + 7;
    p.x * 10 + p.y
}
EOF

echo "=== Part B: Stage 3 Negative Static Safety, Contract & Syntax Rejection Suite (18 Tests) ==="

run_neg_reject neg_01_braceless_if "E-SYN-001" << 'EOF'
impl module bad::n01;
fn main() -> i64 { if 1 == 1 return 1; 0 }
EOF

run_neg_reject neg_02_braceless_while "E-SYN-001" << 'EOF'
impl module bad::n02;
fn main() -> i64 { while 0 == 1 return 0; 0 }
EOF

run_neg_reject neg_03_angle_bracket_fn "E-SYN-002" << 'EOF'
impl module bad::n03;
fn id<T>(let x: i64) -> i64 { x }
fn main() -> i64 { 0 }
EOF

run_neg_reject neg_04_angle_bracket_struct "E-SYN-002" << 'EOF'
impl module bad::n04;
struct Box<T> { pub v: i64 }
fn main() -> i64 { 0 }
EOF

run_neg_reject neg_05_wildcard_import "E-SYN-004" << 'EOF'
impl module bad::n05;
import std::io::*;
fn main() -> i64 { 0 }
EOF

run_neg_reject neg_06_usingnamespace "E-SYN-004" << 'EOF'
impl module bad::n06;
usingnamespace std;
fn main() -> i64 { 0 }
EOF

run_neg_reject neg_07_omitted_param_type "E-SYN-005" << 'EOF'
impl module bad::n07;
fn bad(let x) -> i64 { x }
fn main() -> i64 { 0 }
EOF

run_neg_reject neg_08_import_impl "E-MOD-001" << 'EOF'
impl module bad::n08;
import app::secret.impl;
fn main() -> i64 { 0 }
EOF

run_neg_reject neg_09_use_after_sink "E-MEM-001" << 'EOF'
impl module bad::n09;
priv fn take(sink v: i64) -> i64 { v }
fn main() -> i64 {
    let x: i64 = 42;
    let r: i64 = take(sink x);
    r + x
}
EOF

run_neg_reject neg_10_aliasing_inout_inout "E-MEM-003" << 'EOF'
impl module bad::n10;
priv fn swap(inout a: i64, inout b: i64) -> i64 { a + b }
fn main() -> i64 {
    var x: i64 = 10;
    swap(inout x, inout x)
}
EOF

run_neg_reject neg_11_aliasing_inout_let "E-MEM-003" << 'EOF'
impl module bad::n11;
priv fn mix(inout a: i64, let b: i64) -> i64 { a + b }
fn main() -> i64 {
    var x: i64 = 10;
    mix(inout x, let x)
}
EOF

run_neg_reject neg_12_mutate_frozen_arena "E-MEM-008" << 'EOF'
impl module bad::n12;
fn main() -> i64 {
    let a: i64 = rt_arena_new(32, 16, 1);
    freeze (a as ro) {
        rt_arena_insert4(a, 1, 2, 3, 4);
    }
    0
}
EOF

for contract in no_alloc no_block no_hidden_copy 'max_frame(16)' 'max_stack(256)' require_vectorization; do
    run_neg_reject "unsupported_${contract%%(*}" "E-BOOT-001" <<EOF
impl module s3::contract;
@$contract fn main() -> i64 { 42 }
EOF
done

echo "=== STAGE3_SUITE_SUMMARY: positive=${POS_PASS}/34 (fail=${POS_FAIL}), negative=${NEG_PASS}/18 (fail=${NEG_FAIL}) ==="
[ "$POS_FAIL" -eq 0 ] && [ "$NEG_FAIL" -eq 0 ]
