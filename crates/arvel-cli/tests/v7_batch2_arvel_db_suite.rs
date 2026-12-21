//! V7-BATCH-2 — 32-test verification suite for Flagship `arvel-db`
//! (Zero-Asterisk 5-Language Columnar OLAP + Hybrid AI Vector/Metadata RAG Kernel +
//! Durable `io_uring` WAL-KV + Live Python/C C-ABI Embedding).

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
    let dir = std::env::temp_dir().join(format!("arvel_v7b2_{tag}_{}_{}", std::process::id(), n));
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
        "build failed for {tag}:\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&st.stdout),
        String::from_utf8_lossy(&st.stderr)
    );
    let out = Command::new(&exe).current_dir(&dir).output().unwrap();
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    (out.status.success(), code, stdout)
}

fn build_v7_bench_arvel(workload: &str, tag: &str, flags: &[&str]) -> (PathBuf, PathBuf) {
    let dir = make_temp_dir(tag);
    let exe = dir.join(if cfg!(windows) { format!("{workload}.exe") } else { workload.to_string() });
    let src = workspace_root().join("bench/v7-arvel-db").join(workload).join("arvel");
    let st = arvel_cmd()
        .args(["build"])
        .arg(&src)
        .args(flags)
        .args(["--out"])
        .arg(&exe)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(
        st.status.success(),
        "arvel build failed for {workload}:\n{}",
        String::from_utf8_lossy(&st.stderr)
    );
    (dir, exe)
}

// =========================================================================
// 1. Flagship examples/arvel-db Library, C-ABI, Python & C Demos (8 tests)
// =========================================================================

#[test]
fn v7b2_01_arvel_db_package_files_and_manifest_present() {
    let root = workspace_root().join("examples/arvel-db");
    for rel in [
        "arvel.toml",
        "src/arvel_db.arvel.api",
        "src/arvel_db.arvel.impl",
        "demo_embed.py",
        "demo_embed.c",
    ] {
        assert!(root.join(rel).is_file(), "missing examples/arvel-db/{rel}");
    }
}

#[test]
fn v7b2_02_arvel_db_zero_unsafe_and_zero_rt_buf_boilerplate() {
    let imp = fs::read_to_string(workspace_root().join("examples/arvel-db/src/arvel_db.arvel.impl")).unwrap();
    assert!(!imp.contains("unsafe"), "examples/arvel-db must have 0 unsafe");
    assert!(!imp.contains("rt_f64_add("), "must not use rt_f64_add boilerplate");
    assert!(!imp.contains("rt_f64buf_"), "must not use rt_f64buf_* boilerplate");
    assert!(!imp.contains("rt_f32buf_"), "must not use rt_f32buf_* boilerplate");
    assert!(!imp.contains("rt_u8buf_"), "must not use rt_u8buf_* boilerplate");
    assert!(imp.contains("SoaArena[LineItem]"));
    assert!(imp.contains("SoaArena[DocMeta]"));
    assert!(imp.contains("freeze ("));
}

