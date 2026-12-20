//! V6-GLOBAL-BENCH — 28-test verification suite for:
//!   - Dense `f64`/`i32` buffers (`rt_f64buf_*`, `rt_i32buf_*`) + OOB bounds-trap soundness
//!   - Strict IEEE-754 `f64` scalar & `std::simd` `f64x4` Tier-1 <-> Tier-2 <-> x86-64-v3 parity
//!   - E2E correctness of all 7 global benchmarks (`binary-trees`, `n-body`, `spectral-norm`,
//!     `mandelbrot`, `fannkuch-redux`, `brainfuck`, `matmul`)
//!   - `hanabi1224-pack`, formatting (`arvel fmt --check`), and runner presence.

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
    let dir = std::env::temp_dir().join(format!("arvel_v6_{tag}_{}_{}", std::process::id(), n));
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

fn build_global_arvel(bench: &str, tag: &str, extra_flags: &[&str]) -> (PathBuf, PathBuf) {
    let dir = make_temp_dir(tag);
    let exe = dir.join(if cfg!(windows) { format!("{bench}.exe") } else { bench.to_string() });
    let src = workspace_root().join("bench/global-suite").join(bench).join("arvel");
    let st = arvel_cmd()
        .args(["build"])
        .arg(&src)
        .args(extra_flags)
        .args(["--out"])
        .arg(&exe)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(
        st.status.success(),
        "arvel build failed for {bench}:\n{}",
        String::from_utf8_lossy(&st.stderr)
    );
    (dir, exe)
}

// =========================================================================
// 1. Dense f64 & i32 Buffers + OOB Bounds-Trap Soundness (6 tests)
// =========================================================================

#[test]
fn v6_01_f64buf_alloc_set_get_len_tier1_and_release() {
    let api = "api module v6::f64b;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::f64b;
fn main() -> i64 {
    let b = rt_f64buf_zeros(let 8);
    let one = 4607182418800017408;
    let two = 4611686018427387904;
    rt_f64buf_set_bits(let b, let 0, let one);
    rt_f64buf_set_bits(let b, let 7, let two);
    let s = rt_f64_add(let rt_f64buf_get_bits(let b, let 0), let rt_f64buf_get_bits(let b, let 7));
    let n = rt_f64buf_len(let b);
    let r = rt_f64_to_i64(let s) * 10 + n;
    rt_f64buf_drop(let b);
    return r;
}
"#;
    let (ok1, _, out1) = build_and_run_inline("f64b_t1", api, imp, &["--tier1"]);
    let (ok2, _, out2) = build_and_run_inline("f64b_rel", api, imp, &["--release"]);
    assert!(ok1 && ok2);
    assert_eq!(out1, out2);
    assert!(out1.contains("0x0000000000000026"), "expected 38 (0x26), got {out1}");
}

#[test]
fn v6_02_f64buf_oob_get_traps_cleanly() {
    let api = "api module v6::f64oob;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::f64oob;
fn main() -> i64 {
    let b = rt_f64buf_zeros(let 4);
    let v = rt_f64buf_get_bits(let b, let 4);
    rt_f64buf_drop(let b);
    return v;
}
"#;
    let (ok, _, _) = build_and_run_inline("f64_oob_get", api, imp, &["--release"]);
    assert!(!ok, "OOB rt_f64buf_get_bits must trap");
}

#[test]
fn v6_03_f64buf_oob_set_traps_cleanly() {
    let api = "api module v6::f64oobs;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::f64oobs;
fn main() -> i64 {
    let b = rt_f64buf_zeros(let 4);
    rt_f64buf_set_bits(let b, let 0 - 1, let 0);
    rt_f64buf_drop(let b);
    return 0;
}
"#;
    let (ok, _, _) = build_and_run_inline("f64_oob_set", api, imp, &["--release"]);
    assert!(!ok, "negative-index rt_f64buf_set_bits must trap");
}

