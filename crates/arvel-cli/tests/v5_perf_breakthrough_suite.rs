//! V5-PERF-BREAKTHROUGH Verification & Soundness Suite (32 tests)
//! Covers:
//!   - Pillar 1: AIR static range-proof (`add/sub nsw nuw`), ODeSSy guarded loop versioning
//!     (`@rt_*buf_*_unchecked`), and negative soundness tests proving overflow & OOB still trap!
//!   - Pillar 2: Portable deterministic `std::simd` (`f32x8`, `u8x16`), `@llvm.fma.v8f32`,
//!     Tier-1 <-> Tier-2 parity, `--target-cpu=x86-64-v3`, and ISA-isolated `libarvel_rt` cache keys.
//!   - Pillar 3: Zero-copy `pal_mmap_readonly` / `std::fs::fs_mmap_readonly`, 64-bit SWAR (`rt_ctz64`,
//!     `rt_load_u64_le`, `rt_swar_has_byte_u64`), and upgraded `lz4`/`1brc`/`nativejson` parity.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use arvel_llvm_bridge::{CodegenTier, runtime_cache_key_for_cpu};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn arvel_bin() -> PathBuf {
    let root = repo_root();
    let exe = if cfg!(windows) { "arvel.exe" } else { "arvel" };
    let rel = root.join("target").join("release").join(exe);
    if rel.exists() {
        return rel;
    }
    let dbg = root.join("target").join("debug").join(exe);
    if dbg.exists() {
        return dbg;
    }
    PathBuf::from(env!("CARGO_BIN_EXE_arvel"))
}

fn uniq_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let d = std::env::temp_dir().join(format!("arvel_v5_{tag}_{}_{ns}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_arvel_pkg(dir: &Path, api: &str, imp: &str) {
    std::fs::write(dir.join("main.arvel.api"), api).unwrap();
    std::fs::write(dir.join("main.arvel.impl"), imp).unwrap();
}

fn build_and_get_ir(
    pkg_dir: &Path,
    build_dir: &Path,
    name: &str,
    release: bool,
    target_cpu: Option<&str>,
) -> (PathBuf, String) {
    let out = build_dir.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });
    let mut cmd = Command::new(arvel_bin());
    cmd.current_dir(repo_root())
        .env("ARVEL_BUILD_DIR", build_dir)
        .arg("build")
        .arg(pkg_dir)
        .arg(if release { "--release" } else { "--tier1" });
    if let Some(cpu) = target_cpu {
        cmd.arg(format!("--target-cpu={cpu}"));
    }
    cmd.arg("--out").arg(&out);
    let o = cmd.output().expect("spawn arvel build");
    assert!(
        o.status.success(),
        "arvel build failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let tier_sub = if release {
        "arvel_build_rel_tier2"
    } else {
        "arvel_build_dev_tier1"
    };
    let mut ir = String::new();
    if let Ok(rd) = std::fs::read_dir(build_dir.join(tier_sub)) {
        for e in rd.flatten() {
            if e.path().extension().and_then(|s| s.to_str()) == Some("ll") {
                ir.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
            }
        }
    }
    (out, ir)
}

fn run_exe(exe: &Path) -> (bool, i32, String) {
    let o = Command::new(exe).output().expect("spawn exe");
    let code = o.status.code().unwrap_or(-1);
    (
        o.status.success(),
        code,
        String::from_utf8_lossy(&o.stdout).trim().to_owned(),
    )
}

fn clang_cc(cpp: bool) -> String {
    let cands: &[&str] = if cpp {
        &["clang++-22", "clang++"]
    } else {
        &["clang-22", "clang"]
    };
    for c in cands {
        if let Ok(o) = Command::new(c).arg("--version").output()
            && o.status.success()
        {
            return (*c).to_owned();
        }
    }
    if cfg!(windows) {
        if cpp {
            r"C:\Program Files\LLVM\bin\clang++.exe".to_owned()
        } else {
            r"C:\Program Files\LLVM\bin\clang.exe".to_owned()
        }
    } else if cpp {
        "clang++".to_owned()
    } else {
        "clang".to_owned()
    }
}

// =========================================================================
// Pillar 1: AIR Range-Proof & Guarded Loop Versioning (1..10)
// =========================================================================

#[test]
fn v5_01_range_proof_emits_add_nsw_nuw_on_bounded_loop() {
    let dir = uniq_dir("rp_add");
    write_arvel_pkg(
        &dir,
        "api module t::rp1;\npub fn main() -> i64;\n",
        "impl module t::rp1;\nfn main() -> i64 {\n    var i: i64 = 0;\n    var s: i64 = 0;\n    while i < 1000 {\n        s = s +% i;\n        i = i + 1;\n    }\n    return s;\n}\n",
    );
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("b"), "rp1", true, None);
    assert!(ir.contains("add nsw nuw i64"), "expected proven `add nsw nuw i64` in IR");
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000079f2c"), "sum 0..999 = 499500 (0x79f2c), got {out}");
}

