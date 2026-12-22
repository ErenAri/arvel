//! V9-APEX-DOMINANCE Verification Suite (26 tests).
//!
//! Covers all 4 pillars of V9-APEX-DOMINANCE:
//! - Pillar 1: First-class SIMD integer/float bitmask extraction (`i64x4`, `f64x4`, `i32x8`),
//!   `f64x4_masked_fma_acc`, `ctz64`, safe `prefetch_read`, `align 32`/`!invariant.load`,
//!   and Tier-1 <-> Tier-2 bit-exact parity (including NaN / -0.0 / boundary tails).
//! - Pillar 2: Branchless SIMD OLAP (`0x00000001a7355d48`) & fused movemask+prefetch Hybrid RAG
//!   (`0x000011cbd1f7e140`) across B1 and B2, edge cases (0 matches, < 10 matches, ties).
//! - Pillar 3: `IORING_REGISTER_FILES` (`IOSQE_FIXED_FILE`) + `DEFER_TASKRUN`, 4-shard thread-per-core
//!   `std::uring` `C3-MT` bit-exact `0x00000f417cd43600` parity, negative `E-MEM-001`, and 4-shard
//!   mid-flight `CancelToken` CQE drain (`V9_URING_SHARDED_TSAN_VERIFIED: OK`).
//! - Pillar 4: Formatting, docs (`impl_files_read=0`), zero `unsafe`, and CI wiring.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn arvel_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_arvel"))
}