#[test]
fn v6_04_i32buf_set_get_sign_extension_and_guarded_loop() {
    let api = "api module v6::i32b;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::i32b;
fn main() -> i64 {
    let b = rt_i32buf_zeros(let 16);
    var i = 0;
    while i < 16 {
        rt_i32buf_set(let b, let i, let i - 5);
        i = i + 1;
    }
    var sum = 0;
    var j = 0;
    while j < 16 {
        sum = sum + rt_i32buf_get(let b, let j);
        j = j + 1;
    }
    rt_i32buf_drop(let b);
    return sum;
}
"#;
    let (ok1, _, out1) = build_and_run_inline("i32b_t1", api, imp, &["--tier1"]);
    let (ok2, _, out2) = build_and_run_inline("i32b_rel", api, imp, &["--release"]);
    assert!(ok1 && ok2);
    assert_eq!(out1, out2);
    // sum_{i=0..15} (i - 5) = 120 - 80 = 40 = 0x28
    assert!(out1.contains("0x0000000000000028"), "expected 40 (0x28), got {out1}");
}

#[test]
fn v6_05_i32buf_oob_get_traps_cleanly() {
    let api = "api module v6::i32oob;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::i32oob;
fn main() -> i64 {
    let b = rt_i32buf_zeros(let 4);
    let v = rt_i32buf_get(let b, let 4);
    rt_i32buf_drop(let b);
    return v;
}
"#;
    let (ok, _, _) = build_and_run_inline("i32_oob_get", api, imp, &["--release"]);
    assert!(!ok, "OOB rt_i32buf_get must trap");
}

#[test]
fn v6_06_i32buf_oob_set_traps_cleanly() {
    let api = "api module v6::i32oobs;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::i32oobs;
fn main() -> i64 {
    let b = rt_i32buf_zeros(let 4);
    rt_i32buf_set(let b, let 99, let 7);
    rt_i32buf_drop(let b);
    return 0;
}
"#;
    let (ok, _, _) = build_and_run_inline("i32_oob_set", api, imp, &["--release"]);
    assert!(!ok, "OOB rt_i32buf_set must trap");
}

// =========================================================================
// 2. Strict IEEE-754 f64 Scalar & Deterministic std::simd f64x4 (6 tests)
// =========================================================================

#[test]
fn v6_07_f64_scalar_ops_and_sqrt_fma_bit_exact_parity() {
    let api = "api module v6::f64s;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::f64s;
fn main() -> i64 {
    let a = rt_f64_from_i64(let 9);
    let b = rt_f64_from_i64(let 4);
    let s = rt_f64_sqrt(let a);
    let f = rt_f64_fma(let s, let b, let rt_f64_from_i64(let 5));
    return f;
}
"#;
    let (ok1, _, out1) = build_and_run_inline("f64s_t1", api, imp, &["--tier1"]);
    let (ok2, _, out2) = build_and_run_inline("f64s_rel", api, imp, &["--release"]);
    assert!(ok1 && ok2);
    assert_eq!(out1, out2, "f64 scalar Tier-1 vs Tier-2 must be bit-exact");
    // 3.0 * 4.0 + 5.0 = 17.0 => 0x4031000000000000
    assert!(out1.contains("0x4031000000000000"), "expected 17.0 bits, got {out1}");
}

