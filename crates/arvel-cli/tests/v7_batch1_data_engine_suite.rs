//! V7-BATCH-1 — 36-test verification suite for Core Language, Compiler & Runtime Foundations
//! for Data-Oriented Engines:
//! - Pillar 1: Native `f32`/`f64` infix operators, casts, `fma`, `sqrt`, generic `Vec[T]`/`Slice[T]`,
//!   idiomatic `matmul` refactor & SSE2 non-FMA fix.
//! - Pillar 2: First-class `@soa struct` (zero new keywords, `RL-2`), 32B-aligned generational
//!   `SoaArena[T]` (`INV-02` trap 103), `freeze` columnar `Slice[T]` projections,
//!   static `E-MEM-008` mutation/escape rejection, multi-core `task.scope` scan.
//! - Pillar 3: `sink`-leased, `CancelToken`-safe zero-copy `std::uring` (`arvel_pal_uring.c`),
//!   batched write/fsync/read/nop, deterministic CQE drain, negative `E-MEM-001`.
//! - Pillar 4: `.arvel.api`-only C99/C++20 header generation (`impl_files_read=0`, `RL-1`),
//!   `arvel build --lib --crate-type=cdylib|staticlib`, live Python `ctypes` & C callers.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn arvel_cmd() -> Command {
    Command::new(env!("CARGO_BIN_EXE_arvel"))
}

fn make_temp_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("arvel_v7_{tag}_{}_{}", std::process::id(), n));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_and_run_inline(tag: &str, api: &str, imp: &str, extra_flags: &[&str]) -> (bool, i32, String) {
    let dir = make_temp_dir(tag);
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("main.arvel.api"), api).unwrap();
    fs::write(src.join("main.arvel.impl"), imp).unwrap();
    let exe = dir.join(if cfg!(windows) { "prog.exe" } else { "prog" });
    let mut cmd = arvel_cmd();
    cmd.args(["build"]).arg(&src).args(extra_flags).args(["--out"]).arg(&exe);
    cmd.env("ARVEL_BUILD_DIR", dir.join("build"));
    let st = cmd.output().unwrap();
    assert!(
        st.status.success(),
        "build failed for {tag}:\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&st.stdout),
        String::from_utf8_lossy(&st.stderr)
    );
    let out = Command::new(&exe).output().unwrap();
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    (out.status.success(), code, stdout)
}