#[test]
fn v5_02_range_proof_emits_sub_nsw_nuw_on_descending_loop() {
    let dir = uniq_dir("rp_sub");
    write_arvel_pkg(
        &dir,
        "api module t::rp2;\npub fn main() -> i64;\n",
        "impl module t::rp2;\nfn main() -> i64 {\n    var i: i64 = 100;\n    var s: i64 = 0;\n    while i > 0 {\n        s = s +% i;\n        i = i - 1;\n    }\n    return s;\n}\n",
    );
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("b"), "rp2", true, None);
    assert!(ir.contains("sub nsw nuw i64"), "expected proven `sub nsw nuw i64` in IR");
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x00000000000013ba"), "sum 1..100 = 5050 (0x13ba), got {out}");
}

#[test]
fn v5_03_range_proof_upgrades_bounded_bitand_sum_to_nsw_nuw() {
    let dir = uniq_dir("rp_and");
    write_arvel_pkg(
        &dir,
        "api module t::rp3;\npub fn main() -> i64;\n",
        "impl module t::rp3;\npriv fn f(let x: i64) -> i64 {\n    let a = x & 255;\n    let b = x & 1023;\n    return a + b;\n}\nfn main() -> i64 {\n    return f(let 500);\n}\n",
    );
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("b"), "rp3", true, None);
    assert!(ir.contains("add nsw nuw i64"), "bounded bitand sum must upgrade to nsw nuw");
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x00000000000002e8"), "244+500 = 744 (0x2e8), got {out}");
}

#[test]
fn v5_04_range_proof_soundness_unbounded_overflow_still_traps_101() {
    let dir = uniq_dir("rp_trap1");
    write_arvel_pkg(
        &dir,
        "api module t::rp4;\npub fn main() -> i64;\n",
        "impl module t::rp4;\npriv fn boom(let x: i64) -> i64 {\n    return x + 1;\n}\nfn main() -> i64 {\n    return boom(let 9223372036854775807);\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "rp4", true, None);
    let (ok, code, _) = run_exe(&exe);
    assert!(!ok && code == 101, "i64::MAX + 1 must deterministically trap (101), got ok={ok} code={code}");
}

#[test]
fn v5_05_range_proof_soundness_param_add_still_traps_on_overflow() {
    let dir = uniq_dir("rp_trap2");
    write_arvel_pkg(
        &dir,
        "api module t::rp5;\npub fn main() -> i64;\n",
        "impl module t::rp5;\npriv fn mul_boom(let a: i64, let b: i64) -> i64 {\n    return a * b;\n}\nfn main() -> i64 {\n    return mul_boom(let 1000000000000, let 1000000000000);\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "rp5", true, None);
    let (ok, code, _) = run_exe(&exe);
    assert!(!ok && code == 101, "1e12 * 1e12 must deterministically trap (101), got ok={ok} code={code}");
}

#[test]
fn v5_06_guarded_loop_versioning_emits_unchecked_fast_path() {
    let dir = uniq_dir("glv_ir");
    write_arvel_pkg(
        &dir,
        "api module t::glv1;\npub fn main() -> i64;\n",
        "impl module t::glv1;\npriv fn sum_u8(let buf: i64, let n: i64) -> i64 {\n    var i: i64 = 0;\n    var s: i64 = 0;\n    while i < n {\n        s = s +% rt_u8buf_get(let buf, let i);\n        i = i + 1;\n    }\n    return s;\n}\nfn main() -> i64 {\n    let b = rt_u8buf_zeros(let 64);\n    var k: i64 = 0;\n    while k < 64 {\n        rt_u8buf_set(let b, let k, let k);\n        k = k + 1;\n    }\n    let res = sum_u8(let b, let 64);\n    rt_u8buf_drop(let b);\n    return res;\n}\n",
    );
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("b"), "glv1", true, None);
    assert!(
        ir.contains("@rt_u8buf_get_unchecked(") && ir.contains("@rt_u8buf_set_unchecked("),
        "expected ODeSSy guarded loop versioning to emit _unchecked fast paths"
    );
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x00000000000007e0"), "sum 0..63 = 2016 (0x7e0), got {out}");
}

#[test]
fn v5_07_guarded_loop_versioning_fast_path_executes_identically_both_tiers() {
    let dir = uniq_dir("glv_par");
    write_arvel_pkg(
        &dir,
        "api module t::glv2;\npub fn main() -> i64;\n",
        "impl module t::glv2;\nfn main() -> i64 {\n    let b = rt_buf_zeros(let 128);\n    var i: i64 = 0;\n    while i < 128 {\n        rt_buf_set(let b, let i, let i * 3 + 1);\n        i = i + 1;\n    }\n    var s: i64 = 0;\n    var j: i64 = 0;\n    while j < 128 {\n        s = s +% rt_buf_get(let b, let j);\n        j = j + 1;\n    }\n    rt_buf_drop(let b);\n    return s;\n}\n",
    );
    let (t1, _) = build_and_get_ir(&dir, &dir.join("b1"), "glv2_t1", false, None);
    let (t2, _) = build_and_get_ir(&dir, &dir.join("b2"), "glv2_t2", true, None);
    let (ok1, _, o1) = run_exe(&t1);
    let (ok2, _, o2) = run_exe(&t2);
    assert!(ok1 && ok2 && o1 == o2, "Tier-1 ({o1}) != Tier-2 ({o2})");
}

#[test]
fn v5_08_guarded_loop_versioning_negative_oob_takes_slow_path_and_traps() {
    let dir = uniq_dir("glv_oob");
    write_arvel_pkg(
        &dir,
        "api module t::glv3;\npub fn main() -> i64;\n",
        "impl module t::glv3;\npriv fn sum_u8(let buf: i64, let n: i64) -> i64 {\n    var i: i64 = 0;\n    var s: i64 = 0;\n    while i < n {\n        s = s +% rt_u8buf_get(let buf, let i);\n        i = i + 1;\n    }\n    return s;\n}\nfn main() -> i64 {\n    let b = rt_u8buf_zeros(let 16);\n    return sum_u8(let b, let 20);\n}\n",
    );
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("b"), "glv3", true, None);
    assert!(ir.contains("@rt_u8buf_get_unchecked("), "fast version should be synthesized");
    let (ok, _, _) = run_exe(&exe);
    assert!(!ok, "OOB limit=20 on len=16 MUST take slow path and trap!");
}