#[test]
fn v6_08_simd_f64x4_dot_tier1_tier2_v3_bit_exact_parity() {
    let api = "api module v6::f64dot;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::f64dot;
fn main() -> i64 {
    let a = rt_f64buf_zeros(let 19);
    let b = rt_f64buf_zeros(let 19);
    var i = 0;
    while i < 19 {
        let fi = rt_f64_from_i64(let i + 1);
        let fj = rt_f64_div(let fi, let rt_f64_from_i64(let 7));
        rt_f64buf_set_bits(let a, let i, let fi);
        rt_f64buf_set_bits(let b, let i, let fj);
        i = i + 1;
    }
    let dot = simd_f64x4_dot_fma(let rt_f64buf_data(let a), let rt_f64buf_data(let b), let 19);
    rt_f64buf_drop(let a);
    rt_f64buf_drop(let b);
    return dot;
}
"#;
    let (ok1, _, out1) = build_and_run_inline("f64dot_t1", api, imp, &["--tier1"]);
    let (ok2, _, out2) = build_and_run_inline("f64dot_rel", api, imp, &["--release"]);
    let (ok3, _, out3) = build_and_run_inline("f64dot_v3", api, imp, &["--release", "--target-cpu=x86-64-v3"]);
    assert!(ok1 && ok2 && ok3);
    assert_eq!(out1, out2, "simd_f64x4_dot Tier-1 vs Tier-2 mismatch");
    assert_eq!(out2, out3, "simd_f64x4_dot baseline vs x86-64-v3 mismatch");
}

#[test]
fn v6_09_simd_f64x4_arith_and_reduce_add_parity() {
    let api = "api module v6::f64vec;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::f64vec;
fn main() -> i64 {
    let va = rt_f64buf_zeros(let 4);
    let vb = rt_f64buf_zeros(let 4);
    let vc = rt_f64buf_zeros(let 4);
    let vd = rt_f64buf_zeros(let 4);
    let pa = rt_f64buf_data(let va);
    let pb = rt_f64buf_data(let vb);
    let pc = rt_f64buf_data(let vc);
    let pd = rt_f64buf_data(let vd);
    simd_f64x4_splat(let rt_f64_from_i64(let 3), let pa);
    simd_f64x4_splat(let rt_f64_from_i64(let 5), let pb);
    simd_f64x4_splat(let rt_f64_from_i64(let 2), let pc);
    simd_f64x4_fma(let pa, let pb, let pc, let pd);
    let sum = simd_f64x4_reduce_add(let pd);
    let r = rt_f64_to_i64(let sum);
    rt_f64buf_drop(let va);
    rt_f64buf_drop(let vb);
    rt_f64buf_drop(let vc);
    rt_f64buf_drop(let vd);
    return r;
}
"#;
    let (ok1, _, out1) = build_and_run_inline("f64vec_t1", api, imp, &["--tier1"]);
    let (ok2, _, out2) = build_and_run_inline("f64vec_rel", api, imp, &["--release"]);
    assert!(ok1 && ok2);
    assert_eq!(out1, out2);
    // 4 * (3*5 + 2) = 68 = 0x44
    assert!(out1.contains("0x0000000000000044"), "expected 68 (0x44), got {out1}");
}

#[test]
fn v6_10_simd_f64x4_load_store_sub_mul() {
    let api = "api module v6::f64ls;\npub fn main() -> i64;\n";
    let imp = r#"impl module v6::f64ls;
fn main() -> i64 {
    let src = rt_f64buf_zeros(let 8);
    let dst = rt_f64buf_zeros(let 8);
    let v1 = rt_f64buf_zeros(let 4);
    let v2 = rt_f64buf_zeros(let 4);
    let vr = rt_f64buf_zeros(let 4);
    var i = 0;
    while i < 8 {
        rt_f64buf_set_bits(let src, let i, let rt_f64_from_i64(let i + 1));
        i = i + 1;
    }
    simd_f64x4_load(let rt_f64buf_data(let src), let 0, let rt_f64buf_data(let v1));
    simd_f64x4_load(let rt_f64buf_data(let src), let 4, let rt_f64buf_data(let v2));
    simd_f64x4_sub(let rt_f64buf_data(let v2), let rt_f64buf_data(let v1), let rt_f64buf_data(let vr));
    simd_f64x4_mul(let rt_f64buf_data(let vr), let rt_f64buf_data(let vr), let rt_f64buf_data(let vr));
    simd_f64x4_store(let rt_f64buf_data(let dst), let 0, let rt_f64buf_data(let vr));
    let sum = rt_f64_to_i64(let simd_f64x4_reduce_add(let rt_f64buf_data(let dst)));
    rt_f64buf_drop(let src);
    rt_f64buf_drop(let dst);
    rt_f64buf_drop(let v1);
    rt_f64buf_drop(let v2);
    rt_f64buf_drop(let vr);
    return sum;
}
"#;
    let (ok, _, out) = build_and_run_inline("f64ls", api, imp, &["--release"]);
    assert!(ok);
    // (5-1)^2 * 4 = 16 * 4 = 64 = 0x40
    assert!(out.contains("0x0000000000000040"), "expected 64 (0x40), got {out}");
}

