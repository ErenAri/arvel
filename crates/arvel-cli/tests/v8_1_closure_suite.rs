//! V8.1-CLOSURE Verification Suite (22 tests).
//!
//! Verifies all 4 surgical pre-v1.0.0 closure steps:
//! - Step 1: Opt-in `IORING_REGISTER_BUFFERS` (`uring_register_buffers`, cold ring unregistered by
//!   default, explicit registration activates fixed buffers) + `uring_submit_and_wait`.
//! - Step 2: Composable SIMD selection-vector primitives (`i64x4_eq_mask`, `i64x4_and_eq_mask`,
//!   `i64x4_and_ge_mask`, `mask_pack_indices`), Hybrid RAG B1/B2 parity (`V7_RAG_REPS`), edge cases.
//! - Step 3: Workload C3 `QD=16` batched `io_uring` `async-pages` across all 5 languages, bit-exact
//!   checksum parity, `E-MEM-001` multi-buffer rejection, and `QD=16` mid-flight `CancelToken` drain.
//! - Step 4: Formatting, docs (`impl_files_read=0`), `CHANGELOG.md`, zero `unsafe`, and CI wiring.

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
        "arvel_v81_{}_{}_{}",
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
    let bout = cmd.output().expect("arvel build failed to spawn");
    assert!(
        bout.status.success(),
        "arvel build failed for {}:\nSTDOUT:\n{}\nSTDERR:\n{}",
        tag,
        String::from_utf8_lossy(&bout.stdout),
        String::from_utf8_lossy(&bout.stderr)
    );

    let rout = Command::new(&out_bin)
        .current_dir(&dir)
        .output()
        .expect("compiled binary failed to spawn");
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
// Step 1: Opt-In IORING_REGISTER_BUFFERS & Batched submit_and_wait
// =========================================================================