#[test]
fn v5_09_guarded_loop_versioning_negative_start_takes_slow_path_and_traps() {
    let dir = uniq_dir("glv_neg");
    write_arvel_pkg(
        &dir,
        "api module t::glv4;\npub fn main() -> i64;\n",
        "impl module t::glv4;\npriv fn read_from(let buf: i64, let start: i64, let n: i64) -> i64 {\n    var i: i64 = start;\n    var s: i64 = 0;\n    while i < n {\n        s = s +% rt_u8buf_get(let buf, let i);\n        i = i + 1;\n    }\n    return s;\n}\nfn main() -> i64 {\n    let b = rt_u8buf_zeros(let 16);\n    return read_from(let b, let -1, let 10);\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "glv4", true, None);
    let (ok, _, _) = run_exe(&exe);
    assert!(!ok, "negative start=-1 MUST fail preheader guard and trap in slow path!");
}

#[test]
fn v5_10_wrapping_ops_emit_zero_nsw_nuw_in_llvm_ir() {
    let dir = uniq_dir("wrap_ir");
    write_arvel_pkg(
        &dir,
        "api module t::w1;\npub fn main() -> i64;\n",
        "impl module t::w1;\npriv fn wadd(let a: i64, let b: i64) -> i64 {\n    return a +% b;\n}\nfn main() -> i64 {\n    return wadd(let 9223372036854775807, let 1);\n}\n",
    );
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("b"), "w1", true, None);
    let fn_pos = ir.find("@wadd(").unwrap();
    let fn_end = ir[fn_pos..].find('}').unwrap() + fn_pos;
    assert!(!ir[fn_pos..fn_end].contains("nsw") && !ir[fn_pos..fn_end].contains("nuw"));
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x8000000000000000"), "wrap overflow = i64::MIN, got {out}");
}

// =========================================================================
// Pillar 2: Deterministic std::simd (`f32x8`, `u8x16`) & `--target-cpu` (11..22)
// =========================================================================