#[test]
fn v6_11_std_simd_exposes_f64x4_api_and_parses_clean() {
    let api_path = workspace_root().join("std/simd/simd.arvel.api");
    let src = fs::read_to_string(&api_path).unwrap();
    for sym in ["f64x4_load", "f64x4_store", "f64x4_splat", "f64x4_add", "f64x4_sub", "f64x4_mul", "f64x4_fma", "f64x4_reduce_add", "f64x4_dot"] {
        assert!(src.contains(sym), "std/simd/simd.arvel.api missing {sym}");
    }
    assert!(arvel_cmd().args(["fmt", "--check"]).arg(workspace_root().join("std/simd")).status().unwrap().success());
}

#[test]
fn v6_12_llvm_ir_emits_f64buf_i32buf_and_fma_v4f64() {
    let dir = make_temp_dir("ir_v6");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("main.arvel.api"), "api module v6::ir;\npub fn main() -> i64;\n").unwrap();
    fs::write(src.join("main.arvel.impl"), "impl module v6::ir;\nfn main() -> i64 {\n    return 0;\n}\n").unwrap();
    let exe = dir.join(if cfg!(windows) { "ir.exe" } else { "ir" });
    let build_dir = dir.join("build");
    assert!(arvel_cmd().args(["build"]).arg(&src).args(["--release", "--out"]).arg(&exe).env("ARVEL_BUILD_DIR", &build_dir).status().unwrap().success());
    let ll = fs::read_to_string(build_dir.join("arvel_build_rel_tier2/main.arvel.impl.ll")).unwrap();
    assert!(ll.contains("@rt_f64buf_get_bits"));
    assert!(ll.contains("@rt_i32buf_get"));
    assert!(ll.contains("@llvm.fma.v4f64"));
    assert!(ll.contains("@simd_f64x4_dot"));
    assert!(!ll.contains("fadd fast") && !ll.contains("fmul fast") && !ll.contains("fsub fast"), "zero -ffast-math invariant violated!");
}

// =========================================================================
// 3. E2E Correctness of All 7 Global Benchmarks (12 tests)
// =========================================================================

#[test]
fn v6_13_binary_trees_arvel_exact_clbg_output_n10() {
    let (_d, exe) = build_global_arvel("binary-trees", "bt_10", &["--release"]);
    let out = Command::new(&exe).env("GLOBAL_BT_N", "10").output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert!(s.contains("stretch tree of depth 11\t check: 4095\n"), "got:\n{s}");
    assert!(s.contains("1024\t trees of depth 4\t check: 31744\n"), "got:\n{s}");
    assert!(s.contains("long lived tree of depth 10\t check: 2047\n"), "got:\n{s}");
}

#[test]
fn v6_14_binary_trees_tier1_matches_tier2_release() {
    let (_d1, e1) = build_global_arvel("binary-trees", "bt_t1", &["--tier1"]);
    let (_d2, e2) = build_global_arvel("binary-trees", "bt_t2", &["--release"]);
    let o1 = Command::new(&e1).env("GLOBAL_BT_N", "8").output().unwrap();
    let o2 = Command::new(&e2).env("GLOBAL_BT_N", "8").output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    assert_eq!(o1.stdout, o2.stdout);
}

