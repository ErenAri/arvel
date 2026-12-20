//! V4-OSS-BENCH-1 Verification Suite (28 new tests).
//!
//! Covers:
//! - Dense `u8` & `f32` buffer/slice codegen, cold bounds-check traps, `f32 fma` Tier-1 <-> Tier-2 parity (12 tests)
//! - `1brc` multi-threaded `task.scope` correctness & C++/Rust cross-language SHA-256 parity (5 tests)
//! - `llama2.c` deterministic 128-token greedy parity against C reference (4 tests)
//! - `lz4-block` bidirectional C <-> ARVEL cross-decompression + malformed/truncated rejection (5 tests)
//! - Dense-`u8` `json-arena` parity & 5-language OSS suite completeness (2 tests)

use arvel_abi::{CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy};
use arvel_base::FileId;
use arvel_llvm_bridge::emit_llvm_ir;
use arvel_syntax::parse_file;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn arvel_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_arvel"))
}

fn arvel_cmd() -> Command {
    let mut c = Command::new(arvel_bin());
    c.env("ARVEL_BUILD_DIR", make_temp_dir("build"));
    c
}

fn make_temp_dir(tag: &str) -> PathBuf {
    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("arvel_v4_{tag}_{pid}_{id}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_and_run(tag: &str, api: &str, imp: &str, release: bool) -> (bool, String, String) {
    let dir = make_temp_dir(tag);
    fs::write(dir.join("m.arvel.api"), api).unwrap();
    fs::write(dir.join("m.arvel.impl"), imp).unwrap();
    let exe = dir.join(if cfg!(windows) { "app.exe" } else { "app.out" });
    let mut b = arvel_cmd();
    b.args(["build"]).arg(&dir);
    if release {
        b.arg("--release");
    } else {
        b.arg("--tier1");
    }
    b.args(["--out"]).arg(&exe);
    let bout = b.output().unwrap();
    assert!(
        bout.status.success(),
        "build failed for {tag}:\n{}",
        String::from_utf8_lossy(&bout.stderr)
    );
    let run = Command::new(&exe).output().unwrap();
    (
        run.status.success(),
        String::from_utf8_lossy(&run.stdout).into_owned(),
        String::from_utf8_lossy(&run.stderr).into_owned(),
    )
}

fn sample_empty_module() -> CanonModule {
    CanonModule {
        name: "v4_ir_check".into(),
        extern_decls: Vec::new(),
        functions: vec![CanonFn {
            name: "noop".into(),
            params: Vec::new(),
            ret_ty: CanonTy::I64,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(0) } },
                ],
            }],
            is_exported: true,
        }],
    }
}