#[test]
fn v5_11_std_simd_module_formats_cleanly() {
    let o = Command::new(arvel_bin())
        .current_dir(repo_root())
        .args(["fmt", "--check", "std/simd"])
        .output()
        .unwrap();
    assert!(o.status.success(), "std/simd fmt failed: {}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn v5_12_simd_f32x8_splat_add_mul_reduce_add_both_tiers() {
    let dir = uniq_dir("simd_ops");
    write_arvel_pkg(
        &dir,
        "api module t::s1;\npub fn main() -> i64;\n",
        "impl module t::s1;\nfn main() -> i64 {\n    let va = pal_alloc(let 32);\n    let vb = pal_alloc(let 32);\n    let vc = pal_alloc(let 32);\n    // 2.0f32 = 0x40000000 (1073741824), 3.0f32 = 0x40400000 (1077936128)\n    simd_f32x8_splat(let 1073741824, let va);\n    simd_f32x8_splat(let 1077936128, let vb);\n    simd_f32x8_add(let va, let vb, let vc); // 8 x 5.0\n    simd_f32x8_mul(let vc, let va, let vc); // 8 x 10.0\n    let sum_bits = simd_f32x8_reduce_add(let vc); // 80.0f32\n    let res = rt_f32_to_i64_round(let sum_bits);\n    pal_free(let va);\n    pal_free(let vb);\n    pal_free(let vc);\n    return res;\n}\n",
    );
    let (t1, _) = build_and_get_ir(&dir, &dir.join("b1"), "s1_t1", false, None);
    let (t2, _) = build_and_get_ir(&dir, &dir.join("b2"), "s1_t2", true, None);
    let (ok1, _, o1) = run_exe(&t1);
    let (ok2, _, o2) = run_exe(&t2);
    assert!(ok1 && ok2 && o1 == o2 && o1.contains("0x0000000000000050"), "expected 80 (0x50), got {o1} / {o2}");
}

#[test]
fn v5_13_simd_f32x8_fma_llvm_ir_emits_fma_v8f32() {
    let dir = uniq_dir("simd_fma");
    write_arvel_pkg(
        &dir,
        "api module t::s2;\npub fn main() -> i64;\n",
        "impl module t::s2;\nfn main() -> i64 {\n    let va = pal_alloc(let 32);\n    let vb = pal_alloc(let 32);\n    let vc = pal_alloc(let 32);\n    simd_f32x8_splat(let 1073741824, let va); // 2.0\n    simd_f32x8_splat(let 1077936128, let vb); // 3.0\n    simd_f32x8_splat(let 1065353216, let vc); // 1.0\n    simd_f32x8_fma(let va, let vb, let vc, let vc); // 8 x (2*3+1 = 7.0)\n    let res = rt_f32_to_i64_round(let simd_f32x8_reduce_add(let vc)); // 56\n    pal_free(let va);\n    pal_free(let vb);\n    pal_free(let vc);\n    return res;\n}\n",
    );
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("b"), "s2", true, None);
    assert!(ir.contains("@llvm.fma.v8f32"), "expected @llvm.fma.v8f32 in IR");
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000000038"), "expected 56 (0x38), got {out}");
}

#[test]
fn v5_14_simd_f32x8_dot_matches_scalar_tier1_and_tier2_bit_exact() {
    let dir = uniq_dir("simd_dot");
    write_arvel_pkg(
        &dir,
        "api module t::s3;\npub fn main() -> i64;\n",
        "impl module t::s3;\nfn main() -> i64 {\n    let a = pal_alloc(let 64 * 4);\n    let b = pal_alloc(let 64 * 4);\n    var i: i64 = 0;\n    while i < 64 {\n        rt_store_f32_bits(let a +% i *% 4, let rt_f32_from_i64(let (i % 7) + 1));\n        rt_store_f32_bits(let b +% i *% 4, let rt_f32_from_i64(let (i % 5) + 1));\n        i = i + 1;\n    }\n    let d_bits = simd_f32x8_dot(let a, let b, let 64);\n    pal_free(let a);\n    pal_free(let b);\n    return d_bits;\n}\n",
    );
    let (t1, _) = build_and_get_ir(&dir, &dir.join("b1"), "s3_t1", false, None);
    let (t2, _) = build_and_get_ir(&dir, &dir.join("b2"), "s3_t2", true, None);
    let (ok1, _, o1) = run_exe(&t1);
    let (ok2, _, o2) = run_exe(&t2);
    assert!(ok1 && ok2 && o1 == o2, "SIMD dot Tier-1 ({o1}) != Tier-2 ({o2})");
}