#[test]
fn v6_15_n_body_arvel_exact_clbg_initial_and_final_energy() {
    let (_d, exe) = build_global_arvel("n-body", "nb_1000", &["--release"]);
    let out = Command::new(&exe).env("GLOBAL_NBODY_N", "1000").output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let lines: Vec<&str> = s.lines().collect();
    assert_eq!(lines.len(), 2, "expected 2 energy lines, got:\n{s}");
    assert_eq!(lines[0], "-0.169075164");
    assert_eq!(lines[1], "-0.169087605");
}

#[test]
fn v6_16_n_body_tier1_tier2_v3_bit_exact() {
    let (_d1, e1) = build_global_arvel("n-body", "nb_t1", &["--tier1"]);
    let (_d2, e2) = build_global_arvel("n-body", "nb_v3", &["--release", "--target-cpu=x86-64-v3"]);
    let o1 = Command::new(&e1).env("GLOBAL_NBODY_N", "5000").output().unwrap();
    let o2 = Command::new(&e2).env("GLOBAL_NBODY_N", "5000").output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    assert_eq!(o1.stdout, o2.stdout);
}

#[test]
fn v6_17_spectral_norm_arvel_exact_clbg_output() {
    let (_d, exe) = build_global_arvel("spectral-norm", "sn_100", &["--release"]);
    let out = Command::new(&exe).env("GLOBAL_SN_N", "100").output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert_eq!(s, "1.274219991");
}

#[test]
fn v6_18_spectral_norm_multicore_deterministic_across_runs() {
    let (_d, exe) = build_global_arvel("spectral-norm", "sn_det", &["--release"]);
    let o1 = Command::new(&exe).env("GLOBAL_SN_N", "200").output().unwrap().stdout;
    let o2 = Command::new(&exe).env("GLOBAL_SN_N", "200").output().unwrap().stdout;
    let o3 = Command::new(&exe).env("GLOBAL_SN_N", "200").output().unwrap().stdout;
    assert_eq!(o1, o2);
    assert_eq!(o2, o3);
}

#[test]
fn v6_19_mandelbrot_arvel_exact_pbm_header_and_size() {
    let (_d, exe) = build_global_arvel("mandelbrot", "mb_200", &["--release"]);
    let out = Command::new(&exe).env("GLOBAL_MANDEL_N", "200").output().unwrap();
    assert!(out.status.success());
    assert!(out.stdout.starts_with(b"P4\n200 200\n"));
    assert_eq!(out.stdout.len(), b"P4\n200 200\n".len() + 200 * 25);
}

#[test]
fn v6_20_mandelbrot_tier1_matches_tier2_v3_bit_exact() {
    let (_d1, e1) = build_global_arvel("mandelbrot", "mb_t1", &["--tier1"]);
    let (_d2, e2) = build_global_arvel("mandelbrot", "mb_v3", &["--release", "--target-cpu=x86-64-v3"]);
    let o1 = Command::new(&e1).env("GLOBAL_MANDEL_N", "160").output().unwrap();
    let o2 = Command::new(&e2).env("GLOBAL_MANDEL_N", "160").output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    assert_eq!(o1.stdout, o2.stdout);
}

#[test]
fn v6_21_fannkuch_redux_arvel_exact_clbg_n7_and_n9() {
    let (_d, exe) = build_global_arvel("fannkuch-redux", "fk_79", &["--release"]);
    let o7 = Command::new(&exe).env("GLOBAL_FK_N", "7").output().unwrap();
    assert!(o7.status.success());
    let s7 = String::from_utf8_lossy(&o7.stdout).replace("\r\n", "\n");
    assert_eq!(s7, "228\nPfannkuchen(7) = 16\n");

    let o9 = Command::new(&exe).env("GLOBAL_FK_N", "9").output().unwrap();
    assert!(o9.status.success());
    let s9 = String::from_utf8_lossy(&o9.stdout).replace("\r\n", "\n");
    assert_eq!(s9, "8629\nPfannkuchen(9) = 30\n");
}