fn compile_c_tool(src: &Path, out_exe: &Path, extra: &[&str]) {
    let mut cmd = Command::new("clang");
    cmd.args(["-O3"]).args(extra).arg(src).arg("-o").arg(out_exe);
    if !cfg!(windows) {
        cmd.args(["-lm", "-pthread"]);
    }
    let out = cmd.output().expect("clang failed");
    assert!(
        out.status.success(),
        "clang compile failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

// =========================================================================
// 1. Dense u8/f32 Buffers, Bounds Traps, f32 FMA & FnAddr/TaskScope (12 tests)
// =========================================================================

#[test]
fn v4_01_llvm_ir_emits_inline_u8buf_and_f32buf_helpers() {
    let ir = emit_llvm_ir(&sample_empty_module()).unwrap();
    assert!(ir.contains("define internal i64 @rt_u8buf_push(i64 %b, i64 %val) alwaysinline"));
    assert!(ir.contains("define internal i64 @rt_u8buf_get(i64 %b, i64 %idx) alwaysinline"));
    assert!(ir.contains("define internal i64 @rt_u8buf_set(i64 %b, i64 %idx, i64 %val) alwaysinline"));
    assert!(ir.contains("define internal i64 @rt_u8buf_get_u32(i64 %b, i64 %idx) alwaysinline"));
    assert!(ir.contains("define internal i64 @rt_f32buf_get_bits(i64 %b, i64 %idx) alwaysinline"));
    assert!(ir.contains("define internal i64 @rt_f32buf_set_bits(i64 %b, i64 %idx, i64 %bits) alwaysinline"));
}

#[test]
fn v4_02_llvm_ir_emits_inline_f32_fma_and_sqrt_intrinsics() {
    let ir = emit_llvm_ir(&sample_empty_module()).unwrap();
    assert!(ir.contains("declare float @llvm.fma.f32(float, float, float)"));
    assert!(ir.contains("declare float @llvm.sqrt.f32(float)"));
    assert!(ir.contains("define internal i64 @rt_f32_fma(i64 %a, i64 %b, i64 %c) alwaysinline"));
    assert!(ir.contains("define internal i64 @rt_f32_sqrt(i64 %a) alwaysinline"));
}

#[test]
fn v4_03_llvm_ir_emits_inline_pal_load_store_u8_and_memcpy() {
    let ir = emit_llvm_ir(&sample_empty_module()).unwrap();
    assert!(ir.contains("define internal i64 @pal_load_u8(i64 %addr) alwaysinline"));
    assert!(ir.contains("define internal i64 @pal_store_u8(i64 %addr, i64 %val) alwaysinline"));
    assert!(ir.contains("define internal i64 @pal_memcpy(i64 %dst, i64 %src, i64 %len) alwaysinline"));
    assert!(ir.contains("define internal i64 @rt_load_u32(i64 %addr) alwaysinline"));
}

#[test]
fn v4_04_u8buf_push_get_set_get_u32_e2e_tier1_and_release() {
    let api = "api module t::u8;\npub fn main() -> i64;\n";
    let imp = "impl module t::u8;\nfn main() -> i64 {\n    let b = rt_u8buf_new(let 4);\n    rt_u8buf_push(let b, let 0x78);\n    rt_u8buf_push(let b, let 0x56);\n    rt_u8buf_push(let b, let 0x34);\n    rt_u8buf_push(let b, let 0x12);\n    rt_u8buf_push(let b, let 0xAA);\n    rt_u8buf_set(let b, let 4, let 0x55);\n    let w = rt_u8buf_get_u32(let b, let 0);\n    let tail = rt_u8buf_get(let b, let 4);\n    let len = rt_u8buf_len(let b);\n    rt_u8buf_drop(let b);\n    return w + tail + len;\n}\n";
    let (ok1, out1, _) = build_and_run("u8_t1", api, imp, false);
    let (ok2, out2, _) = build_and_run("u8_rel", api, imp, true);
    assert!(ok1 && ok2);
    assert_eq!(out1.trim(), out2.trim());
    // 0x12345678 + 0x55 + 5 = 0x123456D2
    assert!(out1.contains("0x00000000123456d2"), "got: {out1}");
}

#[test]
fn v4_05_u8buf_oob_get_traps_cleanly() {
    let api = "api module t::oob1;\npub fn main() -> i64;\n";
    let imp = "impl module t::oob1;\nfn main() -> i64 {\n    let b = rt_u8buf_zeros(let 4);\n    let v = rt_u8buf_get(let b, let 4);\n    return v;\n}\n";
    let (ok, _, _) = build_and_run("u8_oob_get", api, imp, true);
    assert!(!ok, "OOB rt_u8buf_get must trap");
}

#[test]
fn v4_06_u8buf_oob_set_traps_cleanly() {
    let api = "api module t::oob2;\npub fn main() -> i64;\n";
    let imp = "impl module t::oob2;\nfn main() -> i64 {\n    let b = rt_u8buf_zeros(let 4);\n    rt_u8buf_set(let b, let 99, let 1);\n    return 0;\n}\n";
    let (ok, _, _) = build_and_run("u8_oob_set", api, imp, true);
    assert!(!ok, "OOB rt_u8buf_set must trap");
}

#[test]
fn v4_07_u8buf_oob_get_u32_traps_cleanly() {
    let api = "api module t::oob3;\npub fn main() -> i64;\n";
    let imp = "impl module t::oob3;\nfn main() -> i64 {\n    let b = rt_u8buf_zeros(let 4);\n    let v = rt_u8buf_get_u32(let b, let 2);\n    return v;\n}\n";
    let (ok, _, _) = build_and_run("u8_oob_u32", api, imp, true);
    assert!(!ok, "OOB rt_u8buf_get_u32 must trap");
}

#[test]
fn v4_08_f32buf_get_set_bits_e2e_tier1_and_release() {
    let api = "api module t::f32b;\npub fn main() -> i64;\n";
    let imp = "impl module t::f32b;\nfn main() -> i64 {\n    let b = rt_f32buf_zeros(let 4);\n    let two = rt_f32_from_i64(let 2);\n    let three = rt_f32_from_i64(let 3);\n    let five = rt_f32_from_i64(let 5);\n    rt_f32buf_set_bits(let b, let 0, let two);\n    rt_f32buf_set_bits(let b, let 1, let three);\n    rt_f32buf_set_bits(let b, let 2, let five);\n    let r = rt_f32_fma(let rt_f32buf_get_bits(let b, let 0), let rt_f32buf_get_bits(let b, let 1), let rt_f32buf_get_bits(let b, let 2));\n    rt_f32buf_drop(let b);\n    return rt_f32_to_i64_round(let r);\n}\n";
    let (ok1, out1, _) = build_and_run("f32b_t1", api, imp, false);
    let (ok2, out2, _) = build_and_run("f32b_rel", api, imp, true);
    assert!(ok1 && ok2);
    assert_eq!(out1.trim(), out2.trim());
    assert!(out1.contains("0x000000000000000b"), "expected 11 (2*3+5), got: {out1}");
}

#[test]
fn v4_09_f32buf_oob_get_traps_cleanly() {
    let api = "api module t::f32oob;\npub fn main() -> i64;\n";
    let imp = "impl module t::f32oob;\nfn main() -> i64 {\n    let b = rt_f32buf_zeros(let 2);\n    return rt_f32buf_get_bits(let b, let 2);\n}\n";
    let (ok, _, _) = build_and_run("f32_oob", api, imp, true);
    assert!(!ok, "OOB rt_f32buf_get_bits must trap");
}

#[test]
fn v4_10_f32_fma_and_sqrt_tier1_tier2_bit_exact_parity() {
    let api = "api module t::fma;\npub fn main() -> i64;\n";
    let imp = "impl module t::fma;\nfn main() -> i64 {\n    var acc: i64 = rt_f32_from_i64(let 1);\n    var i: i64 = 1;\n    while i <= 64 {\n        let a = rt_f32_div(let rt_f32_from_i64(let i), let rt_f32_from_i64(let 17));\n        let b = rt_f32_sqrt(let rt_f32_from_i64(let i + 3));\n        acc = rt_f32_fma(let a, let b, let acc);\n        i = i + 1;\n    }\n    return acc;\n}\n";
    let (ok1, out1, _) = build_and_run("fma_t1", api, imp, false);
    let (ok2, out2, _) = build_and_run("fma_rel", api, imp, true);
    assert!(ok1 && ok2);
    assert_eq!(out1.trim(), out2.trim(), "Tier-1 vs Tier-2 f32 fma/sqrt bit-exact mismatch");
}

#[test]
fn v4_11_f32_transcendentals_exp_sin_cos_pow_parity() {
    let api = "api module t::trans;\npub fn main() -> i64;\n";
    let imp = "impl module t::trans;\nfn main() -> i64 {\n    let x = rt_f32_div(let rt_f32_from_i64(let 1), let rt_f32_from_i64(let 2));\n    let e = rt_f32_exp(let x);\n    let s = rt_f32_sin(let x);\n    let c = rt_f32_cos(let x);\n    let p = rt_f32_pow(let rt_f32_from_i64(let 2), let rt_f32_from_i64(let 3));\n    let total = rt_f32_add(let rt_f32_add(let e, let s), let rt_f32_add(let c, let p));\n    return rt_f32_to_i64_round(let rt_f32_mul(let total, let rt_f32_from_i64(let 1000)));\n}\n";
    let (ok1, out1, _) = build_and_run("tr_t1", api, imp, false);
    let (ok2, out2, _) = build_and_run("tr_rel", api, imp, true);
    assert!(ok1 && ok2);
    assert_eq!(out1.trim(), out2.trim());
    // exp(0.5)+sin(0.5)+cos(0.5)+8 ≈ 1.64872+0.47943+0.87758+8 = 11.0057 -> 11006 (0x2afe)
    assert!(out1.contains("0x0000000000002afe"), "got: {out1}");
}

#[test]
fn v4_12_fn_addr_and_pal_scope_spawn_i64_multicore_sum() {
    let api = "api module t::mc;\npub fn main() -> i64;\n";
    let imp = "impl module t::mc;\npriv fn worker(let arg: i64) -> i64 {\n    return arg * arg;\n}\nfn main() -> i64 {\n    let sc = pal_scope_new();\n    var i: i64 = 1;\n    while i <= 8 {\n        pal_scope_spawn_i64(let sc, let worker, let i);\n        i = i + 1;\n    }\n    let sum = pal_scope_join_all(let sc);\n    pal_scope_drop(let sc);\n    return sum;\n}\n";
    let (ok, out, _) = build_and_run("mc_sum", api, imp, true);
    assert!(ok);
    // 1+4+9+16+25+36+49+64 = 204 = 0xcc
    assert!(out.contains("0x00000000000000cc"), "got: {out}");
}

// =========================================================================
// 2. 1brc Multi-Threaded Correctness & Cross-Language Parity (5 tests)
// =========================================================================

#[test]
fn v4_13_1brc_arvel_matches_cpp_sha256_on_100k_rows() {
    let root = workspace_root();
    let dir = make_temp_dir("1brc_cpp");
    let gen_bin = dir.join(if cfg!(windows) { "gen.exe" } else { "gen" });
    compile_c_tool(&root.join("bench/oss-suite/gen_data.c"), &gen_bin, &[]);
    let data = dir.join("m.txt");
    assert!(Command::new(&gen_bin).args(["--1brc"]).arg(&data).arg("100000").status().unwrap().success());

    let cpp_exe = dir.join(if cfg!(windows) { "cpp.exe" } else { "cpp" });
    let mut c = Command::new("clang++");
    c.args(["-std=c++23", "-O3"]).arg(root.join("bench/oss-suite/1brc/cpp/main.cpp")).arg("-o").arg(&cpp_exe);
    if cfg!(windows) {
        c.arg("-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH");
    } else {
        c.arg("-pthread");
    }
    assert!(c.status().unwrap().success());

    let arvel_exe = dir.join(if cfg!(windows) { "arvel.exe" } else { "arvel" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/1brc/arvel")).args(["--release", "--out"]).arg(&arvel_exe).status().unwrap().success());

    let oc = Command::new(&cpp_exe).env("OSS_1BRC_FILE", &data).output().unwrap();
    let oa = Command::new(&arvel_exe).env("OSS_1BRC_FILE", &data).output().unwrap();
    assert!(oc.status.success() && oa.status.success());
    let nc = String::from_utf8_lossy(&oc.stdout).replace("\r\n", "\n");
    let na = String::from_utf8_lossy(&oa.stdout).replace("\r\n", "\n");
    assert_eq!(na, nc, "1brc ARVEL vs C++23 output mismatch");
}

#[test]
fn v4_14_1brc_arvel_matches_rust_sha256_on_100k_rows() {
    let root = workspace_root();
    let dir = make_temp_dir("1brc_rust");
    let gen_bin = dir.join(if cfg!(windows) { "gen.exe" } else { "gen" });
    compile_c_tool(&root.join("bench/oss-suite/gen_data.c"), &gen_bin, &[]);
    let data = dir.join("m.txt");
    assert!(Command::new(&gen_bin).args(["--1brc"]).arg(&data).arg("100000").status().unwrap().success());

    let rust_exe = dir.join(if cfg!(windows) { "rs.exe" } else { "rs" });
    assert!(Command::new("rustc").args(["--edition", "2021", "-C", "opt-level=3"]).arg(root.join("bench/oss-suite/1brc/rust/main.rs")).arg("-o").arg(&rust_exe).status().unwrap().success());

    let arvel_exe = dir.join(if cfg!(windows) { "arvel.exe" } else { "arvel" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/1brc/arvel")).args(["--release", "--out"]).arg(&arvel_exe).status().unwrap().success());

    let or = Command::new(&rust_exe).env("OSS_1BRC_FILE", &data).output().unwrap();
    let oa = Command::new(&arvel_exe).env("OSS_1BRC_FILE", &data).output().unwrap();
    assert!(or.status.success() && oa.status.success());
    let nr = String::from_utf8_lossy(&or.stdout).replace("\r\n", "\n");
    let na = String::from_utf8_lossy(&oa.stdout).replace("\r\n", "\n");
    assert_eq!(na, nr, "1brc ARVEL vs Rust output mismatch");
}

#[test]
fn v4_15_1brc_handles_negative_and_boundary_temps_accurately() {
    let root = workspace_root();
    let dir = make_temp_dir("1brc_edge");
    let data = dir.join("edge.txt");
    fs::write(&data, "Zurich;-99.9\nZurich;99.9\nAlpha;-0.5\nAlpha;-0.6\nBeta;0.0\n").unwrap();
    let arvel_exe = dir.join(if cfg!(windows) { "arvel.exe" } else { "arvel" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/1brc/arvel")).args(["--release", "--out"]).arg(&arvel_exe).status().unwrap().success());
    let oa = Command::new(&arvel_exe).env("OSS_1BRC_FILE", &data).output().unwrap();
    assert!(oa.status.success());
    let s = String::from_utf8_lossy(&oa.stdout).replace("\r\n", "\n");
    assert_eq!(s, "{Alpha=-0.6/-0.5/-0.5, Beta=0.0/0.0/0.0, Zurich=-99.9/0.0/99.9}\n");
}

#[test]
fn v4_16_1brc_arvel_source_formatted_clean_and_parses() {
    let root = workspace_root();
    let p = root.join("bench/oss-suite/1brc/arvel/main.arvel.impl");
    let src = fs::read_to_string(&p).unwrap();
    assert!(arvel_fmt::is_formatted(&src));
    let parsed = parse_file(FileId::new(0), &src);
    assert!(!parsed.diags.has_errors());
}

#[test]
fn v4_17_1brc_multicore_deterministic_across_repeated_runs() {
    let root = workspace_root();
    let dir = make_temp_dir("1brc_det");
    let gen_bin = dir.join(if cfg!(windows) { "gen.exe" } else { "gen" });
    compile_c_tool(&root.join("bench/oss-suite/gen_data.c"), &gen_bin, &[]);
    let data = dir.join("m.txt");
    assert!(Command::new(&gen_bin).args(["--1brc"]).arg(&data).arg("80000").status().unwrap().success());
    let arvel_exe = dir.join(if cfg!(windows) { "arvel.exe" } else { "arvel" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/1brc/arvel")).args(["--release", "--out"]).arg(&arvel_exe).status().unwrap().success());
    let r1 = Command::new(&arvel_exe).env("OSS_1BRC_FILE", &data).output().unwrap().stdout;
    let r2 = Command::new(&arvel_exe).env("OSS_1BRC_FILE", &data).output().unwrap().stdout;
    let r3 = Command::new(&arvel_exe).env("OSS_1BRC_FILE", &data).output().unwrap().stdout;
    assert_eq!(r1, r2);
    assert_eq!(r2, r3);
}

// =========================================================================
// 3. llama2.c Deterministic 128-Token Greedy Parity (4 tests)
// =========================================================================

#[test]
fn v4_18_llama2_arvel_matches_c_128_greedy_tokens_and_logits() {
    let root = workspace_root();
    let dir = make_temp_dir("l2_c");
    let gen_bin = dir.join(if cfg!(windows) { "gen.exe" } else { "gen" });
    compile_c_tool(&root.join("bench/oss-suite/gen_data.c"), &gen_bin, &[]);
    let ckpt = dir.join("llama2.bin");
    assert!(Command::new(&gen_bin).args(["--llama2"]).arg(&ckpt).status().unwrap().success());

    let c_exe = dir.join(if cfg!(windows) { "l2_c.exe" } else { "l2_c" });
    compile_c_tool(&root.join("bench/oss-suite/llama2/c/main.c"), &c_exe, &["-ffp-contract=off"]);

    let a_exe = dir.join(if cfg!(windows) { "l2_a.exe" } else { "l2_a" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/llama2/arvel")).args(["--release", "--out"]).arg(&a_exe).status().unwrap().success());

    let oc = Command::new(&c_exe).arg(&ckpt).output().unwrap();
    let oa = Command::new(&a_exe).env("OSS_LLAMA2_FILE", &ckpt).output().unwrap();
    assert!(oc.status.success() && oa.status.success());
    let sc = String::from_utf8_lossy(&oc.stdout).replace("\r\n", "\n");
    let sa = String::from_utf8_lossy(&oa.stdout).replace("\r\n", "\n");
    let lines_c: Vec<&str> = sc.lines().collect();
    let lines_a: Vec<&str> = sa.lines().collect();
    assert_eq!(lines_a.len(), 2, "expected 2 lines from ARVEL llama2: {sa}");
    assert_eq!(lines_c.len(), 2, "expected 2 lines from C llama2: {sc}");
    assert_eq!(lines_a[0], lines_c[0], "llama2 ARVEL vs C 128-token sequence mismatch");
    let q_a: i64 = lines_a[1].strip_prefix("LOGITS_Q1000: ").unwrap().trim().parse().unwrap();
    let q_c: i64 = lines_c[1].strip_prefix("LOGITS_Q1000: ").unwrap().trim().parse().unwrap();
    assert!(
        (q_a - q_c).abs() <= 2,
        "llama2 ARVEL (f32x8 pairwise tree) vs C (scalar) logits diverged beyond 2e-3: arvel={q_a} c={q_c}"
    );
}

#[test]
fn v4_19_llama2_arvel_tier1_matches_tier2_release_tokens() {
    let root = workspace_root();
    let dir = make_temp_dir("l2_t12");
    let gen_bin = dir.join(if cfg!(windows) { "gen.exe" } else { "gen" });
    compile_c_tool(&root.join("bench/oss-suite/gen_data.c"), &gen_bin, &[]);
    let ckpt = dir.join("llama2.bin");
    assert!(Command::new(&gen_bin).args(["--llama2"]).arg(&ckpt).status().unwrap().success());

    let t1_exe = dir.join(if cfg!(windows) { "l2_t1.exe" } else { "l2_t1" });
    let rel_exe = dir.join(if cfg!(windows) { "l2_rel.exe" } else { "l2_rel" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/llama2/arvel")).args(["--tier1", "--out"]).arg(&t1_exe).status().unwrap().success());
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/llama2/arvel")).args(["--release", "--out"]).arg(&rel_exe).status().unwrap().success());

    let o1 = Command::new(&t1_exe).env("OSS_LLAMA2_FILE", &ckpt).output().unwrap();
    let o2 = Command::new(&rel_exe).env("OSS_LLAMA2_FILE", &ckpt).output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    assert_eq!(o1.stdout, o2.stdout, "llama2 Tier-1 vs Tier-2 bit-exact parity failed");
}

#[test]
fn v4_20_llama2_arvel_source_formatted_clean_and_parses() {
    let root = workspace_root();
    let p = root.join("bench/oss-suite/llama2/arvel/main.arvel.impl");
    let src = fs::read_to_string(&p).unwrap();
    assert!(arvel_fmt::is_formatted(&src));
    let parsed = parse_file(FileId::new(0), &src);
    assert!(!parsed.diags.has_errors());
}

#[test]
fn v4_21_llama2_checkpoint_binary_layout_verified() {
    let root = workspace_root();
    let dir = make_temp_dir("l2_hdr");
    let gen_bin = dir.join(if cfg!(windows) { "gen.exe" } else { "gen" });
    compile_c_tool(&root.join("bench/oss-suite/gen_data.c"), &gen_bin, &[]);
    let ckpt = dir.join("llama2.bin");
    assert!(Command::new(&gen_bin).args(["--llama2"]).arg(&ckpt).status().unwrap().success());
    let bytes = fs::read(&ckpt).unwrap();
    assert_eq!(bytes.len(), 21_509_148);
    let dim = i32::from_le_bytes(bytes[0..4].try_into().unwrap());
    let hidden = i32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let layers = i32::from_le_bytes(bytes[8..12].try_into().unwrap());
    let heads = i32::from_le_bytes(bytes[12..16].try_into().unwrap());
    let vocab = i32::from_le_bytes(bytes[20..24].try_into().unwrap());
    assert_eq!((dim, hidden, layers, heads, vocab), (256, 768, 6, 8, 1024));
}

// =========================================================================
// 4. lz4-block Bidirectional C <-> ARVEL Cross-Decompression & Safety (5 tests)
// =========================================================================

#[test]
fn v4_22_lz4_arvel_compress_c_decompress_exact_sha256() {
    let root = workspace_root();
    let dir = make_temp_dir("lz4_a2c");
    let gen_bin = dir.join(if cfg!(windows) { "gen.exe" } else { "gen" });
    compile_c_tool(&root.join("bench/oss-suite/gen_data.c"), &gen_bin, &[]);
    let corpus = dir.join("c.bin");
    assert!(Command::new(&gen_bin).args(["--lz4"]).arg(&corpus).arg("1").status().unwrap().success());

    let c_exe = dir.join(if cfg!(windows) { "lz4_c.exe" } else { "lz4_c" });
    compile_c_tool(&root.join("bench/oss-suite/lz4/c/main.c"), &c_exe, &[]);
    let a_exe = dir.join(if cfg!(windows) { "lz4_a.exe" } else { "lz4_a" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/lz4/arvel")).args(["--release", "--out"]).arg(&a_exe).status().unwrap().success());

    let comp = dir.join("a.lz4");
    let out = dir.join("out.bin");
    let orig_len = fs::metadata(&corpus).unwrap().len().to_string();
    assert!(Command::new(&a_exe).env("OSS_LZ4_MODE", "compress").env("OSS_LZ4_IN", &corpus).env("OSS_LZ4_OUT", &comp).status().unwrap().success());
    assert!(Command::new(&c_exe).env("OSS_LZ4_MODE", "decompress").env("OSS_LZ4_IN", &comp).env("OSS_LZ4_OUT", &out).env("OSS_LZ4_ORIG_LEN", &orig_len).status().unwrap().success());
    assert_eq!(fs::read(&corpus).unwrap(), fs::read(&out).unwrap());
}

#[test]
fn v4_23_lz4_c_compress_arvel_decompress_exact_sha256() {
    let root = workspace_root();
    let dir = make_temp_dir("lz4_c2a");
    let gen_bin = dir.join(if cfg!(windows) { "gen.exe" } else { "gen" });
    compile_c_tool(&root.join("bench/oss-suite/gen_data.c"), &gen_bin, &[]);
    let corpus = dir.join("c.bin");
    assert!(Command::new(&gen_bin).args(["--lz4"]).arg(&corpus).arg("1").status().unwrap().success());

    let c_exe = dir.join(if cfg!(windows) { "lz4_c.exe" } else { "lz4_c" });
    compile_c_tool(&root.join("bench/oss-suite/lz4/c/main.c"), &c_exe, &[]);
    let a_exe = dir.join(if cfg!(windows) { "lz4_a.exe" } else { "lz4_a" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/lz4/arvel")).args(["--release", "--out"]).arg(&a_exe).status().unwrap().success());

    let comp = dir.join("c.lz4");
    let out = dir.join("out.bin");
    let orig_len = fs::metadata(&corpus).unwrap().len().to_string();
    assert!(Command::new(&c_exe).env("OSS_LZ4_MODE", "compress").env("OSS_LZ4_IN", &corpus).env("OSS_LZ4_OUT", &comp).status().unwrap().success());
    assert!(Command::new(&a_exe).env("OSS_LZ4_MODE", "decompress").env("OSS_LZ4_IN", &comp).env("OSS_LZ4_OUT", &out).env("OSS_LZ4_ORIG_LEN", &orig_len).status().unwrap().success());
    assert_eq!(fs::read(&corpus).unwrap(), fs::read(&out).unwrap());
}

#[test]
fn v4_24_lz4_arvel_rejects_truncated_literal_stream() {
    let root = workspace_root();
    let dir = make_temp_dir("lz4_trunc");
    let a_exe = dir.join(if cfg!(windows) { "lz4_a.exe" } else { "lz4_a" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/lz4/arvel")).args(["--release", "--out"]).arg(&a_exe).status().unwrap().success());
    let bad = dir.join("bad.lz4");
    // Token 0x50 says 5 literal bytes follow, but only 2 bytes exist -> must reject!
    fs::write(&bad, [0x50u8, b'A', b'B']).unwrap();
    let out = dir.join("out.bin");
    let st = Command::new(&a_exe).env("OSS_LZ4_MODE", "decompress").env("OSS_LZ4_IN", &bad).env("OSS_LZ4_OUT", &out).env("OSS_LZ4_ORIG_LEN", "64").status().unwrap();
    assert!(!st.success(), "truncated LZ4 stream must be rejected");
}

#[test]
fn v4_25_lz4_arvel_rejects_zero_and_oob_match_offset() {
    let root = workspace_root();
    let dir = make_temp_dir("lz4_off");
    let a_exe = dir.join(if cfg!(windows) { "lz4_a.exe" } else { "lz4_a" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/lz4/arvel")).args(["--release", "--out"]).arg(&a_exe).status().unwrap().success());
    let bad_zero = dir.join("zero.lz4");
    // 1 literal 'A', then offset = 0 (illegal!)
    fs::write(&bad_zero, [0x10u8, b'A', 0x00, 0x00]).unwrap();
    let bad_oob = dir.join("oob.lz4");
    // 1 literal 'A', then offset = 10 > op(1) (illegal!)
    fs::write(&bad_oob, [0x10u8, b'A', 0x0A, 0x00]).unwrap();
    let out = dir.join("out.bin");
    assert!(!Command::new(&a_exe).env("OSS_LZ4_MODE", "decompress").env("OSS_LZ4_IN", &bad_zero).env("OSS_LZ4_OUT", &out).env("OSS_LZ4_ORIG_LEN", "64").status().unwrap().success());
    assert!(!Command::new(&a_exe).env("OSS_LZ4_MODE", "decompress").env("OSS_LZ4_IN", &bad_oob).env("OSS_LZ4_OUT", &out).env("OSS_LZ4_ORIG_LEN", "64").status().unwrap().success());
}

#[test]
fn v4_26_lz4_arvel_rejects_output_buffer_overflow() {
    let root = workspace_root();
    let dir = make_temp_dir("lz4_ovf");
    let a_exe = dir.join(if cfg!(windows) { "lz4_a.exe" } else { "lz4_a" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/oss-suite/lz4/arvel")).args(["--release", "--out"]).arg(&a_exe).status().unwrap().success());
    let bad = dir.join("ovf.lz4");
    // 8 literal bytes into a 4-byte output cap -> must reject!
    fs::write(&bad, [0x80u8, 1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    let out = dir.join("out.bin");
    let st = Command::new(&a_exe).env("OSS_LZ4_MODE", "decompress").env("OSS_LZ4_IN", &bad).env("OSS_LZ4_OUT", &out).env("OSS_LZ4_ORIG_LEN", "4").status().unwrap();
    assert!(!st.success(), "output overflow in LZ4 decompressor must be rejected");
}

// =========================================================================
// 5. Dense-u8 json-arena & OSS Suite Completeness (2 tests)
// =========================================================================

#[test]
fn v4_27_json_arena_dense_u8buf_preserves_exact_checksum() {
    let root = workspace_root();
    let dir = make_temp_dir("json_u8");
    let exe = dir.join(if cfg!(windows) { "json.exe" } else { "json" });
    assert!(arvel_cmd().args(["build"]).arg(root.join("bench/real-world/json-arena/arvel")).args(["--release", "--out"]).arg(&exe).status().unwrap().success());
    let out = Command::new(&exe).output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("0x0000b50c00402dca"), "json-arena checksum mismatch: {s}");
}

#[test]
fn v4_28_oss_suite_all_5_languages_and_runner_present() {
    let root = workspace_root();
    for rel in [
        "bench/oss-suite/gen_data.c",
        "bench/oss-suite/run_oss_bench_1.py",
        "bench/oss-suite/1brc/cpp/main.cpp",
        "bench/oss-suite/1brc/rust/main.rs",
        "bench/oss-suite/1brc/zig/main.zig",
        "bench/oss-suite/1brc/go/main.go",
        "bench/oss-suite/1brc/arvel/main.arvel.api",
        "bench/oss-suite/1brc/arvel/main.arvel.impl",
        "bench/oss-suite/llama2/c/main.c",
        "bench/oss-suite/llama2/rust/main.rs",
        "bench/oss-suite/llama2/zig/main.zig",
        "bench/oss-suite/llama2/go/main.go",
        "bench/oss-suite/llama2/arvel/main.arvel.api",
        "bench/oss-suite/llama2/arvel/main.arvel.impl",
        "bench/oss-suite/lz4/c/main.c",
        "bench/oss-suite/lz4/rust/main.rs",
        "bench/oss-suite/lz4/zig/main.zig",
        "bench/oss-suite/lz4/go/main.go",
        "bench/oss-suite/lz4/arvel/main.arvel.api",
        "bench/oss-suite/lz4/arvel/main.arvel.impl",
    ] {
        assert!(root.join(rel).exists(), "missing required OSS suite file: {rel}");
    }
}