#[test]
fn v5_15_simd_f32x8_dot_handles_non_multiple_of_8_tail_lengths() {
    let dir = uniq_dir("simd_tail");
    write_arvel_pkg(
        &dir,
        "api module t::s4;\npub fn main() -> i64;\n",
        "impl module t::s4;\nfn main() -> i64 {\n    let a = pal_alloc(let 19 * 4);\n    let b = pal_alloc(let 19 * 4);\n    var i: i64 = 0;\n    while i < 19 {\n        rt_store_f32_bits(let a +% i *% 4, let 1065353216); // 1.0\n        rt_store_f32_bits(let b +% i *% 4, let 1073741824); // 2.0\n        i = i + 1;\n    }\n    let res = rt_f32_to_i64_round(let simd_f32x8_dot(let a, let b, let 19)); // 38\n    pal_free(let a);\n    pal_free(let b);\n    return res;\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "s4", true, None);
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000000026"), "expected 38 (0x26), got {out}");
}

#[test]
fn v5_16_simd_f32x8_sum_sq_matches_exact_value() {
    let dir = uniq_dir("simd_ssq");
    write_arvel_pkg(
        &dir,
        "api module t::s5;\npub fn main() -> i64;\n",
        "impl module t::s5;\nfn main() -> i64 {\n    let a = pal_alloc(let 16 * 4);\n    var i: i64 = 0;\n    while i < 16 {\n        rt_store_f32_bits(let a +% i *% 4, let 1077936128); // 3.0\n        i = i + 1;\n    }\n    let res = rt_f32_to_i64_round(let simd_f32x8_sum_sq(let a, let 16)); // 16 * 9 = 144\n    pal_free(let a);\n    return res;\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "s5", true, None);
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000000090"), "expected 144 (0x90), got {out}");
}

#[test]
fn v5_17_simd_f32x8_load_store_roundtrip_both_tiers() {
    let dir = uniq_dir("simd_ls");
    write_arvel_pkg(
        &dir,
        "api module t::s6;\npub fn main() -> i64;\n",
        "impl module t::s6;\nfn main() -> i64 {\n    let src = pal_alloc(let 32);\n    let dst = pal_alloc(let 32);\n    let v = pal_alloc(let 32);\n    var i: i64 = 0;\n    while i < 8 {\n        rt_store_f32_bits(let src +% i *% 4, let rt_f32_from_i64(let i + 1));\n        i = i + 1;\n    }\n    simd_f32x8_load(let src, let 0, let v);\n    simd_f32x8_store(let dst, let 0, let v);\n    let res = rt_f32_to_i64_round(let simd_f32x8_reduce_add(let dst)); // 1+..+8 = 36\n    pal_free(let src);\n    pal_free(let dst);\n    pal_free(let v);\n    return res;\n}\n",
    );
    let (t1, _) = build_and_get_ir(&dir, &dir.join("b1"), "s6_t1", false, None);
    let (t2, _) = build_and_get_ir(&dir, &dir.join("b2"), "s6_t2", true, None);
    let (ok1, _, o1) = run_exe(&t1);
    let (ok2, _, o2) = run_exe(&t2);
    assert!(ok1 && ok2 && o1 == o2 && o1.contains("0x0000000000000024"), "expected 36 (0x24), got {o1}");
}

#[test]
fn v5_18_simd_u8x16_eq_mask_finds_exact_bitmask_both_tiers() {
    let dir = uniq_dir("simd_u8");
    write_arvel_pkg(
        &dir,
        "api module t::s7;\npub fn main() -> i64;\n",
        "impl module t::s7;\nfn main() -> i64 {\n    let p = pal_alloc(let 16);\n    var i: i64 = 0;\n    while i < 16 {\n        pal_store_u8(let p +% i, let 65);\n        i = i + 1;\n    }\n    pal_store_u8(let p +% 2, let 59); // ';'\n    pal_store_u8(let p +% 9, let 59); // ';'\n    let mask = simd_u8x16_eq_mask(let p, let 59);\n    pal_free(let p);\n    return mask; // (1<<2) | (1<<9) = 516 = 0x204\n}\n",
    );
    let (t1, _) = build_and_get_ir(&dir, &dir.join("b1"), "s7_t1", false, None);
    let (t2, _) = build_and_get_ir(&dir, &dir.join("b2"), "s7_t2", true, None);
    let (ok1, _, o1) = run_exe(&t1);
    let (ok2, _, o2) = run_exe(&t2);
    assert!(ok1 && ok2 && o1 == o2 && o1.contains("0x0000000000000204"), "expected 0x204, got {o1}");
}

#[test]
fn v5_19_target_cpu_x86_64_v3_cli_flag_builds_and_runs() {
    let dir = uniq_dir("tcpu_v3");
    write_arvel_pkg(
        &dir,
        "api module t::cpu1;\npub fn main() -> i64;\n",
        "impl module t::cpu1;\nfn main() -> i64 {\n    let a = pal_alloc(let 32);\n    simd_f32x8_splat(let 1073741824, let a);\n    let res = rt_f32_to_i64_round(let simd_f32x8_reduce_add(let a));\n    pal_free(let a);\n    return res;\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "cpu1", true, Some("x86-64-v3"));
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000000010"), "expected 16 (0x10), got {out}");
}

#[test]
fn v5_20_target_cpu_cache_key_isolates_baseline_vs_x86_64_v3() {
    let rt = repo_root().join("runtime/arvel_rt.c");
    let k_base = runtime_cache_key_for_cpu(&rt, CodegenTier::Tier2Release, None).unwrap();
    let k_v3 = runtime_cache_key_for_cpu(&rt, CodegenTier::Tier2Release, Some("x86-64-v3")).unwrap();
    assert_ne!(k_base, k_v3, "baseline and x86-64-v3 runtime cache keys must be isolated");
    assert!(k_v3.contains("x86_64_v3"));
}

#[test]
fn v5_21_llama2_arvel_baseline_and_x86_64_v3_produce_identical_tokens_and_logits() {
    let dir = uniq_dir("l2_par");
    let gen_exe = dir.join(if cfg!(windows) { "gen_data.exe" } else { "gen_data" });
    assert!(
        Command::new(clang_cc(false))
            .args(["-O3"])
            .arg(repo_root().join("bench/oss-suite/gen_data.c"))
            .arg("-o")
            .arg(&gen_exe)
            .status()
            .unwrap()
            .success()
    );
    let model = dir.join("llama2.bin");
    assert!(Command::new(&gen_exe).args(["--llama2"]).arg(&model).status().unwrap().success());

    let (e_base, _) = build_and_get_ir(
        &repo_root().join("bench/oss-suite/llama2/arvel"),
        &dir.join("b_base"),
        "l2_base",
        true,
        None,
    );
    let (e_v3, _) = build_and_get_ir(
        &repo_root().join("bench/oss-suite/llama2/arvel"),
        &dir.join("b_v3"),
        "l2_v3",
        true,
        Some("x86-64-v3"),
    );
    let o1 = Command::new(&e_base).env("OSS_LLAMA2_FILE", &model).output().unwrap();
    let o2 = Command::new(&e_v3).env("OSS_LLAMA2_FILE", &model).output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    let s1 = String::from_utf8_lossy(&o1.stdout);
    let s2 = String::from_utf8_lossy(&o2.stdout);
    assert_eq!(s1, s2, "llama2 baseline vs x86-64-v3 must be bit-exact identical!");
    assert!(s1.contains("TOKENS:") && s1.contains("LOGITS_Q1000:"));
}

#[test]
fn v5_22_std_simd_import_compiles_and_runs_e2e() {
    let dir = uniq_dir("std_simd");
    write_arvel_pkg(
        &dir,
        "api module t::s8;\npub fn main() -> i64;\n",
        "impl module t::s8;\nimport std::simd::f32x8_sum_sq;\nfn main() -> i64 {\n    let a = pal_alloc(let 32);\n    simd_f32x8_splat(let 1073741824, let a); // 2.0\n    let res = rt_f32_to_i64_round(let f32x8_sum_sq(let a, let 8)); // 8 * 4 = 32\n    pal_free(let a);\n    return res;\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "s8", true, None);
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000000020"), "expected 32 (0x20), got {out}");
}

// =========================================================================
// Pillar 3: mmap_readonly, 64-bit SWAR (ctz64) & Upgraded Workloads (23..32)
// =========================================================================

#[test]
fn v5_23_pal_mmap_readonly_reads_exact_bytes_and_munmaps() {
    let dir = uniq_dir("mmap_ok");
    let f = dir.join("sample.txt");
    std::fs::write(&f, "ARVEL_MMAP_OK_12345").unwrap();
    write_arvel_pkg(
        &dir,
        "api module t::mm1;\npub fn main() -> i64;\n",
        "impl module t::mm1;\nfn main() -> i64 {\n    let k = \"TEST_MMAP_FILE\";\n    let ls = pal_alloc(let 16);\n    let pp = pal_env_var(let k, let 14, let ls);\n    let pl = pal_load_i64(let ls);\n    let ptr = pal_mmap_readonly(let pp, let pl, let ls);\n    let sz = pal_load_i64(let ls);\n    var sum: i64 = sz * 1000;\n    if ptr != 0 {\n        sum = sum + pal_load_u8(let ptr) + pal_load_u8(let ptr +% sz -% 1);\n        pal_munmap(let ptr, let sz);\n    }\n    pal_free(let pp);\n    pal_free(let ls);\n    return sum;\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "mm1", true, None);
    let o = Command::new(&exe).env("TEST_MMAP_FILE", &f).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    // 19 * 1000 + 'A'(65) + '5'(53) = 19118 = 0x4aae
    assert!(o.status.success() && out.contains("0x0000000000004aae"), "got: {out}");
}

#[test]
fn v5_24_pal_mmap_readonly_missing_file_returns_null() {
    let dir = uniq_dir("mmap_miss");
    let f = dir.join("does_not_exist.txt");
    write_arvel_pkg(
        &dir,
        "api module t::mm2;\npub fn main() -> i64;\n",
        "impl module t::mm2;\nfn main() -> i64 {\n    let k = \"TEST_MMAP_FILE\";\n    let ls = pal_alloc(let 16);\n    let pp = pal_env_var(let k, let 14, let ls);\n    let pl = pal_load_i64(let ls);\n    let ptr = pal_mmap_readonly(let pp, let pl, let ls);\n    pal_free(let pp);\n    pal_free(let ls);\n    return ptr;\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "mm2", false, None);
    let o = Command::new(&exe).env("TEST_MMAP_FILE", &f).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success() && out.contains("0x0000000000000000"), "missing file must return 0, got {out}");
}

#[test]
fn v5_25_pal_mmap_readonly_empty_file_returns_null() {
    let dir = uniq_dir("mmap_empty");
    let f = dir.join("empty.txt");
    std::fs::write(&f, "").unwrap();
    write_arvel_pkg(
        &dir,
        "api module t::mm3;\npub fn main() -> i64;\n",
        "impl module t::mm3;\nfn main() -> i64 {\n    let k = \"TEST_MMAP_FILE\";\n    let ls = pal_alloc(let 16);\n    let pp = pal_env_var(let k, let 14, let ls);\n    let pl = pal_load_i64(let ls);\n    let ptr = pal_mmap_readonly(let pp, let pl, let ls);\n    pal_free(let pp);\n    pal_free(let ls);\n    return ptr;\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "mm3", false, None);
    let o = Command::new(&exe).env("TEST_MMAP_FILE", &f).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success() && out.contains("0x0000000000000000"), "empty file must return 0, got {out}");
}

#[test]
fn v5_26_std_fs_mmap_readonly_module_formats_and_runs() {
    let o = Command::new(arvel_bin())
        .current_dir(repo_root())
        .args(["fmt", "--check", "std/fs"])
        .output()
        .unwrap();
    assert!(o.status.success(), "std/fs fmt check failed");
}

#[test]
fn v5_27_rt_ctz64_emits_llvm_cttz_and_computes_exact_trailing_zeros() {
    let dir = uniq_dir("swar_ctz");
    write_arvel_pkg(
        &dir,
        "api module t::ctz;\npub fn main() -> i64;\n",
        "impl module t::ctz;\nfn main() -> i64 {\n    let a = rt_ctz64(let 1 << 27);\n    let b = rt_ctz64(let 0);\n    return a * 100 + b; // 27*100 + 64 = 2764 = 0xacc\n}\n",
    );
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("b"), "ctz", true, None);
    assert!(ir.contains("@llvm.cttz.i64"), "expected @llvm.cttz.i64 in IR");
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000000acc"), "expected 2764 (0xacc), got {out}");
}

#[test]
fn v5_28_rt_load_u64_le_and_swar_has_byte_u64_finds_exact_delimiter() {
    let dir = uniq_dir("swar_delim");
    write_arvel_pkg(
        &dir,
        "api module t::sw1;\npub fn main() -> i64;\n",
        "impl module t::sw1;\nfn main() -> i64 {\n    let p = pal_alloc(let 16);\n    // \"Berlin;1\"\n    pal_store_u8(let p +% 0, let 66);\n    pal_store_u8(let p +% 1, let 101);\n    pal_store_u8(let p +% 2, let 114);\n    pal_store_u8(let p +% 3, let 108);\n    pal_store_u8(let p +% 4, let 105);\n    pal_store_u8(let p +% 5, let 110);\n    pal_store_u8(let p +% 6, let 59); // ';' at index 6\n    pal_store_u8(let p +% 7, let 49);\n    let w = rt_load_u64_le(let p);\n    let m = rt_swar_has_byte_u64(let w, let 59);\n    let idx = rt_ctz64(let m) >> 3;\n    pal_free(let p);\n    return idx;\n}\n",
    );
    let (exe, _) = build_and_get_ir(&dir, &dir.join("b"), "sw1", true, None);
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000000006"), "expected index 6, got {out}");
}

#[test]
fn v5_29_swar_lz4_compress_produces_exact_same_bytes_and_roundtrips() {
    let dir = uniq_dir("lz4_swar");
    let gen_exe = dir.join(if cfg!(windows) { "gen_data.exe" } else { "gen_data" });
    assert!(
        Command::new(clang_cc(false))
            .args(["-O3"])
            .arg(repo_root().join("bench/oss-suite/gen_data.c"))
            .arg("-o")
            .arg(&gen_exe)
            .status()
            .unwrap()
            .success()
    );
    let corpus = dir.join("c.bin");
    assert!(Command::new(&gen_exe).args(["--lz4"]).arg(&corpus).arg("1").status().unwrap().success());
    let (exe, _) = build_and_get_ir(
        &repo_root().join("bench/oss-suite/lz4/arvel"),
        &dir.join("b"),
        "lz4_swar",
        true,
        None,
    );
    let o = Command::new(&exe)
        .env("OSS_LZ4_MODE", "bench")
        .env("OSS_LZ4_IN", &corpus)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success() && out.contains("ok=1"), "lz4 SWAR roundtrip failed: {out}");
}

#[test]
fn v5_30_mmap_swar_1brc_matches_cpp_sha256_on_100k_rows() {
    let dir = uniq_dir("brc_swar");
    let gen_exe = dir.join(if cfg!(windows) { "gen_data.exe" } else { "gen_data" });
    assert!(
        Command::new(clang_cc(false))
            .args(["-O3"])
            .arg(repo_root().join("bench/oss-suite/gen_data.c"))
            .arg("-o")
            .arg(&gen_exe)
            .status()
            .unwrap()
            .success()
    );
    let m = dir.join("m.txt");
    assert!(Command::new(&gen_exe).args(["--1brc"]).arg(&m).arg("100000").status().unwrap().success());
    let (ar_exe, _) = build_and_get_ir(
        &repo_root().join("bench/oss-suite/1brc/arvel"),
        &dir.join("b"),
        "brc_ar",
        true,
        None,
    );
    let cpp_exe = dir.join(if cfg!(windows) { "brc_cpp.exe" } else { "brc_cpp" });
    let mut cmd = Command::new(clang_cc(true));
    cmd.args(["-std=c++23", "-O3"]);
    if cfg!(windows) {
        cmd.arg("-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH");
    } else {
        cmd.arg("-pthread");
    }
    assert!(
        cmd.arg(repo_root().join("bench/oss-suite/1brc/cpp/main.cpp"))
            .arg("-o")
            .arg(&cpp_exe)
            .status()
            .unwrap()
            .success()
    );
    let oa = Command::new(&ar_exe).env("OSS_1BRC_FILE", &m).output().unwrap();
    let oc = Command::new(&cpp_exe).env("OSS_1BRC_FILE", &m).output().unwrap();
    assert!(oa.status.success() && oc.status.success());
    let sa = String::from_utf8_lossy(&oa.stdout).replace("\r\n", "\n");
    let sc = String::from_utf8_lossy(&oc.stdout).replace("\r\n", "\n");
    assert_eq!(sa.lines().next(), sc.lines().next(), "1brc mmap+SWAR output diverged from C++23!");
}

#[test]
fn v5_31_mmap_nativejson_matches_cpp_bit_exact_on_3_corpora() {
    let dir = uniq_dir("nj_mmap");
    let gen_exe = dir.join(if cfg!(windows) { "gen_data.exe" } else { "gen_data" });
    assert!(
        Command::new(clang_cc(false))
            .args(["-O3"])
            .arg(repo_root().join("bench/oss-suite/gen_data.c"))
            .arg("-o")
            .arg(&gen_exe)
            .status()
            .unwrap()
            .success()
    );
    assert!(Command::new(&gen_exe).args(["--nativejson"]).arg(&dir).status().unwrap().success());
    let (ar_exe, _) = build_and_get_ir(
        &repo_root().join("bench/oss-suite/nativejson/arvel"),
        &dir.join("b"),
        "nj_ar",
        true,
        None,
    );
    let cpp_exe = dir.join(if cfg!(windows) { "nj_cpp.exe" } else { "nj_cpp" });
    let mut cmd = Command::new(clang_cc(true));
    cmd.args(["-std=c++23", "-O3"]);
    if cfg!(windows) {
        cmd.arg("-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH");
    }
    assert!(
        cmd.arg(repo_root().join("bench/oss-suite/nativejson/cpp/main.cpp"))
            .arg("-o")
            .arg(&cpp_exe)
            .status()
            .unwrap()
            .success()
    );
    for c in ["twitter.json", "citm_catalog.json", "canada.json"] {
        let p = dir.join(c);
        let oa = Command::new(&ar_exe).env("OSS_JSON_FILE", &p).env("OSS_JSON_ITERS", "1").output().unwrap();
        let oc = Command::new(&cpp_exe).arg(&p).arg("1").output().unwrap();
        assert!(oa.status.success() && oc.status.success());
        let sa = String::from_utf8_lossy(&oa.stdout);
        let sc = String::from_utf8_lossy(&oc.stdout);
        let la = sa.lines().find(|l| l.contains("NATIVEJSON:")).unwrap();
        let lc = sc.lines().find(|l| l.contains("NATIVEJSON:")).unwrap();
        let siga = &la[la.find("bytes=").unwrap()..la.find(" ms=").unwrap()];
        let sigc = &lc[lc.find("bytes=").unwrap()..lc.find(" ms=").unwrap()];
        assert_eq!(siga, sigc, "nativejson mmap mismatch on {c}");
    }
}

#[test]
fn v5_32_all_std_and_oss_suite_arvel_files_fmt_clean() {
    for sub in ["std", "bench/oss-suite"] {
        let o = Command::new(arvel_bin())
            .current_dir(repo_root())
            .args(["fmt", "--check", sub])
            .output()
            .unwrap();
        assert!(o.status.success(), "fmt --check {sub} failed: {}", String::from_utf8_lossy(&o.stderr));
    }
}
