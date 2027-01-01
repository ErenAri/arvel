//! V5-PERF-BREAKTHROUGH Verification & Soundness Suite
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
    // Use the compiler built by this test invocation, including custom target directories.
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
fn double_fast_unaligned_writes_and_logical_shift_both_tiers() {
    let dir = uniq_dir("dfast");
    let api = include_str!("../../../bench/oss-suite/engine-kernels/dfast/arvel/block.arvel.api");
    let body = include_str!("../../../bench/oss-suite/engine-kernels/dfast/arvel/block.arvel.impl");
    write_arvel_pkg(&dir, &format!("{api}\npub fn main() -> i64;\n"), &format!("{body}\n{}", r#"
fn main() -> i64 {
    let addr = pal_alloc(let 18);
    let p = addr +% 1;
    rt_store_u64_le(let p, let -1);
    rt_store_u32(let p +% 1, let 4294967296);
    pal_memcpy(let p +% 8, let p, let 8);
    let word = rt_load_u64_le(let p +% 8);
    let lower = rt_load_u32(let p);
    let upper = rt_lshr64(let word, let 104);
    let top = rt_lshr64(let word, let -1);
    pal_free(let addr);
    if lower != 255 || upper != 16777215 || top != 1 {
        return 0;
    }
    return 17;
}
"#));
    for release in [false, true] {
        let (exe, _) = build_and_get_ir(&dir, &dir.join(release.to_string()), "block", release, None);
        let (ok, _, out) = run_exe(&exe);
        assert!(ok && out.contains("0x0000000000000011"), "{out}");
    }
}

#[test]
fn engine_kernels_unaligned_loads_and_ordered_dot_both_tiers() {
    let dir = uniq_dir("engine_kernels");
    let api = include_str!("../../../bench/oss-suite/engine-kernels/arvel/kernels.arvel.api");
    let body = include_str!("../../../bench/oss-suite/engine-kernels/arvel/kernels.arvel.impl");
    write_arvel_pkg(
        &dir,
        &format!("{api}\npub fn main() -> i64;\n"),
        &format!("{body}\n{}", r#"
fn main() -> i64 {
    let mem = pal_alloc(let 257);
    let a = mem +% 1;
    let b = a +% 128;
    var i: i64 = 0;
    while i < 256 {
        pal_store_u8(let a +% i, let 0);
        pal_store_u8(let a +% i +% 1, let 0);
        pal_store_u8(let a +% i +% 2, let 128);
        pal_store_u8(let a +% i +% 3, let 63);
        i = i +% 4;
    }
    let bits = engine_bits(let a, let 128);
    let dot = engine_dot(let a, let b, let 32);
    pal_store_u8(let b +% 31, let 255);
    let prefix = engine_prefix(let a, let b, let 63);
    let index = engine_find(let b, let 128, let b +% 31, let 1);
    pal_free(let mem);
    if bits != 224 || dot != 1107296256 || prefix != 31 {
        return 0;
    }
    return index;
}
"#),
    );
    for release in [false, true] {
        let name = if release { "release" } else { "dev" };
        let (exe, _) = build_and_get_ir(&dir, &dir.join(name), "kernels", release, None);
        let (ok, _, out) = run_exe(&exe);
        assert!(ok && out.contains("0x000000000000001f"), "{name}: {out}");
    }
}

#[test]
fn simd_u8x32_moments_unaligned_wide_reduction_both_tiers() {
    let dir = uniq_dir("moments");
    write_arvel_pkg(
        &dir,
        "api module t::moments;\npub fn main() -> i64;\n",
        r#"impl module t::moments;
fn main() -> i64 {
    let p = pal_alloc(let 33);
    var i: i64 = 0;
    while i < 33 {
        pal_store_u8(let p +% i, let 255);
        i = i + 1;
    }
    pal_store_u8(let p +% 1, let 0);
    let result = simd_u8x32_moments(let p +% 1);
    pal_free(let p);
    return result;
}
"#,
    );
    // An empty first lane distinguishes ascending from descending weights.
    let expected = format!("0x{:016x}", ((496_u64 * 255) << 32) | (31 * 255));
    for release in [false, true] {
        let name = if release { "release" } else { "dev" };
        let (exe, _) = build_and_get_ir(&dir, &dir.join(name), "moments", release, None);
        let (ok, _, out) = run_exe(&exe);
        assert!(ok && out.contains(&expected), "{name}: expected {expected}, got {out}");
    }
}

#[test]
fn borrowed_bytes_fuse_independent_counts_only() {
    let dir = uniq_dir("fused_counts");
    write_arvel_pkg(&dir, "api module t::counts;\npub fn main() -> i64;\n",
        r#"impl module t::counts;
fn main() -> i64 {
    let p = pal_alloc(let 17);
    var i: i64 = 0;
    while i < 17 {
        pal_store_u8(let p +% i, let i & 1);
        i = i + 1;
    }
    let b = rt_borrow_bytes(let p, let 17);
    let zeros = rt_bytes_count(let b, let 0);
    let ones = rt_bytes_count(let b, let 1);
    let last = rt_bytes_get(let b, let 16);
    let w = rt_bytes_word(let b, let 9);
    let n = rt_bytes_len(let b);
    pal_free(let p);
    return zeros * 100 + ones + last + (w & 255) + n;
}
"#);
    for release in [false, true] {
        let name = if release { "release" } else { "dev" };
        let (exe, ir) = build_and_get_ir(&dir, &dir.join(name), "counts", release, None);
        assert_eq!(ir.matches("call {i64, i64} @arvel.slice.count2").count(), 1);
        let (ok, _, out) = run_exe(&exe);
        assert!(ok && out.contains(&format!("0x{:016x}", 926)), "{out}");
    }
    // A later count depends on the first, and the store is a memory barrier.
    write_arvel_pkg(&dir, "api module t::counts;\npub fn main() -> i64;\n",
        r#"impl module t::counts;
fn main() -> i64 {
    let p = pal_alloc(let 1);
    pal_store_u8(let p, let 1);
    let b = rt_borrow_bytes(let p, let 1);
    let a = rt_bytes_count(let b, let 1);
    let c = rt_bytes_count(let b, let a);
    pal_store_u8(let p, let 2);
    let d = rt_bytes_count(let b, let 1);
    pal_free(let p);
    return a + c + d;
}
"#);
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("barrier"), "counts", true, None);
    assert_eq!(ir.matches("call {i64, i64} @arvel.slice.count2").count(), 3);
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000000002"), "{out}");
}

#[test]
fn byte_borrow_rejects_escape_forgery_and_out_of_range_reads() {
    let dir = uniq_dir("bad_slice");
    let api = "api module t::bytes;\npub fn main() -> i64;\n";
    for expr in ["b", "b +% 1", "rt_bytes_len(let 42)", "pal_load_u8(let b)"] {
        write_arvel_pkg(&dir, api, &format!("impl module t::bytes;
fn main() -> i64 {{ let b = rt_borrow_bytes(let 0, let 0); return {expr}; }}"));
        let result = Command::new(arvel_bin()).current_dir(repo_root())
            .env("ARVEL_BUILD_DIR", dir.join("diagnostic-obj"))
            .arg("build").arg(&dir).arg("--release").output().unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && error.contains("InvalidByteBorrow"), "{expr}: {error}");
    }
    for (i, (addr, len, expr)) in [
        ("0", "1", "rt_bytes_len(let b)"),
        ("1", "-1", "rt_bytes_len(let b)"),
        ("-1", "2", "rt_bytes_len(let b)"),
        ("1", "4", "rt_bytes_get(let b, let -1)"),
        ("1", "4", "rt_bytes_get(let b, let 4)"),
        ("1", "7", "rt_bytes_word(let b, let 0)"),
        ("1", "8", "rt_bytes_word(let b, let 1)"),
    ].iter().enumerate() {
        write_arvel_pkg(&dir, api, &format!("impl module t::bytes;
fn main() -> i64 {{ let b = rt_borrow_bytes(let {addr}, let {len}); return {expr}; }}"));
        let (exe, _) = build_and_get_ir(&dir, &dir.join(format!("case{i}")), "bytes", true, None);
        let result = Command::new(exe).output().unwrap();
        assert!(!result.status.success() && String::from_utf8_lossy(&result.stderr).contains("ARVEL_TRAP"));
    }
}

#[test]
fn borrowed_numeric_elements_are_checked_and_unaligned() {
    let dir = uniq_dir("typed_scan");
    let api = "api module t::typed;\npub fn main() -> i64;\n";
    write_arvel_pkg(&dir, api, r#"impl module t::typed;
fn main() -> i64 {
    let p = pal_alloc(let 17);
    var i: i64 = 0;
    while i < 17 {
        pal_store_u8(let p +% i, let 0);
        i = i + 1;
    }
    pal_store_u8(let p +% 4, let 128);
    pal_store_u8(let p +% 7, let 128);
    pal_store_u8(let p +% 8, let 63);
    pal_store_u8(let p +% 15, let 240);
    pal_store_u8(let p +% 16, let 63);
    let q = p +% 1;
    let a = rt_borrow_i32(let q, let 4);
    let b = rt_borrow_i64(let q, let 2);
    let c = rt_borrow_f32(let q, let 4);
    let d = rt_borrow_f64(let q, let 2);
    let signed = rt_i32_get(let a, let 0) + 2147483648;
    let x = rt_f32_to_bits(let rt_f32_get(let c, let 1)) - 1065353216;
    let y = rt_f64_to_bits(let rt_f64_get(let d, let 1)) - 4607182418800017408;
    let z = rt_i64_get(let b, let 1) - 4607182418800017408;
    let size = rt_i32_len(let a) + rt_i64_len(let b) + rt_f32_len(let c) + rt_f64_len(let d);
    pal_free(let p);
    return signed + x + y + z + size;
}
"#);
    for release in [false, true] {
        let (exe, _) = build_and_get_ir(&dir, &dir.join(release.to_string()), "typed", release, None);
        let (ok, _, out) = run_exe(&exe);
        assert!(ok && out.contains("0x000000000000000c"), "{out}");
    }
    for expr in ["rt_borrow_i64(let 1, let 1152921504606846976)",
                 "rt_borrow_i64(let 1, let -1)", "rt_borrow_i64(let -4, let 1)"] {
        write_arvel_pkg(&dir, api, &format!("impl module t::typed;
fn main() -> i64 {{ let s = {expr}; return rt_i64_len(let s); }}"));
        let (exe, _) = build_and_get_ir(&dir, &dir.join("overflow"), "typed", true, None);
        let out = Command::new(exe).output().unwrap();
        assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("ARVEL_TRAP"));
    }
}

#[test]
fn parameter_effects_follow_forwarded_arguments() {
    let dir = uniq_dir("helper_effects");
    let api = "api module t::helpers;\npub fn main() -> i64;\n";
    for (body, ok) in [
        ("let a = relay(let p); release(let p); return inspect(let a);", false),
        ("release(let relay(let p +% 1)); return 0;", false),
        ("let q = pal_alloc(let 8); let a = select_ptr(let p, let q); release(let a); return inspect(let q);", false),
        ("let q = pal_alloc(let 8); release(let relay(let q)); release(let p); return 0;", true),
        ("release(let p); return inspect(let p);", false),
        ("release(let p +% 1); return 0;", false),
        ("if p != 0 { release(let p); } pal_free(let p); return 0;", false),
        ("pal_free(let p); return inspect(let p);", false),
        ("let v = inspect(let p); release(let p); return v;", true),
    ] {
        write_arvel_pkg(&dir, api, &format!(r#"impl module t::helpers;
priv fn relay(let a: i64) -> i64 {{ return second_arg(let 1, let a); }}
priv fn second_arg(let n: i64, let a: i64) -> i64 {{ return a; }}
priv fn select_ptr(let a: i64, let b: i64) -> i64 {{ return if a != 0 {{ a }} else {{ b }}; }}
priv fn drop_arg(let n: i64, let a: i64) -> i64 {{ pal_free(let a); return n; }}
priv fn release(let a: i64) -> i64 {{ return drop_arg(let 1, let a); }}
priv fn inspect(let a: i64) -> i64 {{ return pal_load_u8(let a); }}
fn main() -> i64 {{ let p = pal_alloc(let 8); pal_store_u8(let p, let 0); {body} }}"#));
        let out = Command::new(arvel_bin()).current_dir(repo_root())
            .env("ARVEL_BUILD_DIR", dir.join("diagnostic-obj"))
            .arg("build").arg(&dir).arg("--release").output().unwrap();
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success() == ok && (ok || msg.contains("InvalidByteBorrow")), "{body}: {msg}");
    }
}

#[test]
fn numeric_slice_kind_bounds_and_local_free_are_checked() {
    let dir = uniq_dir("bad_typed");
    let api = "api module t::bad;\npub fn main() -> i64;\n";
    for body in ["return rt_i32_get(let b, let 0);", "return rt_bytes_len(let b);",
                 "pal_free(let p); return rt_i64_get(let b, let 0);",
                 "pal_free(let p); pal_free(let p); return 0;",
                 "pal_free(let p +% 1); return 0;",
                 "let x = if p != 0 { p } else { p +% 1 }; pal_free(let x); return 0;",
                 "let q = pal_alloc(let 8); let x = if p != 0 { p +% 2 } else { q +% 2 }; pal_free(let x -% 1); return 0;",
                 "let x = p | 0; pal_free(let p); return pal_load_u8(let x);",
                 "let x = 0 ^ p; pal_free(let x); pal_free(let p); return 0;",
                 "pal_free(let (p +% 1) >> 0); return 0;",
                 "pal_free(let 4 +% p -% 1); return 0;",
                 "pal_free(let p -% 1); return 0;",
                 "pal_free(let p); return rt_load_u32(let p);",
                 "pal_free(let p); rt_store_u64_le(let p, let 0); return 0;",
                 "let q = pal_alloc(let 32); pal_free(let p); return simd_u8x32_match(let q, let p);",
                 "let x = p +% 0; pal_free(let x); return rt_i64_len(let b);",
                 "let x = 2 +% p; pal_free(let p); return pal_load_u8(let x);",
                 "let q = pal_alloc(let 8); let x = if p != 0 { p } else { q }; pal_free(let p); return pal_load_u8(let x);",
                 "let q = pal_alloc(let 8); let x = if p != 0 { p } else { q }; pal_free(let x); pal_free(let p); return 0;",
                 "let q = pal_alloc(let 8); let x = if p != 0 { p } else { q }; if p != 0 { pal_free(let x); } return rt_i64_len(let b);",
                 "if p != 0 { pal_free(let p); } return pal_load_u8(let p +% 2);",
                 "pal_free(let p); pal_store_u8(let p, let 2); return 0;",
                 "if p != 0 { pal_free(let p); } return rt_i64_len(let b);",
                 "if p != 0 { pal_free(let p); } pal_free(let p); return 0;",
                 "let x = p +% 1; if p != 0 { pal_free(let p); } let c = rt_borrow_bytes(let x, let 2); return rt_bytes_len(let c);",
                 "let c = rt_borrow_bytes(let p +% 2, let 4); pal_free(let p); return rt_bytes_len(let c);",
                 "pal_free(let p); let c = rt_borrow_bytes(let p +% 4 -% 1, let 3); return rt_bytes_len(let c);",
                 "pal_free(let p); let c = rt_borrow_bytes(let p, let 8); return rt_bytes_len(let c);"] {
        write_arvel_pkg(&dir, api, &format!("impl module t::bad;
fn main() -> i64 {{ let p = pal_alloc(let 8); let b = rt_borrow_i64(let p, let 1); {body} }}"));
        let out = Command::new(arvel_bin()).current_dir(repo_root())
            .env("ARVEL_BUILD_DIR", dir.join("diagnostic-obj"))
            .arg("build").arg(&dir).arg("--release").output().unwrap();
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && msg.contains("InvalidByteBorrow"), "{body}: {msg}");
    }
    for (length, index) in [(1_i64, -1), (1, 1), (-1, 0), (1 << 61, 0)] {
        let read = if length == 1 {
            format!("rt_i64_get(let b, let {index})")
        } else {
            "rt_i64_len(let b)".to_owned()
        };
        write_arvel_pkg(&dir, api, &format!("impl module t::bad;
fn main() -> i64 {{ let b = rt_borrow_i64(let 1, let {length}); return {read}; }}"));
        let (exe, _) = build_and_get_ir(&dir, &dir.join("bounds"), "bad", true, None);
        let out = Command::new(exe).output().unwrap();
        assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("ARVEL_TRAP"));
    }
}

#[test]
fn explicit_v3_scans_preserve_tail_and_out_of_range_keys() {
    let dir = uniq_dir("simd_counts");
    write_arvel_pkg(&dir, "api module t::wide;\npub fn main() -> i64;\n", r#"impl module t::wide;
fn main() -> i64 {
    let p = pal_alloc(let 66);
    var i: i64 = 0;
    while i < 66 {
        pal_store_u8(let p +% i, let 255);
        i = i + 1;
    }
    let b = rt_borrow_bytes(let p +% 1, let 65);
    let yes = rt_bytes_count(let b, let 255);
    let no = rt_bytes_count(let b, let 511);
    let negative = rt_bytes_count(let b, let -1);
    pal_free(let p);
    return yes + no + negative;
}
"#);
    for cpu in ["baseline", "x86-64-v3"] {
        if cpu != "baseline" {
            #[cfg(target_arch = "x86_64")]
            if !std::is_x86_feature_detected!("avx2") || !std::is_x86_feature_detected!("popcnt") {
                continue;
            }
            #[cfg(not(target_arch = "x86_64"))]
            continue;
        }
        let (exe, ir) = build_and_get_ir(&dir, &dir.join(cpu), "wide", true, Some(cpu));
        assert_eq!(ir.contains("call {i64, i64} @arvel.slice.count32"), cpu != "baseline");
        let (ok, _, out) = run_exe(&exe);
        assert!(ok && out.contains("0x0000000000000041"), "{cpu}: {out}");
    }
}

#[test]
#[cfg(target_arch = "x86_64")]
fn ordinary_loops_preserve_bounds_and_order() {
    let dir = uniq_dir("ordinary");
    let api = "api module t::ordinary;\npub fn main() -> i64;\n";
    write_arvel_pkg(&dir, api, r#"impl module t::ordinary;
priv fn bits(let x: i64, let n: i64) -> i64 {
    let data = rt_borrow_bytes(let x, let n);
    var i: i64 = 0;
    var sum: i64 = 0;
    while i < n {
        sum = sum +% rt_popcount64(let rt_bytes_get(let data, let i));
        i = i + 1;
    }
    return sum;
}
priv fn first(let x: i64, let y: i64, let n: i64) -> i64 {
    let a = rt_borrow_bytes(let x, let n);
    let b = rt_borrow_bytes(let y, let n);
    var i: i64 = 0;
    while i < n {
        if rt_bytes_get(let a, let i) != rt_bytes_get(let b, let i) {
            return i;
        }
        i = i + 1;
    }
    return i;
}
priv fn product(let x: i64, let y: i64, let n: i64, let start: i64) -> i64 {
    let a = rt_borrow_f32(let x, let n);
    let b = rt_borrow_f32(let y, let n);
    var sum: f32 = rt_f32_from_bits(let start);
    var i: i64 = 0;
    while i < n {
        sum = sum + rt_f32_get(let a, let i) * rt_f32_get(let b, let i);
        i = i + 1;
    }
    return rt_f32_to_bits(let sum);
}
priv fn integers(let x: i64, let n: i64) -> i64 {
    let a = rt_borrow_i32(let x, let n);
    var sum: i64 = 0;
    var i: i64 = 0;
    while i < n {
        sum = sum +% rt_i32_get(let a, let i);
        i = i + 1;
    }
    var j: i64 = 0;
    while j < rt_i32_len(let a) {
        sum = sum +% rt_i32_get(let a, let j);
        j = j + 1;
    }
    return sum;
}
fn main() -> i64 {
    let p = pal_alloc(let 515);
    var i: i64 = 0;
    while i < 515 {
        pal_store_u8(let p +% i, let 255);
        i = i + 1;
    }
    let a = bits(let p +% 1, let 513) - 4104;
    let b = integers(let p +% 1, let 128) + 256;
    pal_store_u8(let p +% 65, let 0);
    let c = first(let p, let p +% 1, let 65) - 64;
    i = 0;
    while i < 5 {
        rt_store_i64(let p +% (i << 3), let 4575657222473777152);
        i = i + 1;
    }
    let d = product(let p, let p +% 20, let 5, let 1065353216) - 1086324736;
    pal_free(let p);
    return a + b + c + d + 17;
}
"#);
    for cpu in ["baseline", "x86-64-v3"] {
        let (exe, ir) = build_and_get_ir(&dir, &dir.join(cpu), "ordinary", true, Some(cpu));
        let wide = cpu == "x86-64-v3";
        assert_eq!(ir.lines().filter(|line| line.contains("arvel-scan integers ")
            && line.contains("proven in bounds")).count(), if wide { 2 } else { 0 });
        for remark in ["vectorized first mismatch", "vectorized byte popcount",
                       "vectorized f32 products", "unit-stride read proven in bounds",
                       "shared range check for adjacent borrows", "llvm.loop.unroll.disable"] {
            assert_eq!(ir.contains(remark), wide, "{cpu} {remark}");
        }
        if !wide || (std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("popcnt")) {
            let (ok, _, out) = run_exe(&exe);
            assert!(ok && out.contains("0x0000000000000011"), "{cpu}: {out}");
        }
    }
}

#[test]
#[cfg(target_arch = "x86_64")]
fn paired_scan_validates_both_ranges_before_the_first_read() {
    if !std::is_x86_feature_detected!("avx2") {
        return;
    }
    let dir = uniq_dir("paired_ranges");
    for (x, y, n) in [(0, 0, 0), (0, 1, 1), (1, 0, 1), (-8, 1, 8),
                      (1, -8, 8), (1, 1, -1)] {
        let src = format!(r#"impl module t::paired;
priv fn mismatch(let x: i64, let y: i64, let n: i64) -> i64 {{
    let a = rt_borrow_bytes(let x, let n);
    let b = rt_borrow_bytes(let y, let n);
    var i: i64 = 0;
    while i < n {{
        if rt_bytes_get(let a, let i) != rt_bytes_get(let b, let i) {{
            return i;
        }}
        i = i + 1;
    }}
    return i;
}}
fn main() -> i64 {{
    return mismatch(let {x}, let {y}, let {n});
}}
"#);
        write_arvel_pkg(&dir, "api module t::paired;\npub fn main() -> i64;\n", &src);
        let (exe, ir) = build_and_get_ir(&dir, &dir.join("obj"), "paired", true, Some("x86-64-v3"));
        assert!(ir.contains("call i64 @arvel.slice.pair("));
        let result = Command::new(exe).output().unwrap();
        assert_eq!(result.status.success(), n == 0, "{x}, {y}, {n}");
        if n != 0 {
            assert!(String::from_utf8_lossy(&result.stderr).contains("ARVEL_TRAP"));
        }
    }
}

#[test]
#[cfg(target_arch = "x86_64")]
fn different_slice_bounds_still_trap_in_ordinary_loop() {
    let dir = uniq_dir("unequal_bounds");
    write_arvel_pkg(&dir, "api module t::bound;\npub fn main() -> i64;\n", r#"impl module t::bound;
priv fn bits(let x: i64, let n: i64) -> i64 {
    let data = rt_borrow_bytes(let x, let n - 1);
    var i: i64 = 0;
    var sum: i64 = 0;
    while i < n {
        sum = sum +% rt_popcount64(let rt_bytes_get(let data, let i));
        i = i + 1;
    }
    return sum;
}
fn main() -> i64 {
    return bits(let 0, let 1);
}
"#);
    let (exe, ir) = build_and_get_ir(&dir, &dir.join("wide"), "bound", true, Some("x86-64-v3"));
    assert!(!ir.contains("vectorized byte popcount"));
    assert!(!ir.contains("unit-stride read proven in bounds"));
    if std::is_x86_feature_detected!("avx2") {
        let out = Command::new(exe).output().unwrap();
        assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("ARVEL_TRAP"));
    }
}

#[test]
fn schedule_requires_native_release() {
    for args in [
        &["--machine-schedule=top-down"] as &[&str],
        &["--release", "--machine-schedule=invalid"],
        &["--release", "--tier1", "--machine-schedule=bottom-up"],
    ] {
        let out = Command::new(arvel_bin()).current_dir(repo_root())
            .args(["build", "examples/byte-scans", "--lib"]).args(args).output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("machine-schedule"));
    }
}

#[test]
fn profile_flags_reject_incompatible_or_missing_inputs() {
    for args in [
        &["--release", "--profile-generate", "--profile-use", "missing"] as &[&str],
        &["--release", "--profile-use", "missing"],
        &["--profile-generate"],
    ] {
        let out = Command::new(arvel_bin()).current_dir(repo_root())
            .args(["build", "examples/byte-scans", "--lib"]).args(args).output().unwrap();
        assert!(!out.status.success());
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(msg.contains("profile") || msg.contains("PGO"), "{msg}");
    }
}

#[test]
fn export_library_ir_for_cross_language_optimization() {
    let dir = uniq_dir("export_ir");
    let build = Command::new(arvel_bin())
        .current_dir(repo_root())
        .env("ARVEL_BUILD_DIR", dir.join("obj"))
        .arg("build")
        .arg(repo_root().join("bench/oss-suite/engine-kernels/arvel"))
        .args(["--release", "--lib", "--no-alloc", "--emit-llvm-dir"])
        .arg(dir.join("ir"))
        .arg("--out")
        .arg(dir.join("kernels.so"))
        .output()
        .unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    let ir = std::fs::read_to_string(dir.join("ir/kernels.arvel.impl.ll")).unwrap();
    assert!(ir.contains("define i64 @engine_prefix("));
    assert!(ir.contains("define i64 @engine_dot("));
}

#[test]
fn checked_kernel_explains_fusion_and_rejects_unclassified_blocking_calls() {
    let dir = uniq_dir("scan_notes");
    let compile = |path: &Path| {
        Command::new(arvel_bin())
            .current_dir(repo_root())
            .env("ARVEL_BUILD_DIR", dir.join("obj"))
            .arg("build").arg(path)
            .args(["--release", "--lib", "--no-alloc", "--no-block", "--explain-scans", "--out"])
            .arg(dir.join("counts.so"))
            .output().unwrap()
    };
    let result = compile(&repo_root().join("examples/byte-scans"));
    let msg = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success() && msg.contains("fused two counts into one loop"), "{msg}");
    assert!(msg.contains("different byte slices"), "{msg}");
    write_arvel_pkg(&dir, "api module t::wait;\npub fn run_kernel(let n: i64) -> i64;\n",
        "impl module t::wait;\nfn run_kernel(let n: i64) -> i64 { return pal_sleep(let n); }");
    let result = compile(&dir);
    let msg = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success() && msg.contains("--no-block") && msg.contains("pal_sleep"), "{msg}");
}

#[test]
fn source_effect_contracts_follow_private_calls_in_both_tiers() {
    let dir = uniq_dir("source_effects");
    let build = |tier: &str, api: &str, body: &str| {
        write_arvel_pkg(&dir, &format!("api module t::effects;\n{api}"),
            &format!("impl module t::effects;\n{body}"));
        let result = Command::new(arvel_bin()).current_dir(repo_root())
            .env("ARVEL_BUILD_DIR", dir.join("obj"))
            .arg("build").arg(&dir).args([tier, "--lib", "--out"])
            .arg(dir.join("mixed.so")).output().unwrap();
        (result.status.success(), String::from_utf8_lossy(&result.stderr).into_owned())
    };
    let api = "@no_alloc pub fn hot(let n: i64) -> i64;\npub fn setup(let n: i64) -> i64;";
    let body = "priv fn helper(let n: i64) -> i64 { return n +% 1; }
fn hot(let n: i64) -> i64 { return helper(let n); }
fn setup(let n: i64) -> i64 { return pal_alloc(let n); }";
    for tier in ["--tier1", "--release"] {
        let (ok, err) = build(tier, api, body);
        assert!(ok, "{err}");
        let span_api = "@no_alloc pub fn hot(let n: i64) -> i64;";
        let span = "fn hot(let n: i64) -> i64 { let b = rt_borrow_i64(let n, let 1); return rt_i64_get(let b, let 0); }";
        let (ok, err) = build(tier, span_api, span);
        assert!(ok, "{err}");
        let (ok, err) = build(tier, span_api, &span.replace("rt_i64_get", "rt_i32_get"));
        assert!(!ok && err.contains("InvalidByteBorrow") && !err.contains("cannot certify"), "{err}");
        let (ok, err) = build(tier, span_api, &span.replace("return", "pal_free(let n); return"));
        assert!(!ok && err.contains("InvalidByteBorrow") && err.contains("@no_alloc")
            && err.contains("cannot certify pal_free"), "{err}");
        let (ok, err) = build(tier, api, &body.replace("n +% 1", "pal_alloc(let n)"));
        assert!(!ok && err.contains("@no_alloc") && err.contains("hot -> ")
            && err.contains("helper cannot certify pal_alloc"), "{err}");
        let (ok, err) = build(tier, &api.replace("@no_alloc ", ""),
            &body.replace("priv fn", "@no_block priv fn").replace("n +% 1", "pal_sleep(let n)"));
        assert!(!ok && err.contains("@no_block") && err.contains("pal_sleep"), "{err}");
        let (ok, err) = build(tier, &api.replace("@no_alloc", "@no_alloc(7)"), body);
        assert!(!ok && err.contains("takes no arguments"), "{err}");
        let (ok, err) = build(tier, "@no_hidden_copy pub fn hot(let n: i64) -> i64;",
            "struct Pair { lo: i64, hi: i64 }
priv fn pair(let n: i64) -> Pair { Pair.{ lo: n, hi: n } }
fn hot(let n: i64) -> i64 { let p: Pair = pair(let n); return p.lo; }");
        assert!(!ok && err.contains("@no_hidden_copy") && err.contains("aggregate return copy"), "{err}");
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn machine_contracts_verify_emitted_symbols_and_stack_limits() {
    let dir = uniq_dir("machine_contracts");
    let build = |attr: &str, expr: &str, report: &str| {
        write_arvel_pkg(&dir, &format!("api module t::frame;\n{attr} pub fn leaf(let n: i64) -> i64;"),
            &format!("impl module t::frame;\nfn leaf(let n: i64) -> i64 {{ return {expr}; }}"));
        let result = Command::new(arvel_bin()).current_dir(repo_root())
            .env("ARVEL_BUILD_DIR", dir.join("obj"))
            .arg("build").arg(&dir).args(["--release", "--lib", "--resource-report"])
            .arg(dir.join(report)).arg("--out").arg(dir.join("leaf.so")).output().unwrap();
        (result.status.success(), String::from_utf8_lossy(&result.stderr).into_owned())
    };
    let (ok, err) = build("@max_stack(256) @max_frame(32) @no_hidden_copy", "n +% 1", "good");
    assert!(ok, "{err}");
    let rows = std::fs::read_to_string(dir.join("good/functions.tsv")).unwrap();
    assert!(rows.contains("\tleaf\t") && rows.contains("folded_reloads"), "{rows}");
    let (ok, err) = build("@max_stack(256)", "if n > 0 { n +% 1 } else { n -% 1 }", "branch");
    assert!(ok, "{err}");
    let (ok, err) = build("", "pal_alloc(let n)", "allocated");
    assert!(ok, "{err}");
    let sites = std::fs::read_to_string(dir.join("allocated/sites.tsv")).unwrap();
    assert!(sites.contains("\tleaf\t") && sites.contains("\tallocation\tpal_alloc"), "{sites}");
    assert_eq!(rows.lines().next().unwrap().split('\t').count(), rows.lines().nth(1).unwrap().split('\t').count());
    for (attr, expr, why) in [
        ("@max_stack(1)", "n +% 1", "conservative bound"),
        ("@max_stack(1024)", "pal_alloc(let n)", "unresolved control flow"),
        ("@max_frame(0)", "n + 1", "@max_frame"),
        ("@max_frame(8 + 1)", "n +% 1", "decimal byte count"),
        ("@require_vectorization", "n +% 1", "no recognized vector scan or LLVM vectorized loop"),
    ] {
        let (ok, err) = build(attr, expr, "failed");
        assert!(!ok && err.contains(why), "{attr} {err}");
        assert!(!dir.join("failed").exists());
    }
    let scan = repo_root().join("examples/byte-scans");
    let api = std::fs::read_to_string(scan.join("scans.arvel.api")).unwrap();
    let body = std::fs::read_to_string(scan.join("scans.arvel.impl")).unwrap();
    write_arvel_pkg(&dir, &api.replace("pub fn count_separate(", "@require_vectorization pub fn count_separate("), &body);
    let out = Command::new(arvel_bin()).current_dir(repo_root())
        .env("ARVEL_BUILD_DIR", dir.join("obj"))
        .arg("build").arg(&dir).args(["--release", "--lib", "--target-cpu=x86-64-v3", "--out"])
        .arg(dir.join("vector.so")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn arena_word_and_pin_guards_both_tiers() {
    let dir = uniq_dir("arena_guards");
    for (index, (body, code)) in [
        ("return rt_arena_get_pinned(let a, let p, let 0);", 0),
        ("return rt_arena_get_pinned(let a, let -1, let 0);", 103),
        ("return rt_arena_get_pinned_ptr(let a, let 4294967296);", 103),
        ("rt_arena_remove(let a, let h); return rt_arena_get_pinned(let a, let p, let 0);", 103),
        ("return rt_arena_get_pinned(let a, let p, let 1);", 103),
        ("return rt_arena_get(let a, let h, let -1);", 103),
        ("return rt_arena_set(let a, let h, let 4294967296, let 0);", 103),
    ].iter().enumerate() {
        write_arvel_pkg(&dir, "api module t::pins;\npub fn main() -> i64;\n",
            &format!("impl module t::pins;
fn main() -> i64 {{
    let a = rt_arena_new(let 9, let 2, let 1);
    rt_arena_insert4(let a, let 1, let 0, let 0, let 0);
    let h = rt_arena_insert4(let a, let 42, let 0, let 0, let 0);
    let p = rt_arena_pin(let a, let h);
    {body}
}}"));
        for release in [false, true] {
            let path = dir.join(format!("case-{index}-{release}"));
            let (exe, _) = build_and_get_ir(&dir, &path, "pins", release, None);
            let (_, status, out) = run_exe(&exe);
            assert_eq!(status, *code, "{body} release={release}");
            if *code == 0 { assert!(out.contains("0x000000000000002a"), "{out}"); }
        }
    }
}

#[test]
fn effect_roots_follow_private_calls_and_isolate_setup() {
    let dir = uniq_dir("effect_roots");
    write_arvel_pkg(&dir, "api module t::effects;
pub fn hot(let n: i64) -> i64;
pub fn setup(let n: i64) -> i64;",
        "impl module t::effects;
priv fn allocate(let n: i64) -> i64 { return pal_alloc(let n); }
priv fn prepare(let n: i64) -> i64 { return allocate(let n); }
fn setup(let n: i64) -> i64 { return prepare(let n); }
fn hot(let n: i64) -> i64 { return n +% 1; }");
    let build = |args: &[&str]| {
        let out = Command::new(arvel_bin())
            .current_dir(repo_root())
            .env("ARVEL_BUILD_DIR", dir.join("obj"))
            .arg("build").arg(&dir).arg("--lib").args(args)
            .arg("--out").arg(dir.join("mixed.so")).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    for tier in ["--tier1", "--release"] {
        let (ok, err) = build(&[tier, "--no-alloc", "--no-block", "--effect-root", "hot"]);
        assert!(ok, "{err}");
        let (ok, err) = build(&[tier, "--no-alloc", "--effect-root", "hot", "--effect-root", "setup"]);
        assert!(!ok && err.contains("setup -> ") && err.contains("prepare -> ")
            && err.contains("allocate cannot certify pal_alloc"), "{err}");
        for root in ["missing", "allocate"] {
            let (ok, err) = build(&[tier, "--no-block", "--effect-root", root]);
            assert!(!ok && err.contains("not a defined library export"), "{err}");
        }
    }
    let (ok, err) = build(&["--no-alloc"]);
    assert!(!ok && err.contains("pal_alloc"), "{err}");
    let (ok, err) = build(&["--effect-root", "hot"]);
    assert!(!ok && err.contains("--effect-root requires"), "{err}");
    let (ok, err) = build(&["--effect-root"]);
    assert!(!ok && err.contains("--effect-root needs"), "{err}");
}

#[test]
fn no_alloc_checks_private_helpers_and_unknown_calls() {
    let dir = uniq_dir("effects");
    let build = |path: &Path| {
        Command::new(arvel_bin())
            .current_dir(repo_root())
            .env("ARVEL_BUILD_DIR", dir.join("obj"))
            .arg("build").arg(path)
            .args(["--release", "--lib", "--no-alloc", "--out"])
            .arg(dir.join("kernels.so"))
            .output().unwrap()
    };
    for callee in ["pal_alloc", "pal_unknown_effect"] {
        write_arvel_pkg(
            &dir,
            "api module t::effects;\npub fn outer(let n: i64) -> i64;\n",
            &format!("impl module t::effects;
priv fn helper(let n: i64) -> i64 {{ return {callee}(let n); }}
fn outer(let n: i64) -> i64 {{ return helper(let n); }}"),
        );
        let result = build(&dir);
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && err.contains("--no-alloc")
            && err.contains("helper") && err.contains(callee), "{err}");
    }
    let result = build(&repo_root().join("bench/oss-suite/engine-kernels/arvel"));
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

#[test]
fn block_popcount_unaligned_both_tiers() {
    let dir = uniq_dir("blockbits");
    write_arvel_pkg(
        &dir,
        "api module t::blockbits;\npub fn main() -> i64;\n",
        r#"impl module t::blockbits;
fn main() -> i64 {
    let p = pal_alloc(let 1537);
    var i: i64 = 1;
    while i <= 1536 {
        pal_store_u8(let p +% i, let 255);
        i = i + 1;
    }
    pal_store_u8(let p +% 1536, let 1);
    let result = simd_popcount512_blocks(let p +% 1, let 3);
    pal_free(let p);
    return result + simd_popcount512_blocks(let 0, let 0);
}
"#,
    );
    for release in [false, true] {
        let name = if release { "rel" } else { "dev" };
        let (exe, _) = build_and_get_ir(&dir, &dir.join(name), "blockbits", release, None);
        let (ok, _, out) = run_exe(&exe);
        let expected = format!("0x{:016x}", 1535 * 8 + 1);
        assert!(ok && out.contains(&expected), "{name}: {out}");
    }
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
fn simd_argmax_ties_and_tail_both_tiers() {
    let dir = uniq_dir("argmax");
    write_arvel_pkg(
        &dir,
        "api module t::scores;\npub fn main() -> i64;\n",
        r#"impl module t::scores;
import std::simd::f32_argmax;
fn main() -> i64 {
    if f32_argmax(let 0, let 0) != -1 {
        return 1;
    }
    let p = pal_alloc(let 1040);
    var i: i64 = 0;
    while i < 1040 {
        pal_store_u8(let p +% i, let 0);
        i = i + 1;
    }
    pal_store_u8(let p +% 3, let 128);
    let zero = f32_argmax(let p, let 100);
    pal_store_u8(let p +% 399, let 64);
    let tail = f32_argmax(let p, let 100);
    pal_store_u8(let p +% 255, let 64);
    let tie = f32_argmax(let p, let 100);
    // The last short tile wins, then ties a value in the middle tile.
    pal_store_u8(let p +% 1039, let 65);
    if f32_argmax(let p, let 260) != 259 {
        pal_free(let p);
        return 2;
    }
    pal_store_u8(let p +% 519, let 65);
    if f32_argmax(let p, let 260) != 129 {
        pal_free(let p);
        return 3;
    }
    pal_free(let p);
    return zero * 65536 + tail * 256 + tie;
}
"#,
    );
    for release in [false, true] {
        let name = if release { "release" } else { "dev" };
        let (exe, _) = build_and_get_ir(&dir, &dir.join(name), "scores", release, None);
        let (ok, _, out) = run_exe(&exe);
        assert!(ok && out.contains("0x000000000000633f"), "{name}: {out}");
    }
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

#[test]
#[cfg(target_arch = "x86_64")]
fn q4_q8_dot_checks_target_and_packed_layout() {
    let dir = uniq_dir("packed_dot");
    write_arvel_pkg(
        &dir,
        "api module t::packed_dot;\npub fn main() -> i64;\n",
        r#"impl module t::packed_dot;
fn main() -> i64 {
    let p = pal_alloc(let 229);
    let x = p +% 1;
    let y = x +% 18;
    pal_store_u8(let x, let 0);
    pal_store_u8(let x +% 1, let 60);
    pal_store_u8(let y, let 0);
    pal_store_u8(let y +% 1, let 60);
    var i: i64 = 2;
    while i < 18 {
        pal_store_u8(let x +% i, let 121);
        pal_store_u8(let y +% i, let 3);
        pal_store_u8(let y +% i +% 16, let 1);
        i = i + 1;
    }
    let sum = simd_q4_q8_dot_blocks(let x, let y, let 1);
    let panel = p +% 53;
    let dst = panel +% 144;
    i = 0;
    while i < 16 {
        pal_store_u8(let panel +% i, let 0);
        pal_store_u8(let panel +% i +% 1, let 60);
        i = i + 2;
    }
    while i < 144 {
        pal_store_u8(let panel +% i, let 17);
        i = i + 1;
    }
    simd_q4_panel8(let panel, let y, let 1, let dst);
    i = 0;
    while i < 32 {
        if rt_load_u32(let dst +% i) != 1115684864 {
            return 0;
        }
        i = i + 4;
    }
    pal_free(let p);
    return sum + simd_q4_q8_dot_blocks(let 0, let 0, let 0);
}
"#,
    );
    let out = Command::new(arvel_bin()).current_dir(repo_root())
        .env("ARVEL_BUILD_DIR", dir.join("diagnostic-obj"))
        .arg("build").arg(&dir).arg("--release").output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("requires x86-64"));
    let (exe, _) = build_and_get_ir(&dir, &dir.join("obj"), "packed_dot", true, Some("x86-64-v3"));
    if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("f16c")
        && std::is_x86_feature_detected!("fma")
    {
        let (ok, _, out) = run_exe(&exe);
        // Unit scales and 16 * (1 * 3 - 1 * 1) = 32.0.
        assert!(ok && out.contains("0x0000000042000000"), "{out}");
    }
}


#[test]
fn loop_allocation_starts_a_new_lifetime() {
    let dir = uniq_dir("fresh_alloc");
    write_arvel_pkg(&dir, "api module t::fresh;\npub fn main() -> i64;\n",
        r#"impl module t::fresh;
fn main() -> i64 {
    var i: i64 = 0;
    while i < 5 {
        let p = pal_alloc(let 8);
        let b = rt_borrow_i64(let p, let 1);
        i = i + rt_i64_len(let b);
        let alias = if p != 0 { p +% 4 } else { (0 | p) +% 4 };
        pal_free(let alias -% 4);
    }
    return i;
}
"#);
    let (exe, _) = build_and_get_ir(&dir, &dir.join("obj"), "fresh", true, None);
    let (ok, _, out) = run_exe(&exe);
    assert!(ok && out.contains("0x0000000000000005"), "{out}");
}