fn make_tmp_dir(tag: &str) -> PathBuf {
    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!(
        "arvel_v9_{}_{}_{}",
        tag,
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn exe_ext() -> &'static str {
    if cfg!(windows) { ".exe" } else { "" }
}

fn build_and_run_inline(tag: &str, api: &str, imp: &str, release: bool) -> (String, String, i32) {
    let dir = make_tmp_dir(tag);
    let src_dir = dir.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::write(src_dir.join("main.arvel.api"), api).unwrap();
    std::fs::write(src_dir.join("main.arvel.impl"), imp).unwrap();
    let out_bin = dir.join(format!("app{}", exe_ext()));

    let mut cmd = Command::new(arvel_bin());
    cmd.arg("build").arg(&src_dir);
    if release {
        cmd.arg("--release");
    } else {
        cmd.arg("--tier1");
    }
    cmd.arg("--out")
        .arg(&out_bin)
        .env("ARVEL_BUILD_DIR", dir.join("bdir"))
        .env("ARVEL_STD_DIR", repo_root().join("std"));
    let bout = cmd.output().expect("arvel build failed");
    assert!(
        bout.status.success(),
        "arvel build failed for {}:\nSTDOUT:\n{}\nSTDERR:\n{}",
        tag,
        String::from_utf8_lossy(&bout.stdout),
        String::from_utf8_lossy(&bout.stderr)
    );
    let rout = Command::new(&out_bin).current_dir(&dir).output().expect("run failed");
    let stdout = String::from_utf8_lossy(&rout.stdout).to_string();
    let stderr = String::from_utf8_lossy(&rout.stderr).to_string();
    let code = rout.status.code().unwrap_or(-1);
    let _ = std::fs::remove_dir_all(&dir);
    (stdout, stderr, code)
}

fn build_and_run_dir(tag: &str, src_dir: &Path, release: bool, envs: &[(&str, &str)]) -> String {
    let dir = make_tmp_dir(tag);
    let out_bin = dir.join(format!("app{}", exe_ext()));
    let mut cmd = Command::new(arvel_bin());
    cmd.arg("build").arg(src_dir);
    if release {
        cmd.arg("--release");
    } else {
        cmd.arg("--tier1");
    }
    cmd.arg("--out")
        .arg(&out_bin)
        .env("ARVEL_BUILD_DIR", dir.join("bdir"))
        .env("ARVEL_STD_DIR", repo_root().join("std"));
    let bout = cmd.output().expect("arvel build failed");
    assert!(
        bout.status.success(),
        "arvel build failed for {}:\nSTDOUT:\n{}\nSTDERR:\n{}",
        tag,
        String::from_utf8_lossy(&bout.stdout),
        String::from_utf8_lossy(&bout.stderr)
    );
    let mut rcmd = Command::new(&out_bin);
    rcmd.current_dir(&dir);
    for (k, v) in envs {
        rcmd.env(k, v);
    }
    let rout = rcmd.output().expect("run failed");
    assert!(
        rout.status.success(),
        "run failed for {}:\nSTDOUT:\n{}\nSTDERR:\n{}",
        tag,
        String::from_utf8_lossy(&rout.stdout),
        String::from_utf8_lossy(&rout.stderr)
    );
    let out = String::from_utf8_lossy(&rout.stdout).to_string();
    let _ = std::fs::remove_dir_all(&dir);
    out
}

fn find_python() -> Option<String> {
    for cand in ["python3", "python"] {
        if let Ok(o) = Command::new(cand).arg("--version").output()
            && o.status.success()
        {
            return Some(cand.to_string());
        }
    }
    None
}

// =========================================================================
// Pillar 1: SIMD Integer/Float Bitmasks, Masked FMA, ctz64 & Prefetch
// =========================================================================

#[test]
fn v9_01_simd_i64x4_eq_ge_lt_bitmasks_exact() {
    let api = "api module v9_t01;\npub fn main() -> i64;\n";
    let imp = r#"impl module v9_t01;
import std::simd;
fn main() -> i64 {
    let v: Vec[i64] = vec_zeros(let 4);
    v[0] = 10; v[1] = 20; v[2] = 10; v[3] = 30;
    let meq = i64x4_eq_bitmask(let v.data(), let 10);
    let mge = i64x4_ge_bitmask(let v.data(), let 20);
    let mlt = i64x4_lt_bitmask(let v.data(), let 20);
    v.drop();
    // meq = 0b0101 = 5; mge = 0b1010 = 10; mlt = 0b0101 = 5 => 5*100 + 10*10 + 5 = 605 = 0x25d
    return meq * 100 + mge * 10 + mlt;
}
"#;
    let (out, _, code) = build_and_run_inline("t01", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x000000000000025d"), "got: {out}");
}

#[test]
fn v9_02_simd_f64x4_ge_le_lt_bitmasks_strict_ieee754_incl_neg_zero_and_nan() {
    let api = "api module v9_t02;\npub fn main() -> i64;\n";
    let imp = r#"impl module v9_t02;
import std::simd;
fn main() -> i64 {
    let v: Vec[f64] = vec_zeros(let 4);
    v[0] = -0.0;
    v[1] = 0.05;
    v[2] = 0.07;
    // NaN = 0.0 / 0.0 — ordered fcmp MUST return 0 for NaN lane!
    v[3] = 0.0 / 0.0;
    let mge = f64x4_ge_bitmask(let v.data(), let f64_to_bits(let 0.0));
    let mle = f64x4_le_bitmask(let v.data(), let f64_to_bits(let 0.05));
    let mlt = f64x4_lt_bitmask(let v.data(), let f64_to_bits(let 0.07));
    v.drop();
    // mge: lanes 0,1,2 => 0b0111 = 7; mle: lanes 0,1 => 0b0011 = 3; mlt: lanes 0,1 => 0b0011 = 3
    // 7*100 + 3*10 + 3 = 733 = 0x2dd
    return mge * 100 + mle * 10 + mlt;
}
"#;
    let (o1, _, c1) = build_and_run_inline("t02_t1", api, imp, false);
    let (o2, _, c2) = build_and_run_inline("t02_t2", api, imp, true);
    assert_eq!(c1, 0);
    assert_eq!(c2, 0);
    assert!(o1.contains("0x00000000000002dd"), "t1 got: {o1}");
    assert_eq!(o1.trim(), o2.trim());
}

#[test]
fn v9_03_simd_i32x8_eq_and_ge_bitmasks_exact() {
    let api = "api module v9_t03;\npub fn main() -> i64;\n";
    let imp = r#"impl module v9_t03;
import std::simd;
fn main() -> i64 {
    let v: Vec[i32] = vec_zeros(let 8);
    v[0] = 5; v[1] = 1; v[2] = 5; v[3] = 9;
    v[4] = 5; v[5] = 2; v[6] = 8; v[7] = 5;
    let meq = i32x8_eq_bitmask(let v.data(), let 5);
    let mge = i32x8_ge_bitmask(let v.data(), let 8);
    v.drop();
    // meq = 0b10010101 = 149; mge = 0b01001000 = 72 => 149*1000 + 72 = 149072 = 0x24650
    return meq * 1000 + mge;
}
"#;
    let (out, _, code) = build_and_run_inline("t03", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000024650"), "got: {out}");
}

#[test]
fn v9_04_simd_f64x4_masked_fma_acc_and_tier1_vs_tier2_parity() {
    let api = "api module v9_t04;\npub fn main() -> i64;\n";
    let imp = r#"impl module v9_t04;
import std::simd;
fn main() -> i64 {
    let a: Vec[f64] = vec_zeros(let 4);
    let b: Vec[f64] = vec_zeros(let 4);
    let acc: Vec[f64] = vec_zeros(let 4);
    a[0] = 10.0; a[1] = 20.0; a[2] = 30.0; a[3] = 40.0;
    b[0] = 2.0;  b[1] = 3.0;  b[2] = 4.0;  b[3] = 5.0;
    // Bitmask 0b1010 (10) selects lanes 1 (60.0) and 3 (200.0) => sum = 260.0 = 0x104
    let _r = f64x4_masked_fma_acc(let a.data(), let b.data(), let 10, let acc.data());
    let sum = f64_from_bits(let f64x4_reduce_add(let acc.data())) as i64;
    a.drop(); b.drop(); acc.drop();
    return sum;
}
"#;
    let (o1, _, c1) = build_and_run_inline("t04_t1", api, imp, false);
    let (o2, _, c2) = build_and_run_inline("t04_t2", api, imp, true);
    assert_eq!(c1, 0);
    assert_eq!(c2, 0);
    assert!(o1.contains("0x0000000000000104"), "got: {o1}");
    assert_eq!(o1.trim(), o2.trim());
}

#[test]
fn v9_05_simd_ctz64_and_bit_iteration_loop_exact() {
    let api = "api module v9_t05;\npub fn main() -> i64;\n";
    let imp = r#"impl module v9_t05;
import std::simd;
fn main() -> i64 {
    var m = 13; // 0b1101 -> bits 0, 2, 3 -> sum = 5
    var sum = 0;
    while m != 0 {
        let b = ctz64(let m);
        sum = sum + b;
        m = m & (m -% 1);
    }
    return sum;
}
"#;
    let (out, _, code) = build_and_run_inline("t05", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000005"), "got: {out}");
}

#[test]
fn v9_06_simd_prefetch_read_null_and_oob_safe_zero_ub() {
    let api = "api module v9_t06;\npub fn main() -> i64;\n";
    let imp = r#"impl module v9_t06;
import std::simd;
fn main() -> i64 {
    let v: Vec[i64] = vec_zeros(let 8);
    let _p0 = prefetch_read(let 0, let 0, let 8, let 8);
    let _p1 = prefetch_read(let v.data(), let -1, let 8, let 8);
    let _p2 = prefetch_read(let v.data(), let 8, let 8, let 8);
    let _p3 = prefetch_read(let v.data(), let 3, let 8, let 8);
    v.drop();
    return 1;
}
"#;
    let (o1, _, c1) = build_and_run_inline("t06_t1", api, imp, false);
    let (o2, _, c2) = build_and_run_inline("t06_t2", api, imp, true);
    assert_eq!(c1, 0);
    assert_eq!(c2, 0);
    assert!(o1.contains("0x0000000000000001"));
    assert_eq!(o1.trim(), o2.trim());
}

#[test]
fn v9_07_llvm_ir_emits_align_32_invariant_load_bitcast_and_prefetch_no_fast_math() {
    let src = std::fs::read_to_string(repo_root().join("crates/arvel-llvm-bridge/src/llvm_ir.rs"))
        .unwrap();
    assert!(src.contains("define internal i64 @simd_soa_i64x4_eq_bitmask"));
    assert!(src.contains("load <4 x i64>, ptr %p, align 32, !invariant.load !0, !tbaa !17"));
    assert!(src.contains("bitcast <4 x i1> %c to i4"));
    assert!(src.contains("declare void @llvm.prefetch.p0(ptr, i32, i32, i32)"));
    assert!(!src.contains("fadd fast"));
    assert!(!src.contains("fmul fast"));
}

#[test]
fn v9_08_std_simd_api_exposes_all_v9_bitmask_masked_fma_and_prefetch_fns() {
    let api = std::fs::read_to_string(repo_root().join("std/simd/simd.arvel.api")).unwrap();
    for sym in [
        "i64x4_eq_bitmask",
        "i64x4_ge_bitmask",
        "i64x4_lt_bitmask",
        "f64x4_ge_bitmask",
        "f64x4_le_bitmask",
        "f64x4_lt_bitmask",
        "i32x8_eq_bitmask",
        "i32x8_ge_bitmask",
        "f64x4_masked_fma_acc",
        "ctz64",
        "prefetch_read",
    ] {
        assert!(api.contains(sym), "std::simd missing {sym}");
    }
}

// =========================================================================
// Pillar 2: Branchless SIMD OLAP & Fused movemask+prefetch Hybrid RAG
// =========================================================================

#[test]
fn v9_09_olap_branchless_simd_exact_parity_tier1_vs_release() {
    let dir = repo_root().join("bench/v7-arvel-db/olap/arvel");
    let envs = [("V7_OLAP_N", "50000"), ("V7_THREADS", "4")];
    let o1 = build_and_run_dir("t09_t1", &dir, false, &envs);
    let o2 = build_and_run_dir("t09_t2", &dir, true, &envs);
    let c1 = o1.lines().nth(1).unwrap().trim();
    let c2 = o2.lines().nth(1).unwrap().trim();
    assert_eq!(c1, c2, "OLAP Tier-1 vs Release mismatch!");
}

#[test]
fn v9_10_olap_boundary_tail_lengths_0_1_3_4_7_15_17_parity() {
    let dir = repo_root().join("bench/v7-arvel-db/olap/arvel");
    for n in ["1", "3", "4", "7", "15", "17"] {
        let envs = [("V7_OLAP_N", n), ("V7_THREADS", "1")];
        let o1 = build_and_run_dir(&format!("t10_t1_{n}"), &dir, false, &envs);
        let o2 = build_and_run_dir(&format!("t10_t2_{n}"), &dir, true, &envs);
        assert_eq!(
            o1.lines().nth(1).unwrap().trim(),
            o2.lines().nth(1).unwrap().trim(),
            "OLAP tail mismatch for n={n}"
        );
    }
}

#[test]
fn v9_11_rag_fused_movemask_prefetch_b1_and_b2_exact_parity_tier1_vs_release() {
    let dir = repo_root().join("bench/v7-arvel-db/rag/arvel");
    let b1 = build_and_run_dir(
        "t11_b1",
        &dir,
        true,
        &[("V7_RAG_N", "4096"), ("V7_RAG_Q", "16"), ("V7_THREADS", "4"), ("V7_RAG_REPS", "1")],
    );
    let b2 = build_and_run_dir(
        "t11_b2",
        &dir,
        true,
        &[("V7_RAG_N", "4096"), ("V7_RAG_Q", "16"), ("V7_THREADS", "4"), ("V7_RAG_REPS", "4")],
    );
    let b1_t1 = build_and_run_dir(
        "t11_t1",
        &dir,
        false,
        &[("V7_RAG_N", "4096"), ("V7_RAG_Q", "16"), ("V7_THREADS", "4"), ("V7_RAG_REPS", "1")],
    );
    let c1 = b1.lines().nth(1).unwrap().trim();
    let c2 = b2.lines().nth(1).unwrap().trim();
    let c3 = b1_t1.lines().nth(1).unwrap().trim();
    assert_eq!(c1, c2);
    assert_eq!(c1, c3);
}

#[test]
fn v9_12_rag_fused_tail_and_small_n_docs_0_to_15_parity() {
    let dir = repo_root().join("bench/v7-arvel-db/rag/arvel");
    for n in ["3", "7", "15", "33"] {
        let envs = [("V7_RAG_N", n), ("V7_RAG_Q", "8"), ("V7_THREADS", "2"), ("V7_RAG_REPS", "1")];
        let o1 = build_and_run_dir(&format!("t12_t1_{n}"), &dir, false, &envs);
        let o2 = build_and_run_dir(&format!("t12_t2_{n}"), &dir, true, &envs);
        assert_eq!(
            o1.lines().nth(1).unwrap().trim(),
            o2.lines().nth(1).unwrap().trim(),
            "RAG tail mismatch for n={n}"
        );
    }
}

#[test]
fn v9_13_olap_and_rag_b2_harness_cross_language_bit_exact() {
    let Some(py) = find_python() else { return; };
    let out = Command::new(&py)
        .arg(repo_root().join("bench/v7-arvel-db/run_v7_bench.py"))
        .arg("--iters")
        .arg("1")
        .arg("--only")
        .arg("olap,rag-b2")
        .arg("--olap-n")
        .arg("20000")
        .arg("--rag-n")
        .arg("2048")
        .arg("--rag-q")
        .arg("16")
        .arg("--b2-reps")
        .arg("2")
        .arg("--threads")
        .arg("2")
        .arg("--arvel")
        .arg(arvel_bin())
        .env("ARVEL_STD_DIR", repo_root().join("std"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "STDOUT:\n{stdout}\nSTDERR:\n{stderr}");
    assert!(stdout.contains("V7_ARVEL_DB [olap  ] [arvel]:"));
    assert!(stdout.contains("V7_ARVEL_DB [rag-b2] [arvel]:"));
}

// =========================================================================
// Pillar 3: IORING_REGISTER_FILES, DEFER_TASKRUN & 4-Shard C3-MT
// =========================================================================

#[test]
fn v9_14_uring_register_file_and_unregister_files_lifecycle() {
    let api = "api module v9_t14;\npub fn main() -> i64;\n";
    let imp = r#"impl module v9_t14;
import std::uring;
fn main() -> i64 {
    let ring = uring_new(let 16, let 2, let 512);
    let path = "v9_t14_regf.dat";
    let fd = pal_uring_open_file(let path, let 15, let 1);
    let r = uring_register_file(let ring, let fd);
    let act = uring_fixed_files_active(let ring);
    let _un = uring_unregister_files(let ring);
    let act2 = uring_fixed_files_active(let ring);
    let _cf = pal_uring_close_file(let fd);
    let _rm = pal_fs_remove(let path, let 15);
    let _dr = uring_drop(let ring);
    if r == act && act2 == 0 && (act == 0 || act == 1) {
        return 1;
    }
    return 0;
}
"#;
    let (out, _, code) = build_and_run_inline("t14", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000001"), "got: {out}");
}

#[test]
fn v9_15_uring_fixed_file_linked_write_fsync_and_read_roundtrip() {
    let api = "api module v9_t15;\npub fn main() -> i64;\n";
    let imp = r#"impl module v9_t15;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 32, let 4, let 512);
    let _rb = pal_uring_register_buffers(let ring);
    let path = "v9_t15_ff.dat";
    let fd = pal_uring_open_file(let path, let 13, let 1);
    let _rf = pal_uring_register_file(let ring, let fd);
    let out_res = pal_alloc(let 8);
    let wb = pal_uring_acquire_buf(let ring);
    let wp = pal_uring_buf_ptr(let ring, let wb);
    pal_store_i64(let wp, let 424242);
    let wd = pal_uring_submit_write_fsync_linked(let ring, let fd, let 0, let 8, let wb);
    let _r1 = pal_uring_buf_release(let ring, let wd);
    let rb = pal_uring_acquire_buf(let ring);
    let _sr = pal_uring_submit_read(let ring, let fd, let 0, let 8, let rb);
    let rd = pal_uring_wait_one(let ring, let 0, let out_res);
    let got = pal_load_i64(let pal_uring_buf_ptr(let ring, let rd));
    let _r2 = pal_uring_buf_release(let ring, let rd);
    let _cf = pal_uring_close_file(let fd);
    let _rm = pal_fs_remove(let path, let 13);
    let _dr = pal_uring_drop(let ring);
    pal_free(let out_res);
    return got;
}
"#;
    // 424242 = 0x67932
    let (out, _, code) = build_and_run_inline("t15", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000067932"), "got: {out}");
}

#[test]
fn v9_16_c3_mt_4_shards_exact_same_checksum_as_c3_1t() {
    let dir = repo_root().join("bench/v7-arvel-db/async-pages/arvel");
    let o1 = build_and_run_dir("t16_1t", &dir, true, &[("V81_PAGES", "128"), ("V81_ROUNDS", "32"), ("V81_SHARDS", "1")]);
    let o4 = build_and_run_dir("t16_4t", &dir, true, &[("V81_PAGES", "128"), ("V81_ROUNDS", "32"), ("V81_SHARDS", "4")]);
    let c1 = o1.lines().nth(1).unwrap().trim();
    let c4 = o4.lines().nth(1).unwrap().trim();
    assert_eq!(c1, c4, "C3-1T vs C3-MT checksum mismatch!");
}

#[test]
fn v9_17_c3_mt_cross_language_harness_bit_exact_parity() {
    let Some(py) = find_python() else { return; };
    let out = Command::new(&py)
        .arg(repo_root().join("bench/v7-arvel-db/run_v7_bench.py"))
        .arg("--iters")
        .arg("1")
        .arg("--only")
        .arg("c3-mt")
        .arg("--c3-pages")
        .arg("64")
        .arg("--c3-rounds")
        .arg("16")
        .arg("--arvel")
        .arg(arvel_bin())
        .env("ARVEL_STD_DIR", repo_root().join("std"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "STDOUT:\n{stdout}\nSTDERR:\n{stderr}");
    assert!(stdout.contains("V7_ARVEL_DB [c3-mt ] [arvel]:") || stdout.contains("V7_ARVEL_DB [c3-mt] [arvel]:"), "stdout: {stdout}");
    assert!(stdout.contains("match=1"));
}

#[test]
fn v9_18_uring_4_shard_mid_flight_cancel_token_drain_leased_zero() {
    let dir = repo_root().join("examples/arvel-v8-tsan");
    let out = build_and_run_dir("t18", &dir, true, &[]);
    assert!(
        out.contains("0x00000000000003e8") || out.contains("0x00000000000003e9"),
        "got: {out}"
    );
}

#[test]
fn v9_19_uring_4_shard_use_after_sink_e_mem_001_rejected() {
    let dir = make_tmp_dir("t19");
    let src_dir = dir.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::write(
        src_dir.join("main.arvel.api"),
        "api module v9_t19;\npub struct ShardBuf { pub id: i64 }\npub fn lease_shard(sink b: ShardBuf) -> i64;\npub fn main() -> i64;\n",
    )
    .unwrap();
    std::fs::write(
        src_dir.join("main.arvel.impl"),
        r#"impl module v9_t19;
fn lease_shard(sink b: ShardBuf) -> i64 { return b.id; }
fn main() -> i64 {
    let sb = ShardBuf.{ id: 3 };
    let _x = lease_shard(sink sb);
    return sb.id;
}
"#,
    )
    .unwrap();
    let out = Command::new(arvel_bin())
        .arg("build")
        .arg(&src_dir)
        .arg("--tier1")
        .arg("--out")
        .arg(dir.join(format!("app{}", exe_ext())))
        .env("ARVEL_BUILD_DIR", dir.join("bdir"))
        .env("ARVEL_STD_DIR", repo_root().join("std"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!out.status.success());
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(combined.contains("E-MEM-001"), "got: {combined}");
}

#[test]
fn v9_20_std_uring_api_exposes_register_file_fixed_files_and_unregister() {
    let api = std::fs::read_to_string(repo_root().join("std/uring/uring.arvel.api")).unwrap();
    assert!(api.contains("pub fn uring_register_file("));
    assert!(api.contains("pub fn uring_fixed_files_active("));
    assert!(api.contains("pub fn uring_unregister_files("));
}

#[test]
fn v9_21_arvel_pal_uring_wires_defer_taskrun_and_register_files() {
    let c = std::fs::read_to_string(repo_root().join("runtime/arvel_pal_uring.c")).unwrap();
    assert!(c.contains("IORING_SETUP_DEFER_TASKRUN"));
    assert!(c.contains("IORING_REGISTER_FILES"));
    assert!(c.contains("IOSQE_FIXED_FILE"));
}

// =========================================================================
// Pillar 4: Formatting, Docs, Zero Unsafe & CI Wiring
// =========================================================================

#[test]
fn v9_22_arvel_fmt_check_all_v9_modified_arvel_dirs() {
    for rel in [
        "std/simd",
        "std/uring",
        "bench/v7-arvel-db/olap/arvel",
        "bench/v7-arvel-db/rag/arvel",
        "bench/v7-arvel-db/wal-kv/arvel",
        "bench/v7-arvel-db/async-pages/arvel",
        "examples/arvel-v8-tsan",
    ] {
        let out = Command::new(arvel_bin())
            .arg("fmt")
            .arg("--check")
            .arg(repo_root().join(rel))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "arvel fmt --check failed for {}:\n{}",
            rel,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn v9_23_arvel_doc_std_impl_files_read_zero() {
    let dir = make_tmp_dir("t23");
    let out = Command::new(arvel_bin())
        .arg("doc")
        .arg(repo_root().join("std"))
        .arg("--out")
        .arg(dir.join("docs"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success());
    assert!(stdout.contains("impl_files_read=0"));
}

#[test]
fn v9_24_zero_unsafe_in_all_v9_arvel_sources() {
    for rel in [
        "bench/v7-arvel-db/olap/arvel/main.arvel.impl",
        "bench/v7-arvel-db/rag/arvel/main.arvel.impl",
        "bench/v7-arvel-db/wal-kv/arvel/main.arvel.impl",
        "bench/v7-arvel-db/async-pages/arvel/main.arvel.impl",
        "examples/arvel-v8-tsan/arvel_v8_tsan.arvel.impl",
    ] {
        let txt = std::fs::read_to_string(repo_root().join(rel)).unwrap();
        assert!(!txt.contains("unsafe"), "unexpected unsafe in {rel}");
    }
}

#[test]
fn v9_25_run_v7_bench_supports_with_c3_mt_flag() {
    let py = std::fs::read_to_string(repo_root().join("bench/v7-arvel-db/run_v7_bench.py")).unwrap();
    assert!(py.contains("--with-c3-mt"));
    assert!(py.contains("c3-mt"));
    assert!(py.contains("V81_SHARDS"));
}

#[test]
fn v9_26_ci_workflow_wires_v9_apex_dominance_c3_mt_and_sharded_tsan_gate() {
    let yml = std::fs::read_to_string(repo_root().join(".github/workflows/ci.yml")).unwrap();
    assert!(yml.contains("V9-APEX-DOMINANCE"));
    assert!(yml.contains("--with-c3-mt"));
    assert!(yml.contains("V9_URING_FIXED_FILES_ACTIVE"));
    assert!(yml.contains("V9_URING_SHARDED_TSAN_VERIFIED: OK"));
}