#[test]
fn v81_01_uring_new_starts_unregistered_by_default() {
    let api = "api module v81_t01;\npub fn main() -> i64;\n";
    let imp = r#"impl module v81_t01;
import std::uring;
fn main() -> i64 {
    let ring = uring_new(let 16, let 4, let 4096);
    let act = uring_fixed_bufs_active(let ring);
    let _dr = uring_drop(let ring);
    return act;
}
"#;
    let (out, _, code) = build_and_run_inline("t01", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000000"), "cold ring must start unregistered, got: {out}");
}

#[test]
fn v81_02_uring_register_buffers_explicit_call_idempotent_and_valid() {
    let api = "api module v81_t02;\npub fn main() -> i64;\n";
    let imp = r#"impl module v81_t02;
import std::uring;
fn main() -> i64 {
    let ring = uring_new(let 16, let 4, let 4096);
    let r1 = uring_register_buffers(let ring);
    let r2 = uring_register_buffers(let ring);
    let act = uring_fixed_bufs_active(let ring);
    let _dr = uring_drop(let ring);
    if r1 == act && r2 == act && (act == 0 || act == 1) {
        return 1;
    }
    return 0;
}
"#;
    let (out, _, code) = build_and_run_inline("t02", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000001"), "got: {out}");
}

#[test]
fn v81_03_uring_submit_and_wait_batched_4_writes_and_reads() {
    let api = "api module v81_t03;\npub fn main() -> i64;\n";
    let imp = r#"impl module v81_t03;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 32, let 4, let 512);
    let _reg = pal_uring_register_buffers(let ring);
    let path = "v81_t03_batch.dat";
    let fd = pal_uring_open_file(let path, let 17, let 1);
    let out_res = pal_alloc(let 8);
    var k = 0;
    while k < 4 {
        let bh = pal_uring_acquire_buf(let ring);
        let bp = pal_uring_buf_ptr(let ring, let bh);
        pal_store_i64(let bp, let (k + 1) * 100);
        let _sw = pal_uring_submit_write(let ring, let fd, let k * 512, let 512, let bh);
        k = k + 1;
    }
    let _saw = pal_uring_submit_and_wait(let ring, let 4);
    var c = 0;
    while c < 4 {
        let dh = pal_uring_wait_one(let ring, let 0, let out_res);
        let _rel = pal_uring_buf_release(let ring, let dh);
        c = c + 1;
    }
    var sum = 0;
    var r = 0;
    while r < 4 {
        let rb = pal_uring_acquire_buf(let ring);
        let _sr = pal_uring_submit_read(let ring, let fd, let r * 512, let 512, let rb);
        r = r + 1;
    }
    let _saw2 = pal_uring_submit_and_wait(let ring, let 4);
    var c2 = 0;
    while c2 < 4 {
        let dh = pal_uring_wait_one(let ring, let 0, let out_res);
        let rp = pal_uring_buf_ptr(let ring, let dh);
        sum = sum + pal_load_i64(let rp);
        let _rel = pal_uring_buf_release(let ring, let dh);
        c2 = c2 + 1;
    }
    let leased = pal_uring_leased_count(let ring);
    let _cf = pal_uring_close_file(let fd);
    let _rm = pal_fs_remove(let path, let 17);
    let _dr = pal_uring_drop(let ring);
    pal_free(let out_res);
    if leased != 0 {
        return -1;
    }
    return sum;
}
"#;
    // 100 + 200 + 300 + 400 = 1000 = 0x3e8
    let (out, _, code) = build_and_run_inline("t03", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x00000000000003e8"), "got: {out}");
}

#[test]
fn v81_04_std_uring_api_exposes_register_buffers_and_submit_and_wait() {
    let api = std::fs::read_to_string(repo_root().join("std/uring/uring.arvel.api")).unwrap();
    assert!(api.contains("pub fn uring_register_buffers("));
    assert!(api.contains("pub fn uring_submit_and_wait("));
}

// =========================================================================
// Step 2: Columnar SIMD Selection-Vector & Hybrid RAG B1/B2 Parity
// =========================================================================

#[test]
fn v81_05_simd_i64x4_eq_and_eq_and_ge_mask_pack_indices_exact() {
    let api = "api module v81_t05;\npub fn main() -> i64;\n";
    let imp = r#"impl module v81_t05;
import std::simd;
fn main() -> i64 {
    let n = 35;
    let c0: Vec[i64] = vec_zeros(let n);
    let c1: Vec[i64] = vec_zeros(let n);
    let c2: Vec[i64] = vec_zeros(let n);
    let mask: Vec[u8] = vec_zeros(let n);
    let sel: Vec[i64] = vec_zeros(let n);
    var i = 0;
    while i < n {
        c0[i] = i % 3;
        c1[i] = i % 2;
        c2[i] = i * 10;
        i = i + 1;
    }
    // Matches where i%3 == 1 && i%2 == 0 && i*10 >= 100 => i in {10, 16, 22, 28, 34} => sum = 110
    let _m1 = simd_i64x4_eq_mask(let c0.data(), let 1, let mask.data(), let n);
    let _m2 = simd_i64x4_and_eq_mask(let c1.data(), let 0, let mask.data(), let n);
    let _m3 = simd_i64x4_and_ge_mask(let c2.data(), let 100, let mask.data(), let n);
    let cnt = simd_mask_pack_indices(let mask.data(), let 0, let n, let sel.data());
    var sum = 0;
    var k = 0;
    while k < cnt {
        sum = sum + sel[k];
        k = k + 1;
    }
    c0.drop();
    c1.drop();
    c2.drop();
    mask.drop();
    sel.drop();
    if cnt != 5 {
        return -1;
    }
    return sum;
}
"#;
    // 110 = 0x6e
    let (out, _, code) = build_and_run_inline("t05", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x000000000000006e"), "got: {out}");
}

#[test]
fn v81_06_simd_mask_pack_indices_empty_and_nonzero_base_idx() {
    let api = "api module v81_t06;\npub fn main() -> i64;\n";
    let imp = r#"impl module v81_t06;
import std::simd;
fn main() -> i64 {
    let mask: Vec[u8] = vec_zeros(let 19);
    let sel: Vec[i64] = vec_zeros(let 19);
    let c0 = simd_mask_pack_indices(let mask.data(), let 100, let 19, let sel.data());
    mask[3] = 1;
    mask[18] = 1;
    let c1 = simd_mask_pack_indices(let mask.data(), let 100, let 19, let sel.data());
    let s = sel[0] + sel[1];
    mask.drop();
    sel.drop();
    if c0 != 0 || c1 != 2 {
        return -1;
    }
    return s;
}
"#;
    // 103 + 118 = 221 = 0xdd
    let (out, _, code) = build_and_run_inline("t06", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x00000000000000dd"), "got: {out}");
}

#[test]
fn v81_07_simd_selection_vector_tier1_vs_tier2_bit_exact() {
    let api = "api module v81_t07;\npub fn main() -> i64;\n";
    let imp = r#"impl module v81_t07;
import std::simd;
fn main() -> i64 {
    let n = 67;
    let c: Vec[i64] = vec_zeros(let n);
    let mask: Vec[u8] = vec_zeros(let n);
    let sel: Vec[i64] = vec_zeros(let n);
    var i = 0;
    while i < n {
        c[i] = i % 5;
        i = i + 1;
    }
    let _m = i64x4_eq_mask(let c.data(), let 2, let mask.data(), let n);
    let cnt = mask_pack_indices(let mask.data(), let 10, let n, let sel.data());
    var acc = cnt * 1000;
    var k = 0;
    while k < cnt {
        acc = acc + sel[k];
        k = k + 1;
    }
    c.drop();
    mask.drop();
    sel.drop();
    return acc;
}
"#;
    let (o1, _, c1) = build_and_run_inline("t07_t1", api, imp, false);
    let (o2, _, c2) = build_and_run_inline("t07_t2", api, imp, true);
    assert_eq!(c1, 0);
    assert_eq!(c2, 0);
    assert_eq!(o1.trim(), o2.trim());
}

#[test]
fn v81_08_rag_b1_cold_and_b2_warm_exact_checksum_parity_tier1_and_release() {
    let rag_dir = repo_root().join("bench/v7-arvel-db/rag/arvel");
    let b1 = build_and_run_dir(
        "t08_b1",
        &rag_dir,
        true,
        &[("V7_RAG_N", "4096"), ("V7_RAG_Q", "16"), ("V7_THREADS", "4"), ("V7_RAG_REPS", "1")],
    );
    let b2 = build_and_run_dir(
        "t08_b2",
        &rag_dir,
        true,
        &[("V7_RAG_N", "4096"), ("V7_RAG_Q", "16"), ("V7_THREADS", "4"), ("V7_RAG_REPS", "4")],
    );
    let b2_t1 = build_and_run_dir(
        "t08_b2_t1",
        &rag_dir,
        false,
        &[("V7_RAG_N", "4096"), ("V7_RAG_Q", "16"), ("V7_THREADS", "4"), ("V7_RAG_REPS", "2")],
    );
    let c1 = b1.lines().nth(1).unwrap().trim();
    let c2 = b2.lines().nth(1).unwrap().trim();
    let c3 = b2_t1.lines().nth(1).unwrap().trim();
    assert_eq!(c1, c2, "RAG B1 vs B2 checksum mismatch!");
    assert_eq!(c1, c3, "RAG B2 Release vs Tier-1 checksum mismatch!");
}

#[test]
fn v81_09_rag_b2_warm_all_available_languages_bit_exact_via_harness() {
    let Some(py) = find_python() else {
        return;
    };
    let out = Command::new(&py)
        .arg(repo_root().join("bench/v7-arvel-db/run_v7_bench.py"))
        .arg("--iters")
        .arg("1")
        .arg("--only")
        .arg("rag-b2")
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
        .expect("run_v7_bench.py rag-b2 failed");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "STDOUT:\n{stdout}\nSTDERR:\n{stderr}");
    assert!(stdout.contains("V7_ARVEL_DB [rag-b2] [arvel]:"), "stdout: {stdout}");
    assert!(stdout.contains("match=1"), "stdout: {stdout}");
}

#[test]
fn v81_10_std_simd_api_exposes_selection_vector_primitives() {
    let api = std::fs::read_to_string(repo_root().join("std/simd/simd.arvel.api")).unwrap();
    assert!(api.contains("pub fn i64x4_eq_mask("));
    assert!(api.contains("pub fn i64x4_and_eq_mask("));
    assert!(api.contains("pub fn i64x4_and_ge_mask("));
    assert!(api.contains("pub fn mask_pack_indices("));
}

// =========================================================================
// Step 3: Workload C3 QD=16 Batched io_uring Storage Engine (async-pages)
// =========================================================================

#[test]
fn v81_11_async_pages_all_5_language_sources_present() {
    let base = repo_root().join("bench/v7-arvel-db/async-pages");
    for rel in [
        "arvel/main.arvel.api",
        "arvel/main.arvel.impl",
        "cpp/main.cpp",
        "rust/main.rs",
        "zig/main.zig",
        "go/main.go",
    ] {
        assert!(base.join(rel).is_file(), "missing async-pages/{rel}");
    }
}

#[test]
fn v81_12_async_pages_arvel_tier1_vs_release_bit_exact_checksum() {
    let dir = repo_root().join("bench/v7-arvel-db/async-pages/arvel");
    let envs = [("V81_PAGES", "64"), ("V81_ROUNDS", "16")];
    let o1 = build_and_run_dir("t12_t1", &dir, false, &envs);
    let o2 = build_and_run_dir("t12_t2", &dir, true, &envs);
    let c1 = o1.lines().nth(1).unwrap().trim();
    let c2 = o2.lines().nth(1).unwrap().trim();
    assert_eq!(c1, c2, "async-pages Tier-1 vs Release mismatch!");
    assert_ne!(c1, "0x0000000000000000");
}

#[test]
fn v81_13_async_pages_all_available_languages_bit_exact_via_harness() {
    let Some(py) = find_python() else {
        return;
    };
    let out = Command::new(&py)
        .arg(repo_root().join("bench/v7-arvel-db/run_v7_bench.py"))
        .arg("--iters")
        .arg("1")
        .arg("--only")
        .arg("async-pages")
        .arg("--c3-pages")
        .arg("64")
        .arg("--c3-rounds")
        .arg("16")
        .arg("--arvel")
        .arg(arvel_bin())
        .env("ARVEL_STD_DIR", repo_root().join("std"))
        .output()
        .expect("run_v7_bench.py async-pages failed");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "STDOUT:\n{stdout}\nSTDERR:\n{stderr}");
    assert!(stdout.contains("V7_ARVEL_DB [async-pages] [arvel]:"), "stdout: {stdout}");
    assert!(stdout.contains("match=1"), "stdout: {stdout}");
}

#[test]
fn v81_14_qd16_mid_flight_cancel_token_drain_leased_zero() {
    let api = "api module v81_t14;\npub fn main() -> i64;\n";
    let imp = r#"impl module v81_t14;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 64, let 16, let 4096);
    let _reg = pal_uring_register_buffers(let ring);
    let scope = pal_scope_new();
    let tok = pal_scope_cancel_token(let scope);
    var i = 0;
    while i < 16 {
        let _n = pal_uring_submit_nop(let ring);
        i = i + 1;
    }
    let _sb = pal_uring_submit_batch(let ring);
    let _c = pal_scope_cancel(let scope);
    let _drn = pal_uring_cancel_and_drain(let ring, let tok);
    let leased = pal_uring_leased_count(let ring);
    let _sd = pal_scope_drop(let scope);
    let _dr = pal_uring_drop(let ring);
    return leased;
}
"#;
    let (out, _, code) = build_and_run_inline("t14", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000000"), "got: {out}");
}

#[test]
fn v81_15_qd16_multi_buffer_use_after_sink_rejected_e_mem_001() {
    let dir = make_tmp_dir("t15");
    let src_dir = dir.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::write(
        src_dir.join("main.arvel.api"),
        "api module v81_t15;\npub struct PageBuf { pub slot: i64 }\npub fn submit_page(sink b: PageBuf) -> i64;\npub fn main() -> i64;\n",
    )
    .unwrap();
    std::fs::write(
        src_dir.join("main.arvel.impl"),
        r#"impl module v81_t15;
fn submit_page(sink b: PageBuf) -> i64 {
    return b.slot;
}
fn main() -> i64 {
    let b0 = PageBuf.{ slot: 0 };
    let b1 = PageBuf.{ slot: 1 };
    let _s0 = submit_page(sink b0);
    let _s1 = submit_page(sink b1);
    return b0.slot;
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
fn v81_16_arvel_v8_tsan_probe_includes_qd16_cancel_and_passes() {
    let dir = repo_root().join("examples/arvel-v8-tsan");
    let out = build_and_run_dir("t16", &dir, true, &[]);
    assert!(
        out.contains("0x00000000000003e8") || out.contains("0x00000000000003e9"),
        "got: {out}"
    );
}

// =========================================================================
// Step 4: Formatting, Docs, Zero Unsafe, CHANGELOG.md, CI Wiring
// =========================================================================

#[test]
fn v81_17_arvel_fmt_check_async_pages_and_rag_and_std_simd() {
    for rel in [
        "bench/v7-arvel-db/async-pages/arvel",
        "bench/v7-arvel-db/rag/arvel",
        "std/simd",
        "std/uring",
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
fn v81_18_arvel_doc_std_impl_files_read_zero() {
    let dir = make_tmp_dir("t18");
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
    assert!(stdout.contains("impl_files_read=0"), "stdout: {stdout}");
}

#[test]
fn v81_19_zero_unsafe_in_async_pages_and_rag_arvel() {
    for rel in [
        "bench/v7-arvel-db/async-pages/arvel/main.arvel.impl",
        "bench/v7-arvel-db/rag/arvel/main.arvel.impl",
        "bench/v7-arvel-db/wal-kv/arvel/main.arvel.impl",
        "examples/arvel-v8-tsan/arvel_v8_tsan.arvel.impl",
    ] {
        let txt = std::fs::read_to_string(repo_root().join(rel)).unwrap();
        assert!(!txt.contains("unsafe"), "unexpected unsafe in {rel}");
    }
}

#[test]
fn v81_20_changelog_md_exists_and_summarizes_v0_to_v81() {
    let txt = std::fs::read_to_string(repo_root().join("CHANGELOG.md")).unwrap();
    assert!(txt.contains("V8.1-CLOSURE"));
    assert!(txt.contains("v1.0.0"));
    assert!(txt.contains("IORING_REGISTER_BUFFERS"));
    assert!(txt.contains("QD=16"));
}

#[test]
fn v81_21_run_v7_bench_supports_with_b2_and_with_c3_flags() {
    let py = std::fs::read_to_string(repo_root().join("bench/v7-arvel-db/run_v7_bench.py")).unwrap();
    assert!(py.contains("--with-b2"));
    assert!(py.contains("--with-c3"));
    assert!(py.contains("rag-b2"));
    assert!(py.contains("async-pages"));
}

#[test]
fn v81_22_ci_workflow_wires_v81_b2_c3_and_qd16_tsan_gate() {
    let yml = std::fs::read_to_string(repo_root().join(".github/workflows/ci.yml")).unwrap();
    assert!(yml.contains("V8.1-CLOSURE"));
    assert!(yml.contains("--with-b2"));
    assert!(yml.contains("--with-c3"));
    assert!(yml.contains("V81_URING_QD16_TSAN_VERIFIED: OK"));
}