#[test]
fn v6_22_brainfuck_arvel_executes_hello_world_exact() {
    let (dir, exe) = build_global_arvel("brainfuck", "bf_hw", &["--release"]);
    let hw = dir.join("hello.b");
    fs::write(
        &hw,
        "++++++++[>++++[>++>+++>+++>+<<<<-]>+>+>->>+[<]<-]>>.>---.+++++++..+++.>>.<-.<.+++.------.--------.>>+.>++.",
    )
    .unwrap();
    let out = Command::new(&exe).env("GLOBAL_BF_FILE", &hw).output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Hello World!\n");
}

#[test]
fn v6_23_matmul_arvel_exact_center_cell_n100() {
    let (_d, exe) = build_global_arvel("matmul", "mm_100", &["--release"]);
    let out = Command::new(&exe).env("GLOBAL_MATMUL_N", "100").output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert_eq!(s, "-9.335833");
}

#[test]
fn v6_24_matmul_tier1_matches_tier2_v3_bit_exact() {
    let (_d1, e1) = build_global_arvel("matmul", "mm_t1", &["--tier1"]);
    let (_d2, e2) = build_global_arvel("matmul", "mm_v3", &["--release", "--target-cpu=x86-64-v3"]);
    let o1 = Command::new(&e1).env("GLOBAL_MATMUL_N", "64").output().unwrap();
    let o2 = Command::new(&e2).env("GLOBAL_MATMUL_N", "64").output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    assert_eq!(o1.stdout, o2.stdout);
}

// =========================================================================
// 4. Global Suite Structure, Formatting & hanabi1224 Pack (4 tests)
// =========================================================================

#[test]
fn v6_25_global_suite_all_7_benchmarks_and_5_languages_present() {
    let root = workspace_root().join("bench/global-suite");
    let benches = [
        "binary-trees",
        "n-body",
        "spectral-norm",
        "mandelbrot",
        "fannkuch-redux",
        "brainfuck",
        "matmul",
    ];
    for b in benches {
        assert!(root.join(b).join("c/main.c").exists(), "missing c for {b}");
        assert!(root.join(b).join("rust/main.rs").exists(), "missing rust for {b}");
        assert!(root.join(b).join("zig/main.zig").exists(), "missing zig for {b}");
        assert!(root.join(b).join("go/main.go").exists(), "missing go for {b}");
        assert!(root.join(b).join("arvel/main.arvel.api").exists(), "missing arvel api for {b}");
        assert!(root.join(b).join("arvel/main.arvel.impl").exists(), "missing arvel impl for {b}");
    }
    assert!(root.join("run_global_bench.py").exists());
    assert!(root.join("brainfuck/bench.b").exists());
}

#[test]
fn v6_26_global_suite_all_14_arvel_files_fmt_clean() {
    let st = arvel_cmd()
        .args(["fmt", "--check"])
        .arg(workspace_root().join("bench/global-suite"))
        .status()
        .unwrap();
    assert!(st.success(), "bench/global-suite ARVEL files must pass arvel fmt --check");
}

#[test]
fn v6_27_hanabi1224_pack_readme_and_dockerfile_present() {
    let pack = workspace_root().join("bench/global-suite/hanabi1224-pack");
    let readme = fs::read_to_string(pack.join("README.md")).unwrap();
    let dockerfile = fs::read_to_string(pack.join("Dockerfile")).unwrap();
    assert!(readme.contains("hanabi1224/Programming-Language-Benchmarks"));
    assert!(readme.contains("binarytrees") && readme.contains("mandelbrot"));
    assert!(dockerfile.contains("FROM ubuntu:24.04") && dockerfile.contains("arvel"));
}

#[test]
fn v6_28_ci_workflow_wires_v6_global_bench_and_tsan_gate() {
    let ci = fs::read_to_string(workspace_root().join(".github/workflows/ci.yml")).unwrap();
    assert!(ci.contains("V6-GLOBAL-BENCH"));
    assert!(ci.contains("run_global_bench.py"));
    assert!(ci.contains("V6_GLOBAL_TSAN_VERIFIED: OK"));
}