fn check_inline_expect_err(tag: &str, api: &str, imp: &str) -> String {
    let dir = make_temp_dir(tag);
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("main.arvel.api"), api).unwrap();
    fs::write(src.join("main.arvel.impl"), imp).unwrap();
    let out = arvel_cmd().args(["check"]).arg(&src).output().unwrap();
    assert!(
        !out.status.success(),
        "expected semantic rejection for {tag}, but `arvel check` succeeded!\nSTDOUT:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

// =========================================================================
// Pillar 1: Native f32/f64 Operators, Generic Vec[T]/Slice[T], matmul (11 tests)
// =========================================================================

#[test]
fn v7_01_f64_infix_add_sub_mul_div_tier1_vs_release() {
    let api = "api module v7::f64ops;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::f64ops;
fn main() -> i64 {
    let a = 12.5;
    let b = 2.5;
    let r = ((a + b) * (a - b)) / b;
    print_f64_fixed6(let r);
    return r as i64;
}
"#;
    let (ok1, _, out1) = build_and_run_inline("f64ops_t1", api, imp, &["--tier1"]);
    let (ok2, _, out2) = build_and_run_inline("f64ops_rel", api, imp, &["--release"]);
    assert!(ok1 && ok2);
    assert_eq!(out1, out2);
    assert!(out1.contains("60.000000"), "expected 60.000000, got {out1}");
}

#[test]
fn v7_02_f64_unary_neg_and_comparisons() {
    let api = "api module v7::f64cmp;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::f64cmp;
fn main() -> i64 {
    let x = 3.5;
    let nx = -x;
    var score = 0;
    if nx < 0.0 { score = score + 1; }
    if x > nx { score = score + 2; }
    if x >= 3.5 { score = score + 4; }
    if nx <= -3.5 { score = score + 8; }
    if x == 3.5 { score = score + 16; }
    if x != nx { score = score + 32; }
    return score;
}
"#;
    let (ok, _, out) = build_and_run_inline("f64cmp", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x000000000000003f"), "expected 63 (0x3f), got {out}");
}

#[test]
fn v7_03_f64_fma_and_sqrt_strict_ieee754() {
    let api = "api module v7::f64math;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::f64math;
fn main() -> i64 {
    let a = 3.0;
    let b = 4.0;
    let c = fma(let a, let a, let b * b);
    let h = sqrt(let c);
    print_f64_fixed6(let h);
    return h as i64;
}
"#;
    let (ok1, _, out1) = build_and_run_inline("f64math_t1", api, imp, &["--tier1"]);
    let (ok2, _, out2) = build_and_run_inline("f64math_rel", api, imp, &["--release"]);
    assert!(ok1 && ok2);
    assert_eq!(out1, out2);
    assert!(out1.contains("5.000000"), "expected 5.000000, got {out1}");
}

#[test]
fn v7_04_f32_infix_ops_and_casts_f32_f64_i64() {
    let api = "api module v7::f32ops;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::f32ops;
fn main() -> i64 {
    let a: f32 = 4.5;
    let b: f32 = 2.0;
    let c = (a * b) + 1.0 as f32;
    let d = c as f64;
    print_f64_fixed6(let d);
    return d as i64;
}
"#;
    let (ok, _, out) = build_and_run_inline("f32ops", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("10.000000"), "expected 10.000000, got {out}");
}

#[test]
fn v7_05_f64_compound_assign_and_loop_phi() {
    let api = "api module v7::f64phi;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::f64phi;
fn main() -> i64 {
    var acc = 0.0;
    var i = 1;
    while i <= 10 {
        acc += i as f64;
        i = i + 1;
    }
    print_f64_fixed6(let acc);
    return acc as i64;
}
"#;
    let (ok, _, out) = build_and_run_inline("f64phi", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("55.000000"), "expected 55.000000, got {out}");
}

#[test]
fn v7_06_vec_f64_zeros_index_assign_len_data_drop() {
    let api = "api module v7::vecf64;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::vecf64;
fn main() -> i64 {
    let v: Vec[f64] = vec_zeros(let 16);
    var i = 0;
    while i < v.len() {
        v[i] = (i * 2) as f64 + 0.5;
        i = i + 1;
    }
    var sum = 0.0;
    var j = 0;
    while j < v.len() {
        sum = sum + v[j];
        j = j + 1;
    }
    let ptr = v.data();
    v.drop();
    if ptr == 0 {
        return -1;
    }
    return sum as i64;
}
"#;
    let (ok, _, out) = build_and_run_inline("vecf64", api, imp, &["--release"]);
    assert!(ok);
    // sum_{i=0..15} (2*i + 0.5) = 240 + 8 = 248 (0xf8)
    assert!(out.contains("0x00000000000000f8"), "expected 248 (0xf8), got {out}");
}

#[test]
fn v7_07_vec_f32_push_index_len_drop() {
    let api = "api module v7::vecf32;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::vecf32;
fn main() -> i64 {
    let v: Vec[f32] = vec_new(let 4);
    var i = 1;
    while i <= 8 {
        v.push(let i as f32);
        i = i + 1;
    }
    var sum: f32 = 0.0;
    var j = 0;
    while j < v.len() {
        sum = sum + v[j];
        j = j + 1;
    }
    v.drop();
    return (sum as f64) as i64;
}
"#;
    let (ok, _, out) = build_and_run_inline("vecf32", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000024"), "expected 36 (0x24), got {out}");
}

#[test]
fn v7_08_vec_i32_and_u8_push_index_len_drop() {
    let api = "api module v7::veci32u8;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::veci32u8;
fn main() -> i64 {
    let vi: Vec[i32] = vec_new(let 4);
    let vb: Vec[u8] = vec_new(let 4);
    var i = 0;
    while i < 10 {
        vi.push(let i * 10);
        vb.push(let i + 1);
        i = i + 1;
    }
    var s = 0;
    var j = 0;
    while j < vi.len() {
        s = s + vi[j] + vb[j];
        j = j + 1;
    }
    vi.drop();
    vb.drop();
    return s;
}
"#;
    let (ok, _, out) = build_and_run_inline("veci32u8", api, imp, &["--release"]);
    assert!(ok);
    // 450 + 55 = 505 (0x1f9)
    assert!(out.contains("0x00000000000001f9"), "expected 505 (0x1f9), got {out}");
}

#[test]
fn v7_09_vec_i64_push_index_odessy_loop() {
    let api = "api module v7::veci64;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::veci64;
fn main() -> i64 {
    let v: Vec[i64] = vec_new(let 8);
    var i = 0;
    while i < 100 {
        v.push(let i);
        i = i + 1;
    }
    var sum = 0;
    var j = 0;
    let n = v.len();
    while j < n {
        sum = sum + v[j];
        j = j + 1;
    }
    v.drop();
    return sum;
}
"#;
    let (ok, _, out) = build_and_run_inline("veci64", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000001356"), "expected 4950 (0x1356), got {out}");
}

#[test]
fn v7_10_vec_f64_oob_index_traps_cleanly() {
    let api = "api module v7::vecoob;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::vecoob;
fn main() -> i64 {
    let v: Vec[f64] = vec_zeros(let 4);
    let x = v[4];
    v.drop();
    return x as i64;
}
"#;
    let (ok, _, _) = build_and_run_inline("vecoob", api, imp, &["--release"]);
    assert!(!ok, "OOB Vec[f64] index must trap cleanly");
}

#[test]
fn v7_11_matmul_idiomatic_refactored_exact_parity_baseline_and_v3() {
    let src_path = workspace_root().join("bench/global-suite/matmul/arvel/main.arvel.impl");
    let src = fs::read_to_string(&src_path).unwrap();
    assert!(!src.contains("rt_f64_add("), "matmul must not use rt_f64_add boilerplate");
    assert!(!src.contains("rt_f64buf_"), "matmul must not use rt_f64buf_* boilerplate");
    assert!(src.contains("Vec[f64]"), "matmul must use idiomatic Vec[f64]");

    let dir = make_temp_dir("matmul_parity");
    let exe_base = dir.join(if cfg!(windows) { "mm_base.exe" } else { "mm_base" });
    let exe_v3 = dir.join(if cfg!(windows) { "mm_v3.exe" } else { "mm_v3" });
    let mm_dir = workspace_root().join("bench/global-suite/matmul/arvel");

    let st1 = arvel_cmd()
        .args(["build"])
        .arg(&mm_dir)
        .args(["--release", "--out"])
        .arg(&exe_base)
        .env("ARVEL_BUILD_DIR", dir.join("b1"))
        .output()
        .unwrap();
    assert!(st1.status.success(), "baseline matmul build failed: {}", String::from_utf8_lossy(&st1.stderr));

    let st2 = arvel_cmd()
        .args(["build"])
        .arg(&mm_dir)
        .args(["--release", "--target-cpu=x86-64-v3", "--out"])
        .arg(&exe_v3)
        .env("ARVEL_BUILD_DIR", dir.join("b2"))
        .output()
        .unwrap();
    assert!(st2.status.success(), "v3 matmul build failed: {}", String::from_utf8_lossy(&st2.stderr));

    let o1 = Command::new(&exe_base).env("GLOBAL_MATMUL_N", "100").output().unwrap();
    let o2 = Command::new(&exe_v3).env("GLOBAL_MATMUL_N", "100").output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    let s1 = String::from_utf8_lossy(&o1.stdout);
    let s2 = String::from_utf8_lossy(&o2.stdout);
    assert!(s1.contains("-9.335833"), "unexpected baseline matmul(100) output: {s1}");
    assert_eq!(s1.lines().next(), s2.lines().next(), "baseline vs v3 matmul(100) diverged");
}

// =========================================================================
// Pillar 2: First-Class @soa struct, SoaArena[T], freeze & Safety (10 tests)
// =========================================================================

#[test]
fn v7_12_soa_struct_zero_new_keywords_rl2() {
    // RL-2: `soa` is NOT a reserved keyword (only `@soa` attribute), so `let soa = 42;` parses & runs!
    let api = "api module v7::rl2;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::rl2;
fn main() -> i64 {
    let soa = 42;
    return soa;
}
"#;
    let (ok, _, out) = build_and_run_inline("rl2_kw", api, imp, &["--tier1"]);
    assert!(ok);
    assert!(out.contains("0x000000000000002a"), "expected 42, got {out}");
}

#[test]
fn v7_13_soa_arena_insert_get_len_drop() {
    let api = r#"api module v7::soaget;
@soa
pub struct Row {
    id: i64,
    price: f64,
}
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7::soaget;
fn main() -> i64 {
    let rows: SoaArena[Row] = soa_arena_new(let 16);
    let r0 = Row.{ id: 101, price: 12.5 };
    let r1 = Row.{ id: 202, price: 27.5 };
    let h0 = rows.insert(let r0);
    let h1 = rows.insert(let r1);
    let g0 = rows.get(let h0);
    let g1 = rows.get(let h1);
    let res = g0.id + g1.id + ((g0.price + g1.price) as i64) + rows.len();
    rows.drop();
    return res;
}
"#;
    let (ok, _, out) = build_and_run_inline("soa_get", api, imp, &["--release"]);
    assert!(ok);
    // 101 + 202 + 40 + 2 = 345 (0x159)
    assert!(out.contains("0x0000000000000159"), "expected 345 (0x159), got {out}");
}

#[test]
fn v7_14_soa_arena_remove_and_aba_generation_trap_103() {
    let api = r#"api module v7::soaaba;
@soa
pub struct Row {
    id: i64,
    val: f64,
}
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7::soaaba;
fn main() -> i64 {
    let rows: SoaArena[Row] = soa_arena_new(let 4);
    let r0 = Row.{ id: 1, val: 1.0 };
    let h0 = rows.insert(let r0);
    let _rem = rows.remove(let h0);
    let r1 = Row.{ id: 2, val: 2.0 };
    let _h1 = rows.insert(let r1);
    // ABA reuse of slot 0 with stale handle h0 MUST trap with exit code 103!
    let bad = rows.get(let h0);
    rows.drop();
    return bad.id;
}
"#;
    let (ok, code, _) = build_and_run_inline("soa_aba", api, imp, &["--release"]);
    assert!(!ok, "stale SoaArena handle after ABA reuse must trap");
    assert_eq!(code, 103, "expected INV-02 stale arena trap code 103, got {code}");
}

#[test]
fn v7_15_soa_arena_32byte_simd_alignment_verified() {
    let api = r#"api module v7::soaalign;
@soa
pub struct VecRow {
    a: f64,
    b: f64,
    c: i64,
}
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7::soaalign;
fn main() -> i64 {
    let rows: SoaArena[VecRow] = soa_arena_new(let 64);
    let r = VecRow.{ a: 1.0, b: 2.0, c: 3 };
    let _h = rows.insert(let r);
    var aligned = 0;
    freeze (rows as ro) {
        let pa = ro.col_a().data();
        let pb = ro.col_b().data();
        let pc = ro.col_c().data();
        if (pa % 32 == 0) && (pb % 32 == 0) && (pc % 32 == 0) {
            aligned = 1;
        }
    }
    rows.drop();
    return aligned;
}
"#;
    let (ok, _, out) = build_and_run_inline("soa_align", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000001"), "columns must be 32-byte SIMD aligned, got {out}");
}

#[test]
fn v7_16_soa_freeze_col_slice_simd_dot_exact() {
    let api = r#"api module v7::soasimd;
@soa
pub struct Metric {
    w: f64,
    v: f64,
}
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7::soasimd;
import std::simd;
fn main() -> i64 {
    let rows: SoaArena[Metric] = soa_arena_new(let 128);
    var i = 1;
    while i <= 100 {
        let m = Metric.{ w: 2.0, v: i as f64 };
        let _h = rows.insert(let m);
        i = i + 1;
    }
    var res = 0;
    freeze (rows as ro) {
        let wc = ro.col_w();
        let vc = ro.col_v();
        let bits = simd_f64x4_dot(let wc.data(), let vc.data(), let wc.len());
        let sum = rt_f64_from_bits(let bits);
        res = sum as i64;
    }
    rows.drop();
    return res;
}
"#;
    let (ok, _, out) = build_and_run_inline("soa_simd", api, imp, &["--release"]);
    assert!(ok);
    // 2 * 5050 = 10100 (0x2774)
    assert!(out.contains("0x0000000000002774"), "expected 10100 (0x2774), got {out}");
}

#[test]
fn v7_17_soa_freeze_col_slice_odessy_unchecked_scan() {
    let api = r#"api module v7::soaodessy;
@soa
pub struct Item {
    k: i64,
    v: i64,
}
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7::soaodessy;
fn main() -> i64 {
    let rows: SoaArena[Item] = soa_arena_new(let 64);
    var i = 0;
    while i < 64 {
        let it = Item.{ k: i, v: i * 3 };
        let _h = rows.insert(let it);
        i = i + 1;
    }
    var sum = 0;
    freeze (rows as ro) {
        let kc = ro.col_k();
        var j = 0;
        let n = kc.len();
        while j < n {
            sum = sum + kc[j];
            j = j + 1;
        }
    }
    rows.drop();
    return sum;
}
"#;
    let (ok, _, out) = build_and_run_inline("soa_odessy", api, imp, &["--release"]);
    assert!(ok);
    // sum 0..63 = 2016 (0x7e0)
    assert!(out.contains("0x00000000000007e0"), "expected 2016 (0x7e0), got {out}");
}

#[test]
fn v7_18_soa_freeze_negative_rejects_mutation_e_mem_008() {
    let api = r#"api module v7::soamut;
@soa
pub struct Row { id: i64 }
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7::soamut;
fn main() -> i64 {
    let rows: SoaArena[Row] = soa_arena_new(let 8);
    freeze (rows as ro) {
        let r = Row.{ id: 1 };
        let _h = rows.insert(let r);
    }
    return 0;
}
"#;
    let err = check_inline_expect_err("soa_mut_neg", api, imp);
    assert!(err.contains("E-MEM-008"), "expected E-MEM-008, got:\n{err}");
}

#[test]
fn v7_19_soa_freeze_negative_rejects_drop_while_frozen_e_mem_008() {
    let api = r#"api module v7::soadrop;
@soa
pub struct Row { id: i64 }
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7::soadrop;
fn main() -> i64 {
    let rows: SoaArena[Row] = soa_arena_new(let 8);
    freeze (rows as ro) {
        rows.drop();
    }
    return 0;
}
"#;
    let err = check_inline_expect_err("soa_drop_neg", api, imp);
    assert!(err.contains("E-MEM-008"), "expected E-MEM-008 on drop inside freeze, got:\n{err}");
}

#[test]
fn v7_20_soa_freeze_negative_rejects_slice_escape_outside_freeze() {
    let api = r#"api module v7::soaesc;
@soa
pub struct Row { id: i64 }
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7::soaesc;
fn main() -> i64 {
    let rows: SoaArena[Row] = soa_arena_new(let 8);
    let escaped = freeze (rows as ro) {
        ro.col_id()
    };
    rows.drop();
    return 0;
}
"#;
    let err = check_inline_expect_err("soa_esc_neg", api, imp);
    assert!(
        err.contains("E-MEM-007") || err.contains("E-MEM-008") || err.contains("escape") || err.contains("Skolem"),
        "expected Skolem escape rejection for frozen column slice, got:\n{err}"
    );
}

#[test]
fn v7_21_soa_freeze_multicore_task_scope_parallel_scan() {
    let dir = make_temp_dir("soa_tsan_ex");
    let exe = dir.join(if cfg!(windows) { "soa_tsan.exe" } else { "soa_tsan" });
    let src = workspace_root().join("examples/arvel-soa-tsan");
    let st = arvel_cmd()
        .args(["build"])
        .arg(&src)
        .args(["--release", "--out"])
        .arg(&exe)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success(), "soa_tsan build failed: {}", String::from_utf8_lossy(&st.stderr));
    let out = Command::new(&exe).output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    // Exact sum of ((i%7)+1)*((i%13)+1) for i=0..65535 = 1834953.000000
    assert!(stdout.contains("1834953.000000"), "unexpected parallel SoA scan output: {stdout}");
}

// =========================================================================
// Pillar 3: sink-Leased, CancelToken-Safe Zero-Copy std::uring (7 tests)
// =========================================================================

#[test]
fn v7_22_uring_std_module_api_and_impl_present_and_checked() {
    let root = workspace_root();
    assert!(root.join("std/uring/uring.arvel.api").is_file());
    assert!(root.join("std/uring/uring.arvel.impl").is_file());
    assert!(root.join("runtime/arvel_pal_uring.h").is_file());
    assert!(root.join("runtime/arvel_pal_uring.c").is_file());
    let out = arvel_cmd()
        .args(["check"])
        .arg(root.join("std/uring"))
        .output()
        .unwrap();
    assert!(out.status.success(), "std/uring check failed: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn v7_23_uring_batched_write_fsync_read_roundtrip() {
    let api = "api module v7::uringio;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::uringio;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 16, let 4, let 4096);
    let path = "arvel_v7_t23_io.tmp";
    let fd = pal_uring_open_file(let path, let 19, let 1);
    let wb = pal_uring_acquire_buf(let ring);
    let wp = pal_uring_buf_ptr(let ring, let wb);
    pal_store_u8(let wp + 0, let 72);
    pal_store_u8(let wp + 1, let 73);
    pal_store_u8(let wp + 2, let 33);
    let _sw = pal_uring_submit_write(let ring, let fd, let 0, let 3, let wb);
    let _sf = pal_uring_submit_fsync(let ring, let fd);
    let _sb = pal_uring_submit_batch(let ring);
    let out_r = pal_alloc(let 8);
    let wb2 = pal_uring_wait_one(let ring, let 0, let out_r);
    let _f2 = pal_uring_wait_one(let ring, let 0, let out_r);
    let _rw = pal_uring_buf_release(let ring, let wb2);

    let rb = pal_uring_acquire_buf(let ring);
    let _sr = pal_uring_submit_read(let ring, let fd, let 0, let 3, let rb);
    let _sb2 = pal_uring_submit_batch(let ring);
    let rb2 = pal_uring_wait_one(let ring, let 0, let out_r);
    let rp = pal_uring_buf_ptr(let ring, let rb2);
    let sum = pal_load_u8(let rp + 0) + pal_load_u8(let rp + 1) + pal_load_u8(let rp + 2);
    let _rr = pal_uring_buf_release(let ring, let rb2);
    let _cf = pal_uring_close_file(let fd);
    let _rm = pal_fs_remove(let path, let 19);
    let _dr = pal_uring_drop(let ring);
    pal_free(let out_r);
    return sum;
}
"#;
    let (ok, _, out) = build_and_run_inline("uring_io", api, imp, &["--release"]);
    assert!(ok);
    // 72 + 73 + 33 = 178 (0xb2)
    assert!(out.contains("0x00000000000000b2"), "expected 178 (0xb2), got {out}");
}

#[test]
fn v7_24_uring_nop_batch_and_leased_buf_zero_after_drain() {
    let api = "api module v7::uringnop;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::uringnop;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 16, let 4, let 4096);
    var i = 0;
    while i < 6 {
        let _n = pal_uring_submit_nop(let ring);
        i = i + 1;
    }
    let _sb = pal_uring_submit_batch(let ring);
    let out_r = pal_alloc(let 8);
    var j = 0;
    while j < 6 {
        let _h = pal_uring_wait_one(let ring, let 0, let out_r);
        j = j + 1;
    }
    let leased = pal_uring_leased_count(let ring);
    let _dr = pal_uring_drop(let ring);
    pal_free(let out_r);
    return leased;
}
"#;
    let (ok, _, out) = build_and_run_inline("uring_nop", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000000"), "expected 0 leased bufs, got {out}");
}

#[test]
fn v7_25_uring_cancel_token_triggers_deterministic_drain() {
    let api = "api module v7::uringcan;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::uringcan;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 16, let 4, let 4096);
    let scope = pal_scope_new();
    let tok = pal_scope_cancel_token(let scope);
    let _n1 = pal_uring_submit_nop(let ring);
    let _n2 = pal_uring_submit_nop(let ring);
    let _sb = pal_uring_submit_batch(let ring);
    let _c = pal_scope_cancel(let scope);
    let _drained = pal_uring_cancel_and_drain(let ring, let tok);
    let leased = pal_uring_leased_count(let ring);
    let _sd = pal_scope_drop(let scope);
    let _dr = pal_uring_drop(let ring);
    return leased;
}
"#;
    let (ok, _, out) = build_and_run_inline("uring_can", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000000"), "expected 0 leased bufs after cancel drain, got {out}");
}

#[test]
fn v7_26_uring_negative_use_after_sink_rejected_e_mem_001() {
    let api = r#"api module v7::uringsink;
pub struct OwnedBuf {
    handle: i64,
}
pub fn submit_leased(sink buf: OwnedBuf) -> i64;
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7::uringsink;
fn submit_leased(sink buf: OwnedBuf) -> i64 {
    return buf.handle;
}
fn main() -> i64 {
    let buf = OwnedBuf.{ handle: 42 };
    let _op = submit_leased(sink buf);
    // Use-after-sink while kernel owns leased buffer MUST be rejected statically with E-MEM-001!
    return buf.handle;
}
"#;
    let err = check_inline_expect_err("uring_sink_neg", api, imp);
    assert!(err.contains("E-MEM-001"), "expected E-MEM-001 use-after-sink rejection, got:\n{err}");
}

#[test]
fn v7_27_uring_drop_drains_cleanly_zero_leaks() {
    let api = "api module v7::uringdrop;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7::uringdrop;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 8, let 2, let 1024);
    let _n = pal_uring_submit_nop(let ring);
    let _sb = pal_uring_submit_batch(let ring);
    let _dr = pal_uring_drop(let ring);
    return 7;
}
"#;
    let (ok, _, out) = build_and_run_inline("uring_drop", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000007"), "expected 7, got {out}");
}

#[test]
fn v7_28_uring_tsan_example_builds_and_runs_cleanly() {
    let dir = make_temp_dir("uring_tsan_ex");
    let exe = dir.join(if cfg!(windows) { "uring_tsan.exe" } else { "uring_tsan" });
    let src = workspace_root().join("examples/arvel-uring-tsan");
    let st = arvel_cmd()
        .args(["build"])
        .arg(&src)
        .args(["--release", "--out"])
        .arg(&exe)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success(), "uring_tsan build failed: {}", String::from_utf8_lossy(&st.stderr));
    let out = Command::new(&exe).output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    // 1000 (0x3e8) fallback or 1001 (0x3e9) live kernel io_uring
    assert!(
        stdout.contains("0x00000000000003e8") || stdout.contains("0x00000000000003e9"),
        "unexpected uring_tsan output: {stdout}"
    );
}

// =========================================================================
// Pillar 4: .arvel.api-Only C Headers, cdylib/staticlib, C & Python (8 tests)
// =========================================================================

#[test]
fn v7_29_c_header_strictly_api_only_impl_files_read_zero_rl1() {
    let dir = make_temp_dir("chdr_rl1");
    let hdr = dir.join("arvel_soa_engine.h");
    let lib_out = dir.join(if cfg!(windows) { "eng.dll" } else { "libeng.so" });
    let out = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-cabi-soa"))
        .args(["--release", "--lib", "--crate-type=cdylib", "--emit-c-header"])
        .arg(&hdr)
        .args(["--out"])
        .arg(&lib_out)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(out.status.success(), "cdylib build failed: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("impl_files_read=0"), "RL-1 violated: {stdout}");
    assert!(hdr.is_file());
}

#[test]
fn v7_30_c_header_contains_pragma_once_extern_c_structs_and_protos() {
    let dir = make_temp_dir("chdr_contents");
    let hdr = dir.join("arvel_soa_engine.h");
    let lib_out = dir.join(if cfg!(windows) { "eng.dll" } else { "libeng.so" });
    let out = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-cabi-soa"))
        .args(["--release", "--lib", "--crate-type=cdylib", "--emit-c-header"])
        .arg(&hdr)
        .args(["--out"])
        .arg(&lib_out)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = fs::read_to_string(&hdr).unwrap();
    assert!(text.contains("#pragma once"));
    assert!(text.contains("extern \"C\""));
    assert!(text.contains("typedef struct MetricRow"));
    assert!(text.contains("typedef struct ScanResult"));
    assert!(text.contains("double arvel_soa_weighted_sum(int64_t n, double scale);"));
    assert!(text.contains("int64_t arvel_soa_checksum(int64_t n);"));
}

#[test]
fn v7_31_build_lib_cdylib_emits_shared_library() {
    let dir = make_temp_dir("cdylib_out");
    let lib_out = dir.join(if cfg!(windows) { "arvel_soa.dll" } else { "libarvel_soa.so" });
    let out = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-cabi-soa"))
        .args(["--release", "--lib", "--crate-type=cdylib", "--out"])
        .arg(&lib_out)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(out.status.success(), "cdylib failed: {}", String::from_utf8_lossy(&out.stderr));
    assert!(fs::metadata(&lib_out).unwrap().len() > 4096);
}

#[test]
fn v7_32_build_lib_staticlib_emits_static_archive() {
    let dir = make_temp_dir("staticlib_out");
    let lib_out = dir.join(if cfg!(windows) { "arvel_soa.lib" } else { "libarvel_soa.a" });
    let out = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-cabi-soa"))
        .args(["--release", "--lib", "--crate-type=staticlib", "--out"])
        .arg(&lib_out)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(out.status.success(), "staticlib failed: {}", String::from_utf8_lossy(&out.stderr));
    assert!(fs::metadata(&lib_out).unwrap().len() > 2048);
}

#[test]
fn v7_33_cabi_python_ctypes_live_execution_exact_result() {
    let dir = make_temp_dir("py_ctypes");
    let lib_out = dir.join(if cfg!(windows) { "arvel_soa.dll" } else { "libarvel_soa.so" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-cabi-soa"))
        .args(["--release", "--lib", "--crate-type=cdylib", "--out"])
        .arg(&lib_out)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success());

    let py = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(py)
        .arg(workspace_root().join("examples/arvel-cabi-soa/caller.py"))
        .arg(&lib_out)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "Python ctypes caller failed:\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("V7_CABI_PYTHON_EMBED_VERIFIED: OK"));
}

#[test]
fn v7_34_cabi_c_caller_include_generated_header_and_link_staticlib() {
    let dir = make_temp_dir("c_caller");
    let hdr = dir.join("arvel_soa_engine.h");
    let lib_out = dir.join(if cfg!(windows) { "arvel_soa.lib" } else { "libarvel_soa.a" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-cabi-soa"))
        .args(["--release", "--lib", "--crate-type=staticlib", "--emit-c-header"])
        .arg(&hdr)
        .args(["--out"])
        .arg(&lib_out)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success(), "staticlib build failed: {}", String::from_utf8_lossy(&st.stderr));

    let clang = arvel_llvm_bridge::detect_clang().expect("clang must be available");
    let c_exe = dir.join(if cfg!(windows) { "caller_c.exe" } else { "caller_c" });
    let mut cmd = Command::new(clang);
    cmd.args(["-O2", "-I"]).arg(&dir);
    cmd.arg(workspace_root().join("examples/arvel-cabi-soa/caller.c"));
    cmd.arg(&lib_out);
    if cfg!(windows) {
        cmd.arg("-lws2_32");
    } else {
        cmd.args(["-lm", "-pthread"]);
    }
    cmd.arg("-o").arg(&c_exe);
    let cst = cmd.output().unwrap();
    assert!(
        cst.status.success(),
        "clang link with ARVEL staticlib failed:\n{}",
        String::from_utf8_lossy(&cst.stderr)
    );
    let run = Command::new(&c_exe).output().unwrap();
    assert!(run.status.success());
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("V7_CABI_C_CALLER_OK"));
}

#[test]
fn v7_35_arvel_fmt_check_v7_std_and_examples() {
    for rel in [
        "std/uring",
        "std/simd",
        "bench/global-suite/matmul/arvel",
        "examples/arvel-cabi-soa",
        "examples/arvel-soa-tsan",
        "examples/arvel-uring-tsan",
    ] {
        let out = arvel_cmd()
            .args(["fmt", "--check"])
            .arg(workspace_root().join(rel))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "arvel fmt --check failed for {rel}:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn v7_36_arvel_doc_std_includes_uring_impl_files_read_zero() {
    let dir = make_temp_dir("doc_std_v7");
    let out = arvel_cmd()
        .args(["doc"])
        .arg(workspace_root().join("std"))
        .args(["--out"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "arvel doc std failed: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("impl_files_read=0"), "RL-1 violated: {stdout}");
    assert!(stdout.contains("12 module(s)"), "expected 12 std modules (incl. uring), got: {stdout}");
}