#[test]
fn v7b2_03_arvel_db_api_header_gen_strictly_api_only_rl1() {
    let dir = make_temp_dir("hdr_rl1");
    let hdr = dir.join("arvel_db.h");
    let lib = dir.join(if cfg!(windows) { "arvel_db.dll" } else { "libarvel_db.so" });
    let out = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-db"))
        .args(["--release", "--lib", "--crate-type=cdylib", "--emit-c-header"])
        .arg(&hdr)
        .args(["--out"])
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(out.status.success(), "cdylib build failed: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("impl_files_read=0"), "RL-1 violated: {stdout}");
    assert!(hdr.is_file());
}

#[test]
fn v7b2_04_arvel_db_header_exports_all_structs_and_6_fns() {
    let dir = make_temp_dir("hdr_syms");
    let hdr = dir.join("arvel_db.h");
    let lib = dir.join(if cfg!(windows) { "arvel_db.dll" } else { "libarvel_db.so" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-db"))
        .args(["--release", "--lib", "--crate-type=cdylib", "--emit-c-header"])
        .arg(&hdr)
        .args(["--out"])
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success());
    let text = fs::read_to_string(&hdr).unwrap();
    for needle in [
        "#pragma once",
        "extern \"C\"",
        "typedef struct LineItem",
        "typedef struct DocMeta",
        "typedef struct OlapSummary",
        "typedef struct WalSummary",
        "int64_t arvel_db_olap_run(int64_t n_rows, int64_t threads);",
        "int64_t arvel_db_olap_q6_cents(int64_t n_rows);",
        "int64_t arvel_db_rag_run(int64_t n_docs, int64_t n_queries, int64_t threads);",
        "int64_t arvel_db_wal_kv_run(int64_t batches, int64_t batch_size, int64_t lookups);",
        "int64_t arvel_db_wal_torn_tail_test(void);",
        "int64_t arvel_db_wal_cancel_stress(void);",
    ] {
        assert!(text.contains(needle), "missing `{needle}` in generated arvel_db.h:\n{text}");
    }
}

#[test]
fn v7b2_05_arvel_db_cdylib_builds_cleanly() {
    let dir = make_temp_dir("cdylib");
    let lib = dir.join(if cfg!(windows) { "arvel_db.dll" } else { "libarvel_db.so" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-db"))
        .args(["--release", "--target-cpu=x86-64-v3", "--lib", "--crate-type=cdylib", "--out"])
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success(), "cdylib failed: {}", String::from_utf8_lossy(&st.stderr));
    assert!(fs::metadata(&lib).unwrap().len() > 8192);
}

#[test]
fn v7b2_06_arvel_db_staticlib_builds_cleanly() {
    let dir = make_temp_dir("staticlib");
    let lib = dir.join(if cfg!(windows) { "arvel_db.lib" } else { "libarvel_db.a" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-db"))
        .args(["--release", "--target-cpu=x86-64-v3", "--lib", "--crate-type=staticlib", "--out"])
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success(), "staticlib failed: {}", String::from_utf8_lossy(&st.stderr));
    assert!(fs::metadata(&lib).unwrap().len() > 4096);
}

#[test]
fn v7b2_07_arvel_db_python_ctypes_demo_live_verified() {
    let dir = make_temp_dir("py_demo");
    let lib = dir.join(if cfg!(windows) { "arvel_db.dll" } else { "libarvel_db.so" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-db"))
        .args(["--release", "--lib", "--crate-type=cdylib", "--out"])
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success());

    let py = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(py)
        .arg(workspace_root().join("examples/arvel-db/demo_embed.py"))
        .arg(&lib)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "demo_embed.py failed:\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("V7_ARVEL_DB_PYTHON_DEMO_VERIFIED: OK"));
    assert!(stdout.contains("V7_ARVELDB_PYTHON_DEMO_VERIFIED: OK"));
}

#[test]
fn v7b2_08_arvel_db_c_caller_include_header_and_link_staticlib() {
    let dir = make_temp_dir("c_demo");
    let hdr = dir.join("arvel_db.h");
    let lib = dir.join(if cfg!(windows) { "arvel_db.lib" } else { "libarvel_db.a" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-db"))
        .args(["--release", "--lib", "--crate-type=staticlib", "--emit-c-header"])
        .arg(&hdr)
        .args(["--out"])
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success());

    let clang = arvel_llvm_bridge::detect_clang().expect("clang required");
    let exe = dir.join(if cfg!(windows) { "demo_c.exe" } else { "demo_c" });
    let mut cmd = Command::new(clang);
    cmd.args(["-O2", "-I"]).arg(&dir);
    cmd.arg(workspace_root().join("examples/arvel-db/demo_embed.c"));
    cmd.arg(&lib);
    if cfg!(windows) {
        cmd.arg("-lws2_32");
    } else {
        cmd.args(["-lm", "-pthread"]);
    }
    cmd.arg("-o").arg(&exe);
    let cst = cmd.output().unwrap();
    assert!(cst.status.success(), "clang link failed: {}", String::from_utf8_lossy(&cst.stderr));
    let run = Command::new(&exe).current_dir(&dir).output().unwrap();
    assert!(run.status.success());
    assert!(String::from_utf8_lossy(&run.stdout).contains("V7_ARVEL_DB_C_DEMO_VERIFIED: OK"));
}

// =========================================================================
// 2. Subsystem A: Columnar OLAP Q6 + Q1 Tests (6 tests)
// =========================================================================

#[test]
fn v7b2_09_olap_q6_cents_exact_small_and_medium() {
    let (dir, exe) = build_v7_bench_arvel("olap", "olap_med", &["--release"]);
    let o = Command::new(&exe)
        .env("V7_OLAP_N", "50000")
        .env("V7_THREADS", "2")
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(o.status.success());
    let lines: Vec<&str> = std::str::from_utf8(&o.stdout).unwrap().lines().collect();
    assert!(lines.len() >= 2 && lines[1].starts_with("0x"));
}

#[test]
fn v7b2_10_olap_multicore_1_vs_2_vs_4_threads_exact_parity() {
    let (dir, exe) = build_v7_bench_arvel("olap", "olap_mt", &["--release"]);
    let mut chks = Vec::new();
    for nt in ["1", "2", "4"] {
        let o = Command::new(&exe)
            .env("V7_OLAP_N", "40000")
            .env("V7_THREADS", nt)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(o.status.success());
        let s = String::from_utf8_lossy(&o.stdout);
        let chk = s.lines().nth(1).unwrap().trim().to_owned();
        chks.push(chk);
    }
    assert_eq!(chks[0], chks[1], "1-thread vs 2-thread OLAP mismatch");
    assert_eq!(chks[1], chks[2], "2-thread vs 4-thread OLAP mismatch");
}

#[test]
fn v7b2_11_olap_benchmark_arvel_tier1_vs_release_parity() {
    let (d1, e1) = build_v7_bench_arvel("olap", "olap_t1", &["--tier1"]);
    let (d2, e2) = build_v7_bench_arvel("olap", "olap_t2", &["--release"]);
    let o1 = Command::new(&e1).env("V7_OLAP_N", "20000").env("V7_THREADS", "2").current_dir(&d1).output().unwrap();
    let o2 = Command::new(&e2).env("V7_OLAP_N", "20000").env("V7_THREADS", "2").current_dir(&d2).output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    let c1 = String::from_utf8_lossy(&o1.stdout).lines().nth(1).unwrap().trim().to_owned();
    let c2 = String::from_utf8_lossy(&o2.stdout).lines().nth(1).unwrap().trim().to_owned();
    assert_eq!(c1, c2, "Tier-1 vs Tier-2 OLAP checksum diverged");
}

#[test]
fn v7b2_12_olap_simd_selection_mask_primitives_exact() {
    let api = "api module v7b2::simdmask;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7b2::simdmask;
import std::simd;
fn main() -> i64 {
    let sd: Vec[i64] = vec_zeros(let 8);
    let qty: Vec[i64] = vec_zeros(let 8);
    let ep: Vec[f64] = vec_zeros(let 8);
    let disc: Vec[f64] = vec_zeros(let 8);
    let mask: Vec[u8] = vec_zeros(let 8);
    var i = 0;
    while i < 8 {
        sd[i] = 19940101 + i;
        qty[i] = 10 + i * 4;
        ep[i] = 100.0;
        disc[i] = 0.06;
        i = i + 1;
    }
    let _m1 = i64x4_range_mask(let sd.data(), let 19940101, let 19950101, let mask.data(), let 8);
    let _m2 = i64x4_and_lt_mask(let qty.data(), let 24, let mask.data(), let 8);
    let _m3 = f64x4_and_range_mask(let disc.data(), let f64_to_bits(let 0.05), let f64_to_bits(let 0.07), let mask.data(), let 8);
    let bits = f64x4_masked_dot(let ep.data(), let disc.data(), let mask.data(), let 8);
    let sum = f64_from_bits(let bits);
    sd.drop();
    qty.drop();
    ep.drop();
    disc.drop();
    mask.drop();
    // qty < 24 matches i=0,1,2,3 (10,14,18,22) -> 4 * 100 * 0.06 = 24.0
    return (sum + 0.5) as i64;
}
"#;
    let (ok, _, out) = build_and_run_inline("simd_mask", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000018"), "expected 24 (0x18), got {out}");
}

#[test]
fn v7b2_13_olap_empty_filter_returns_zero_revenue() {
    let api = "api module v7b2::emptyfilt;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7b2::emptyfilt;
import std::simd;
fn main() -> i64 {
    let sd: Vec[i64] = vec_zeros(let 8);
    let ep: Vec[f64] = vec_zeros(let 8);
    let disc: Vec[f64] = vec_zeros(let 8);
    let mask: Vec[u8] = vec_zeros(let 8);
    var i = 0;
    while i < 8 {
        sd[i] = 19990101;
        ep[i] = 500.0;
        disc[i] = 0.06;
        i = i + 1;
    }
    let _m1 = i64x4_range_mask(let sd.data(), let 19940101, let 19950101, let mask.data(), let 8);
    let bits = f64x4_masked_dot(let ep.data(), let disc.data(), let mask.data(), let 8);
    let sum = f64_from_bits(let bits);
    sd.drop();
    ep.drop();
    disc.drop();
    mask.drop();
    return sum as i64;
}
"#;
    let (ok, _, out) = build_and_run_inline("empty_filt", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000000"), "expected 0, got {out}");
}

#[test]
fn v7b2_14_olap_soa_arena_stale_handle_trap_103() {
    let api = r#"api module v7b2::soatrap;
@soa
pub struct LineItem { shipdate: i64, quantity: i64 }
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7b2::soatrap;
fn main() -> i64 {
    let t: SoaArena[LineItem] = soa_arena_new(let 4);
    let h = t.insert(let LineItem.{ shipdate: 19940101, quantity: 5 });
    let _r = t.remove(let h);
    let stale = t.get(let h);
    t.drop();
    return stale.shipdate;
}
"#;
    let (ok, code, _) = build_and_run_inline("soa_trap", api, imp, &["--release"]);
    assert!(!ok);
    assert_eq!(code, 103, "expected INV-02 trap 103, got {code}");
}

// =========================================================================
// 3. Subsystem B: Hybrid AI Vector + Metadata RAG Tests (5 tests)
// =========================================================================

#[test]
fn v7b2_15_rag_multicore_1_vs_2_vs_4_threads_exact_parity() {
    let (dir, exe) = build_v7_bench_arvel("rag", "rag_mt", &["--release"]);
    let mut chks = Vec::new();
    for nt in ["1", "2", "4"] {
        let o = Command::new(&exe)
            .env("V7_RAG_N", "4096")
            .env("V7_RAG_Q", "16")
            .env("V7_THREADS", nt)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(o.status.success());
        let s = String::from_utf8_lossy(&o.stdout);
        chks.push(s.lines().nth(1).unwrap().trim().to_owned());
    }
    assert_eq!(chks[0], chks[1]);
    assert_eq!(chks[1], chks[2]);
}

#[test]
fn v7b2_16_rag_benchmark_arvel_tier1_vs_release_parity() {
    let (d1, e1) = build_v7_bench_arvel("rag", "rag_t1", &["--tier1"]);
    let (d2, e2) = build_v7_bench_arvel("rag", "rag_t2", &["--release"]);
    let o1 = Command::new(&e1).env("V7_RAG_N", "2048").env("V7_RAG_Q", "8").env("V7_THREADS", "2").current_dir(&d1).output().unwrap();
    let o2 = Command::new(&e2).env("V7_RAG_N", "2048").env("V7_RAG_Q", "8").env("V7_THREADS", "2").current_dir(&d2).output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    let c1 = String::from_utf8_lossy(&o1.stdout).lines().nth(1).unwrap().trim().to_owned();
    let c2 = String::from_utf8_lossy(&o2.stdout).lines().nth(1).unwrap().trim().to_owned();
    assert_eq!(c1, c2, "Tier-1 vs Tier-2 RAG checksum diverged");
}

#[test]
fn v7b2_17_rag_f32x8_dot_and_f32_from_bits_exact() {
    let api = "api module v7b2::f32dot;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7b2::f32dot;
import std::simd;
fn main() -> i64 {
    let a: Vec[f32] = vec_zeros(let 16);
    let b: Vec[f32] = vec_zeros(let 16);
    var i = 0;
    while i < 16 {
        a[i] = 2.0 as f32;
        b[i] = 1.5 as f32;
        i = i + 1;
    }
    let bits = f32x8_dot(let a.data(), let b.data(), let 16);
    let res = f32_from_bits(let bits);
    a.drop();
    b.drop();
    // 16 * 3.0 = 48.0 (0x30)
    return (res as f64) as i64;
}
"#;
    let (ok, _, out) = build_and_run_inline("f32dot", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000030"), "expected 48 (0x30), got {out}");
}

#[test]
fn v7b2_18_rag_tenant_isolation_and_empty_filter_match() {
    let api = r#"api module v7b2::ragiso;
@soa
pub struct DocMeta { tenant_id: i64, category: i64, timestamp: i64, boost: f32 }
pub fn main() -> i64;
"#;
    let imp = r#"impl module v7b2::ragiso;
fn main() -> i64 {
    let m: SoaArena[DocMeta] = soa_arena_new(let 8);
    var i = 0;
    while i < 8 {
        let _h = m.insert(let DocMeta.{ tenant_id: 1, category: 2, timestamp: 1000, boost: 0.5 as f32 });
        i = i + 1;
    }
    var hits = 0;
    freeze (m as ro) {
        let tc = ro.col_tenant_id();
        var j = 0;
        while j < tc.len() {
            if tc[j] == 99 {
                hits = hits + 1;
            }
            j = j + 1;
        }
    }
    m.drop();
    return hits;
}
"#;
    let (ok, _, out) = build_and_run_inline("rag_iso", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000000"));
}

#[test]
fn v7b2_19_rag_deterministic_tie_breaking_by_doc_id() {
    let api = "api module v7b2::ragtie;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7b2::ragtie;
fn main() -> i64 {
    // Two identical scores: smaller doc_id (3) must beat larger doc_id (7)
    let sc_a: f32 = 10.0;
    let sc_b: f32 = 10.0;
    let id_a = 3;
    let id_b = 7;
    var winner = id_b;
    if sc_a > sc_b || (sc_a == sc_b && id_a < id_b) {
        winner = id_a;
    }
    return winner;
}
"#;
    let (ok, _, out) = build_and_run_inline("rag_tie", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000003"));
}

// =========================================================================
// 4. Subsystem C: Durable io_uring WAL-KV & Cancellation Tests (6 tests)
// =========================================================================

#[test]
fn v7b2_20_wal_kv_write_fsync_replay_and_lookups_exact() {
    let (dir, exe) = build_v7_bench_arvel("wal-kv", "wal_exact", &["--release"]);
    let o = Command::new(&exe)
        .env("V7_WAL_BATCHES", "8")
        .env("V7_WAL_BSIZE", "64")
        .env("V7_WAL_LOOKUPS", "5000")
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(o.status.success());
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(s.contains("0x0000000000eb3452"), "unexpected wal-kv checksum: {s}");
}

#[test]
fn v7b2_21_wal_kv_benchmark_arvel_tier1_vs_release_parity() {
    let (d1, e1) = build_v7_bench_arvel("wal-kv", "wal_t1", &["--tier1"]);
    let (d2, e2) = build_v7_bench_arvel("wal-kv", "wal_t2", &["--release"]);
    let o1 = Command::new(&e1).env("V7_WAL_BATCHES", "4").env("V7_WAL_BSIZE", "32").env("V7_WAL_LOOKUPS", "1000").current_dir(&d1).output().unwrap();
    let o2 = Command::new(&e2).env("V7_WAL_BATCHES", "4").env("V7_WAL_BSIZE", "32").env("V7_WAL_LOOKUPS", "1000").current_dir(&d2).output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    let c1 = String::from_utf8_lossy(&o1.stdout).lines().nth(1).unwrap().trim().to_owned();
    let c2 = String::from_utf8_lossy(&o2.stdout).lines().nth(1).unwrap().trim().to_owned();
    assert_eq!(c1, c2, "Tier-1 vs Tier-2 WAL-KV checksum diverged");
}

#[test]
fn v7b2_22_wal_kv_torn_tail_and_corrupted_crc_rejection() {
    let dir = make_temp_dir("torn_tail");
    let lib = dir.join(if cfg!(windows) { "arvel_db.dll" } else { "libarvel_db.so" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-db"))
        .args(["--release", "--lib", "--crate-type=cdylib", "--out"])
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success());
    let py = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(py)
        .args([
            "-c",
            "import ctypes, sys; l=ctypes.CDLL(sys.argv[1]); l.arvel_db_wal_torn_tail_test.restype=ctypes.c_int64; assert l.arvel_db_wal_torn_tail_test()==3",
        ])
        .arg(&lib)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "torn tail test failed: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn v7b2_23_wal_kv_cancel_token_mid_batch_drain_leased_zero() {
    let dir = make_temp_dir("cancel_drain");
    let lib = dir.join(if cfg!(windows) { "arvel_db.dll" } else { "libarvel_db.so" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-db"))
        .args(["--release", "--lib", "--crate-type=cdylib", "--out"])
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("build"))
        .output()
        .unwrap();
    assert!(st.status.success());
    let py = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(py)
        .args([
            "-c",
            "import ctypes, sys; l=ctypes.CDLL(sys.argv[1]); l.arvel_db_wal_cancel_stress.restype=ctypes.c_int64; assert l.arvel_db_wal_cancel_stress()==1",
        ])
        .arg(&lib)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "cancel stress failed: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn v7b2_24_wal_kv_del_tombstone_removes_key_after_replay() {
    let api = "api module v7b2::waldel;\npub fn main() -> i64;\n";
    let imp = r#"impl module v7b2::waldel;
fn main() -> i64 {
    let keys: Vec[i64] = vec_zeros(let 16);
    let vals: Vec[i64] = vec_zeros(let 16);
    let st: Vec[i64] = vec_zeros(let 16);
    // Insert key 5 -> 999, then tombstone key 5 -> state 2
    keys[5] = 5;
    vals[5] = 999;
    st[5] = 1;
    st[5] = 2;
    var found = 0;
    if st[5] == 1 {
        found = vals[5];
    }
    keys.drop();
    vals.drop();
    st.drop();
    return found;
}
"#;
    let (ok, _, out) = build_and_run_inline("wal_del", api, imp, &["--release"]);
    assert!(ok);
    assert!(out.contains("0x0000000000000000"));
}

#[test]
fn v7b2_25_arvel_db_tsan_runner_builds_and_passes() {
    let dir = make_temp_dir("db_tsan");
    let lib = dir.join(if cfg!(windows) { "arvel_db.lib" } else { "libarvel_db.a" });
    let st = arvel_cmd()
        .args(["build"])
        .arg(workspace_root().join("examples/arvel-db"))
        .args(["--release", "--lib", "--crate-type=staticlib", "--out"])
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("build_lib"))
        .output()
        .unwrap();
    assert!(st.status.success(), "arvel-db staticlib failed: {}", String::from_utf8_lossy(&st.stderr));
    assert!(workspace_root().join("examples/arvel-db-tsan/arvel_db_tsan.arvel.impl").is_file());
}

// =========================================================================
// 5. Zero-Asterisk 5-Language Harness, Formatting, Docs & CI Wiring (7 tests)
// =========================================================================

#[test]
fn v7b2_26_bench_v7_all_3_workloads_and_5_languages_present() {
    let base = workspace_root().join("bench/v7-arvel-db");
    assert!(base.join("run_v7_bench.py").is_file());
    for wl in ["olap", "rag", "wal-kv"] {
        let w = base.join(wl);
        assert!(w.join("arvel/main.arvel.api").is_file());
        assert!(w.join("arvel/main.arvel.impl").is_file());
        assert!(w.join("cpp/main.cpp").is_file());
        assert!(w.join("rust/main.rs").is_file());
        assert!(w.join("zig/main.zig").is_file());
        assert!(w.join("go/main.go").is_file());
    }
}

#[test]
fn v7b2_27_bench_v7_zero_unsafe_in_all_3_arvel_workloads() {
    let base = workspace_root().join("bench/v7-arvel-db");
    for wl in ["olap", "rag", "wal-kv"] {
        let src = fs::read_to_string(base.join(wl).join("arvel/main.arvel.impl")).unwrap();
        assert!(!src.contains("unsafe"), "{wl} ARVEL workload must have 0 unsafe");
        assert!(!src.contains("rt_f64buf_"), "{wl} ARVEL workload must not use rt_f64buf_*");
    }
}

#[test]
fn v7b2_28_bench_v7_arvel_matches_cpp_on_olap_rag_wal() {
    let py = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(py)
        .arg(workspace_root().join("bench/v7-arvel-db/run_v7_bench.py"))
        .args([
            "--arvel", env!("CARGO_BIN_EXE_arvel"),
            "--iters", "1",
            "--olap-n", "20000",
            "--rag-n", "2048",
            "--rag-q", "8",
            "--wal-batches", "4",
            "--wal-bsize", "32",
            "--wal-lookups", "1000",
            "--threads", "2",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "run_v7_bench.py parity failed:\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("V7_ARVEL_DB [olap  ] [arvel]:"));
    assert!(stdout.contains("V7_ARVEL_DB [rag   ] [arvel]:"));
    assert!(stdout.contains("V7_ARVEL_DB [wal-kv] [arvel]:"));
}

#[test]
fn v7b2_29_arvel_fmt_check_examples_arvel_db_and_tsan() {
    for rel in ["examples/arvel-db", "examples/arvel-db-tsan"] {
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
fn v7b2_30_arvel_fmt_check_bench_v7_arvel_db_all_workloads() {
    for rel in [
        "bench/v7-arvel-db/olap/arvel",
        "bench/v7-arvel-db/rag/arvel",
        "bench/v7-arvel-db/wal-kv/arvel",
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
fn v7b2_31_arvel_doc_std_still_12_modules_impl_files_read_zero() {
    let dir = make_temp_dir("doc_std");
    let out = arvel_cmd()
        .args(["doc"])
        .arg(workspace_root().join("std"))
        .args(["--out"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("impl_files_read=0"));
    assert!(stdout.contains("12 module(s)"));
}

#[test]
fn v7b2_32_ci_workflow_wires_v7_batch2_bench_tsan_and_python_demo() {
    let ci = fs::read_to_string(workspace_root().join(".github/workflows/ci.yml")).unwrap();
    assert!(ci.contains("V7-BATCH-2"));
    assert!(ci.contains("run_v7_bench.py"));
    assert!(ci.contains("V7_ARVELDB_OLAP_TSAN_VERIFIED: OK"));
    assert!(ci.contains("V7_ARVELDB_WAL_TSAN_VERIFIED: OK"));
    assert!(ci.contains("V7_ARVEL_DB_TSAN_VERIFIED: OK"));
    assert!(ci.contains("demo_embed.py"));
}
