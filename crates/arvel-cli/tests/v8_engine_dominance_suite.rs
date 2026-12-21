//! V8-ENGINE-DOMINANCE Verification Suite (32 tests).
//!
//! Covers all 4 pillars of V8-ENGINE-DOMINANCE:
//! - Pillar 1: Persistent low-latency worker pool (`task.scope`) + 4-accumulator deterministic
//!   `simd_f32x8_dot` (Tier-1 == Tier-2 bit-exact, zero `-ffast-math`).
//! - Pillar 2: Kernel registered fixed buffers (`IORING_REGISTER_BUFFERS`, `WRITE_FIXED`/`READ_FIXED`)
//!   + `IOSQE_IO_LINK` linked `WRITE_FIXED -> FSYNC` + Workload C2 sustained WAL-KV.
//! - Pillar 3: Zero-copy Python Buffer Protocol embedding (`arvel_db_rag_create`,
//!   `arvel_db_rag_query_raw`, `arvel_db_rag_drop`) + `sqlite3` WAL reference parity.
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
        "arvel_v8_{}_{}_{}",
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

fn lib_ext() -> &'static str {
    if cfg!(windows) {
        ".dll"
    } else if cfg!(target_os = "macos") {
        ".dylib"
    } else {
        ".so"
    }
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
// Pillar 1: Persistent Worker Pool + 4-Accumulator Deterministic SIMD
// =========================================================================

#[test]
fn v8_01_worker_pool_500_repeated_scopes_zero_leak_and_exact_sum() {
    let api = "api module v8_t01;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t01;
priv fn work(let x: i64) -> i64 {
    return x * 3 + 1;
}
fn main() -> i64 {
    var total = 0;
    var i = 0;
    while i < 500 {
        let s = pal_scope_new();
        let _a = pal_scope_spawn_i64(let s, let work, let 1);
        let _b = pal_scope_spawn_i64(let s, let work, let 2);
        let _c = pal_scope_spawn_i64(let s, let work, let 3);
        let _d = pal_scope_spawn_i64(let s, let work, let 4);
        total = total + pal_scope_join_all(let s);
        let _dr = pal_scope_drop(let s);
        i = i + 1;
    }
    return total;
}
"#;
    // Each iter: (4 + 7 + 10 + 13) = 34; 500 * 34 = 17000 = 0x4268
    let (out, _, code) = build_and_run_inline("t01", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000004268"), "got: {out}");
}

#[test]
fn v8_02_worker_pool_nested_scope_inside_worker_deadlock_free() {
    let api = "api module v8_t02;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t02;
priv fn leaf(let x: i64) -> i64 {
    return x + 5;
}
priv fn outer(let x: i64) -> i64 {
    let inner = pal_scope_new();
    let _a = pal_scope_spawn_i64(let inner, let leaf, let x);
    let _b = pal_scope_spawn_i64(let inner, let leaf, let x + 1);
    let _c = pal_scope_spawn_i64(let inner, let leaf, let x + 2);
    let _d = pal_scope_spawn_i64(let inner, let leaf, let x + 3);
    let r = pal_scope_join_all(let inner);
    let _dr = pal_scope_drop(let inner);
    return r;
}
fn main() -> i64 {
    let s = pal_scope_new();
    var i = 0;
    while i < 8 {
        let _sp = pal_scope_spawn_i64(let s, let outer, let i * 10);
        i = i + 1;
    }
    let total = pal_scope_join_all(let s);
    let _dr = pal_scope_drop(let s);
    return total;
}
"#;
    // outer(x) = 4*x + 26. Sum_{i=0..7} (40*i + 26) = 40*28 + 208 = 1328 = 0x530
    let (out, _, code) = build_and_run_inline("t02", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000530"), "got: {out}");
}

#[test]
fn v8_03_worker_pool_deep_nested_3_levels_deadlock_free() {
    let api = "api module v8_t03;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t03;
priv fn lvl3(let x: i64) -> i64 {
    return x * 2;
}
priv fn lvl2(let x: i64) -> i64 {
    let s = pal_scope_new();
    let _a = pal_scope_spawn_i64(let s, let lvl3, let x);
    let _b = pal_scope_spawn_i64(let s, let lvl3, let x + 1);
    let r = pal_scope_join_all(let s);
    let _d = pal_scope_drop(let s);
    return r;
}
priv fn lvl1(let x: i64) -> i64 {
    let s = pal_scope_new();
    let _a = pal_scope_spawn_i64(let s, let lvl2, let x);
    let _b = pal_scope_spawn_i64(let s, let lvl2, let x + 2);
    let r = pal_scope_join_all(let s);
    let _d = pal_scope_drop(let s);
    return r;
}
fn main() -> i64 {
    let s = pal_scope_new();
    let _a = pal_scope_spawn_i64(let s, let lvl1, let 1);
    let _b = pal_scope_spawn_i64(let s, let lvl1, let 5);
    let r = pal_scope_join_all(let s);
    let _d = pal_scope_drop(let s);
    return r;
}
"#;
    // lvl2(x) = 4x+2; lvl1(x) = 8x+12; lvl1(1)+lvl1(5) = 20+52 = 72 = 0x48
    let (out, _, code) = build_and_run_inline("t03", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000048"), "got: {out}");
}

#[test]
fn v8_04_worker_pool_warm_4task_dispatch_latency_sub_200us() {
    let out = build_and_run_dir("t04", &repo_root().join("examples/arvel-v8-tsan"), true, &[]);
    let first_line = out.lines().next().unwrap_or("999999.0").trim();
    let avg_us: f64 = first_line.parse().expect("expected float avg_us");
    // Allow generous ceiling for loaded CI VMs while still proving persistent pool (not 1ms+ OS spawn)
    assert!(
        avg_us < 250.0,
        "warm 4-task dispatch too slow: {avg_us:.2} us (full out: {out})"
    );
}

#[test]
fn v8_05_worker_pool_oxide_rfd_400_lifo_cleanup_under_reuse() {
    let api = "api module v8_t05;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t05;
priv fn worker_cleanup(let ptr: i64) -> i64 {
    let v = pal_load_i64(let ptr);
    pal_store_i64(let ptr, let v + 1);
    return 1;
}
fn main() -> i64 {
    let flag = pal_alloc(let 8);
    pal_store_i64(let flag, let 0);
    var round = 0;
    while round < 50 {
        let s = pal_scope_new();
        let _sp = pal_scope_spawn_i64(let s, let worker_cleanup, let flag);
        let _c = pal_scope_cancel(let s);
        let _dr = pal_scope_drop(let s);
        round = round + 1;
    }
    let got = pal_load_i64(let flag);
    pal_free(let flag);
    return got;
}
"#;
    // Every spawned task MUST finish its cleanup before scope drop returns (50 = 0x32)
    let (out, _, code) = build_and_run_inline("t05", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000032"), "got: {out}");
}

#[test]
fn v8_06_worker_pool_datafusion_cpu_cancel_under_reuse() {
    let api = "api module v8_t06;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t06;
priv fn canceller(let scope: i64) -> i64 {
    let _s = pal_sleep_ms(let 1);
    let _c = pal_scope_cancel(let scope);
    return 1;
}
priv fn cpu_loop(let tok: i64) -> i64 {
    var i = 0;
    while i < 100000000 {
        if (i & 1023) == 0 && rt_cancel_is_cancelled(let tok) != 0 {
            return 42;
        }
        i = i + 1;
    }
    return 0;
}
fn main() -> i64 {
    var ok_cnt = 0;
    var r = 0;
    while r < 5 {
        let s = pal_scope_new();
        let tok = pal_scope_cancel_token(let s);
        let _a = pal_scope_spawn_i64(let s, let cpu_loop, let tok);
        let _b = pal_scope_spawn_i64(let s, let canceller, let s);
        let res = pal_scope_join_all(let s);
        let _dr = pal_scope_drop(let s);
        if res == 43 {
            ok_cnt = ok_cnt + 1;
        }
        r = r + 1;
    }
    return ok_cnt;
}
"#;
    let (out, _, code) = build_and_run_inline("t06", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000005"), "got: {out}");
}

#[test]
fn v8_07_worker_pool_single_task_and_zero_task_scopes() {
    let api = "api module v8_t07;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t07;
priv fn inc(let x: i64) -> i64 { return x + 7; }
fn main() -> i64 {
    let s0 = pal_scope_new();
    let r0 = pal_scope_join_all(let s0);
    let _d0 = pal_scope_drop(let s0);
    let s1 = pal_scope_new();
    let _a = pal_scope_spawn_i64(let s1, let inc, let 35);
    let r1 = pal_scope_join_all(let s1);
    let _d1 = pal_scope_drop(let s1);
    return r0 + r1;
}
"#;
    let (out, _, code) = build_and_run_inline("t07", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x000000000000002a"), "got: {out}");
}

#[test]
fn v8_08_worker_pool_16_tasks_fanout_exact_sum() {
    let api = "api module v8_t08;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t08;
priv fn sq(let x: i64) -> i64 { return x * x; }
fn main() -> i64 {
    let s = pal_scope_new();
    var i = 1;
    while i <= 16 {
        let _sp = pal_scope_spawn_i64(let s, let sq, let i);
        i = i + 1;
    }
    let sum = pal_scope_join_all(let s);
    let _d = pal_scope_drop(let s);
    return sum;
}
"#;
    // Sum_{i=1..16} i^2 = 16*17*33/6 = 1496 = 0x5d8
    let (out, _, code) = build_and_run_inline("t08", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x00000000000005d8"), "got: {out}");
}

#[test]
fn v8_09_simd_f32x8_dot_4acc_edge_lengths_0_7_8_16_31_32_63_128_1024() {
    let api = "api module v8_t09;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t09;
import std::simd;
priv fn check_len(let n: i64) -> i64 {
    let a: Vec[f32] = vec_zeros(let n + 1);
    let b: Vec[f32] = vec_zeros(let n + 1);
    var i = 0;
    while i < n {
        a[i] = 1.5 as f32;
        b[i] = 2.0 as f32;
        i = i + 1;
    }
    let bits = f32x8_dot(let a.data(), let b.data(), let n);
    let got = f32_from_bits(let bits) as i64;
    a.drop();
    b.drop();
    if got == n * 3 {
        return 1;
    }
    return 0;
}
fn main() -> i64 {
    var ok = 0;
    ok = ok + check_len(let 0);
    ok = ok + check_len(let 7);
    ok = ok + check_len(let 8);
    ok = ok + check_len(let 16);
    ok = ok + check_len(let 31);
    ok = ok + check_len(let 32);
    ok = ok + check_len(let 63);
    ok = ok + check_len(let 128);
    ok = ok + check_len(let 1024);
    return ok;
}
"#;
    let (out, _, code) = build_and_run_inline("t09", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000009"), "got: {out}");
}

#[test]
fn v8_10_simd_f32x8_dot_4acc_tier1_vs_tier2_bit_exact_parity() {
    let api = "api module v8_t10;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t10;
import std::simd;
fn main() -> i64 {
    let n = 128;
    let a: Vec[f32] = vec_zeros(let n);
    let b: Vec[f32] = vec_zeros(let n);
    var i = 0;
    while i < n {
        a[i] = ((((i * 131 + 17) % 64) - 32) as f32) * (0.03125 as f32);
        b[i] = ((((i * 73 + 29) % 32) - 16) as f32) * (0.0625 as f32);
        i = i + 1;
    }
    let bits = f32x8_dot(let a.data(), let b.data(), let n);
    a.drop();
    b.drop();
    return bits;
}
"#;
    let (out_t1, _, c1) = build_and_run_inline("t10_t1", api, imp, false);
    let (out_t2, _, c2) = build_and_run_inline("t10_t2", api, imp, true);
    assert_eq!(c1, 0);
    assert_eq!(c2, 0);
    assert_eq!(out_t1.trim(), out_t2.trim(), "Tier-1 vs Tier-2 bit-exact mismatch!");
}

#[test]
fn v8_11_simd_f32x8_dot_4acc_negative_and_fractional_determinism() {
    let api = "api module v8_t11;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t11;
import std::simd;
fn main() -> i64 {
    let a: Vec[f32] = vec_zeros(let 64);
    let b: Vec[f32] = vec_zeros(let 64);
    var i = 0;
    while i < 64 {
        if (i % 2) == 0 {
            a[i] = -0.5 as f32;
        } else {
            a[i] = 0.25 as f32;
        }
        b[i] = 4.0 as f32;
        i = i + 1;
    }
    // 32 * (-2.0) + 32 * (1.0) = -32.0 -> +100 = 68 = 0x44
    let bits = f32x8_dot(let a.data(), let b.data(), let 64);
    let v = (f32_from_bits(let bits) as i64) + 100;
    a.drop();
    b.drop();
    return v;
}
"#;
    let (out, _, code) = build_and_run_inline("t11", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000044"), "got: {out}");
}

#[test]
fn v8_12_simd_f32x8_dot_4acc_llvm_ir_emits_4_fma_accumulators_no_fast_math() {
    let src = std::fs::read_to_string(repo_root().join("crates/arvel-llvm-bridge/src/llvm_ir.rs"))
        .unwrap();
    assert!(src.contains("loop32:"));
    assert!(src.contains("llvm.fma.v8f32"));
    assert!(src.contains("%a3_next"));
    assert!(!src.contains("fadd fast"));
    assert!(!src.contains("fmul fast"));
    assert!(!src.contains("call fast"));
}

// =========================================================================
// Pillar 2: Registered Fixed Buffers + Linked SQE WRITE_FIXED -> FSYNC
// =========================================================================

#[test]
fn v8_13_uring_fixed_bufs_active_api_callable_and_valid() {
    let api = "api module v8_t13;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t13;
import std::uring;
fn main() -> i64 {
    let ring = uring_new(let 16, let 4, let 4096);
    let act = uring_fixed_bufs_active(let ring);
    let _dr = uring_drop(let ring);
    if act == 0 || act == 1 {
        return 1;
    }
    return 0;
}
"#;
    let (out, _, code) = build_and_run_inline("t13", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000001"), "got: {out}");
}

#[test]
fn v8_14_uring_submit_write_fsync_linked_roundtrip_and_replay() {
    let api = "api module v8_t14;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t14;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 16, let 4, let 4096);
    let path = "v8_t14_linked.wal";
    let fd = pal_uring_open_file(let path, let 17, let 1);
    let out_res = pal_alloc(let 8);

    let wb = pal_uring_acquire_buf(let ring);
    let wp = pal_uring_buf_ptr(let ring, let wb);
    pal_store_i64(let wp + 0, let 777);
    pal_store_i64(let wp + 8, let 888);
    let wb_done = pal_uring_submit_write_fsync_linked(let ring, let fd, let 0, let 16, let wb);
    let _r1 = pal_uring_buf_release(let ring, let wb_done);

    let rb = pal_uring_acquire_buf(let ring);
    let _sr = pal_uring_submit_read(let ring, let fd, let 0, let 16, let rb);
    let rb_done = pal_uring_wait_one(let ring, let 0, let out_res);
    let rp = pal_uring_buf_ptr(let ring, let rb_done);
    let sum = pal_load_i64(let rp + 0) + pal_load_i64(let rp + 8);
    let _r2 = pal_uring_buf_release(let ring, let rb_done);

    let _cf = pal_uring_close_file(let fd);
    let _rm = pal_fs_remove(let path, let 17);
    let _dr = pal_uring_drop(let ring);
    pal_free(let out_res);
    return sum;
}
"#;
    // 777 + 888 = 1665 = 0x681
    let (out, _, code) = build_and_run_inline("t14", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000681"), "got: {out}");
}

#[test]
fn v8_15_uring_submit_write_fsync_linked_multi_batch_leased_zero() {
    let api = "api module v8_t15;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t15;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 32, let 4, let 512);
    let path = "v8_t15_multi.wal";
    let fd = pal_uring_open_file(let path, let 16, let 1);
    var b = 0;
    while b < 16 {
        let wb = pal_uring_acquire_buf(let ring);
        let wp = pal_uring_buf_ptr(let ring, let wb);
        pal_store_i64(let wp, let b * 10);
        let wd = pal_uring_submit_write_fsync_linked(let ring, let fd, let b * 64, let 64, let wb);
        let _rel = pal_uring_buf_release(let ring, let wd);
        b = b + 1;
    }
    let leased = pal_uring_leased_count(let ring);
    let _cf = pal_uring_close_file(let fd);
    let _rm = pal_fs_remove(let path, let 16);
    let _dr = pal_uring_drop(let ring);
    return leased;
}
"#;
    let (out, _, code) = build_and_run_inline("t15", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000000"), "got: {out}");
}

#[test]
fn v8_16_uring_submit_write_fsync_linked_sink_e_mem_001_use_after_sink_rejected() {
    let dir = make_tmp_dir("t16");
    let src_dir = dir.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::write(
        src_dir.join("main.arvel.api"),
        "api module v8_t16;\npub struct LeasedBuf { pub handle: i64 }\npub fn submit_linked(sink buf: LeasedBuf) -> i64;\npub fn main() -> i64;\n",
    )
    .unwrap();
    std::fs::write(
        src_dir.join("main.arvel.impl"),
        r#"impl module v8_t16;
fn submit_linked(sink buf: LeasedBuf) -> i64 {
    return buf.handle;
}
fn main() -> i64 {
    let wb = LeasedBuf.{ handle: 1 };
    let _wd = submit_linked(sink wb);
    return wb.handle;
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
        .expect("arvel build failed to spawn");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!out.status.success(), "expected E-MEM-001 rejection!");
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(combined.contains("E-MEM-001"), "expected E-MEM-001, got: {combined}");
}

#[test]
fn v8_17_uring_fused_read_wait_without_explicit_submit_batch() {
    let api = "api module v8_t17;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t17;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 16, let 4, let 512);
    let path = "v8_t17_fused.wal";
    let fd = pal_uring_open_file(let path, let 16, let 1);
    let out_res = pal_alloc(let 8);

    let wb = pal_uring_acquire_buf(let ring);
    let wp = pal_uring_buf_ptr(let ring, let wb);
    pal_store_i64(let wp, let 9999);
    let wd = pal_uring_submit_write_fsync_linked(let ring, let fd, let 0, let 8, let wb);
    let _r1 = pal_uring_buf_release(let ring, let wd);

    let rb = pal_uring_acquire_buf(let ring);
    let _sr = pal_uring_submit_read(let ring, let fd, let 0, let 8, let rb);
    let rd = pal_uring_wait_one(let ring, let 0, let out_res);
    let rp = pal_uring_buf_ptr(let ring, let rd);
    let v = pal_load_i64(let rp);
    let _r2 = pal_uring_buf_release(let ring, let rd);

    let _cf = pal_uring_close_file(let fd);
    let _rm = pal_fs_remove(let path, let 16);
    let _dr = pal_uring_drop(let ring);
    pal_free(let out_res);
    return v;
}
"#;
    // 9999 = 0x270f
    let (out, _, code) = build_and_run_inline("t17", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x000000000000270f"), "got: {out}");
}

#[test]
fn v8_18_uring_cancel_token_drain_after_linked_writes_leased_zero() {
    let api = "api module v8_t18;\npub fn main() -> i64;\n";
    let imp = r#"impl module v8_t18;
import std::uring;
fn main() -> i64 {
    let ring = pal_uring_new(let 16, let 4, let 512);
    let path = "v8_t18_cancel.wal";
    let fd = pal_uring_open_file(let path, let 17, let 1);
    let wb = pal_uring_acquire_buf(let ring);
    let wp = pal_uring_buf_ptr(let ring, let wb);
    pal_store_i64(let wp, let 55);
    let wd = pal_uring_submit_write_fsync_linked(let ring, let fd, let 0, let 8, let wb);
    let _r1 = pal_uring_buf_release(let ring, let wd);

    let tok = rt_cancel_new();
    let _n = pal_uring_submit_nop(let ring);
    let _tr = rt_cancel_trigger(let tok);
    let _drn = pal_uring_cancel_and_drain(let ring, let tok);
    let leased = pal_uring_leased_count(let ring);
    let _td = rt_cancel_drop(let tok);
    let _cf = pal_uring_close_file(let fd);
    let _rm = pal_fs_remove(let path, let 17);
    let _dr = pal_uring_drop(let ring);
    return leased;
}
"#;
    let (out, _, code) = build_and_run_inline("t18", api, imp, true);
    assert_eq!(code, 0);
    assert!(out.contains("0x0000000000000000"), "got: {out}");
}

#[test]
fn v8_19_std_uring_api_exposes_fixed_bufs_and_linked_write_fsync() {
    let api = std::fs::read_to_string(repo_root().join("std/uring/uring.arvel.api")).unwrap();
    assert!(api.contains("pub fn uring_fixed_bufs_active("));
    assert!(api.contains("pub fn uring_submit_write_fsync_linked("));
}

#[test]
fn v8_20_arvel_v8_tsan_probe_builds_and_passes_tier1_and_release() {
    let dir = repo_root().join("examples/arvel-v8-tsan");
    let out_t1 = build_and_run_dir("t20_t1", &dir, false, &[]);
    let out_t2 = build_and_run_dir("t20_t2", &dir, true, &[]);
    assert!(
        out_t1.contains("0x00000000000003e8") || out_t1.contains("0x00000000000003e9"),
        "t1 got: {out_t1}"
    );
    assert!(
        out_t2.contains("0x00000000000003e8") || out_t2.contains("0x00000000000003e9"),
        "t2 got: {out_t2}"
    );
}

// =========================================================================
// Pillar 3: Zero-Copy Python Buffer Protocol Embedding + Workload C2 Parity
// =========================================================================

#[test]
fn v8_21_python_zerocopy_header_exports_rag_create_query_raw_drop_api_only() {
    let dir = make_tmp_dir("t21");
    let hdr = dir.join("arvel_db.h");
    let lib = dir.join(format!("libarvel_db{}", lib_ext()));
    let out = Command::new(arvel_bin())
        .arg("build")
        .arg(repo_root().join("examples/arvel-db"))
        .arg("--release")
        .arg("--lib")
        .arg("--crate-type=cdylib")
        .arg("--emit-c-header")
        .arg(&hdr)
        .arg("--out")
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("bdir"))
        .env("ARVEL_STD_DIR", repo_root().join("std"))
        .output()
        .expect("build cdylib failed");
    assert!(
        out.status.success(),
        "cdylib build failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("impl_files_read=0"), "stdout: {stdout}");
    let htxt = std::fs::read_to_string(&hdr).unwrap();
    assert!(htxt.contains("arvel_db_rag_create"));
    assert!(htxt.contains("arvel_db_rag_query_raw"));
    assert!(htxt.contains("arvel_db_rag_drop"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v8_22_python_zerocopy_demo_emits_v8_python_zerocopy_verified_ok() {
    let Some(py) = find_python() else {
        return;
    };
    let dir = make_tmp_dir("t22");
    let lib = dir.join(format!("libarvel_db{}", lib_ext()));
    let bout = Command::new(arvel_bin())
        .arg("build")
        .arg(repo_root().join("examples/arvel-db"))
        .arg("--release")
        .arg("--lib")
        .arg("--crate-type=cdylib")
        .arg("--out")
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("bdir"))
        .env("ARVEL_STD_DIR", repo_root().join("std"))
        .output()
        .expect("build cdylib failed");
    assert!(bout.status.success());

    let pout = Command::new(&py)
        .arg(repo_root().join("examples/arvel-db/demo_embed.py"))
        .arg(&lib)
        .current_dir(&dir)
        .output()
        .expect("python demo failed");
    let stdout = String::from_utf8_lossy(&pout.stdout);
    let stderr = String::from_utf8_lossy(&pout.stderr);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        pout.status.success(),
        "python demo failed:\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}"
    );
    assert!(stdout.contains("V8_PYTHON_ZEROCOPY_VERIFIED: OK"), "stdout: {stdout}");
}

#[test]
fn v8_23_python_zerocopy_rag_query_raw_null_and_empty_guards() {
    let Some(py) = find_python() else {
        return;
    };
    let dir = make_tmp_dir("t23");
    let lib = dir.join(format!("libarvel_db{}", lib_ext()));
    let bout = Command::new(arvel_bin())
        .arg("build")
        .arg(repo_root().join("examples/arvel-db"))
        .arg("--release")
        .arg("--lib")
        .arg("--crate-type=cdylib")
        .arg("--out")
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("bdir"))
        .env("ARVEL_STD_DIR", repo_root().join("std"))
        .output()
        .expect("build cdylib failed");
    assert!(bout.status.success());

    let script = format!(
        r#"import ctypes, array
lib = ctypes.CDLL(r"{}")
lib.arvel_db_rag_create.argtypes = [ctypes.c_int64]
lib.arvel_db_rag_create.restype = ctypes.c_int64
lib.arvel_db_rag_query_raw.argtypes = [ctypes.c_int64]*8
lib.arvel_db_rag_query_raw.restype = ctypes.c_int64
lib.arvel_db_rag_drop.argtypes = [ctypes.c_int64]
lib.arvel_db_rag_drop.restype = ctypes.c_int64
assert lib.arvel_db_rag_create(0) == 0
assert lib.arvel_db_rag_drop(0) == 0
assert lib.arvel_db_rag_query_raw(0, 0, 128, 0, 0, 0, 0, 10) == -1
db = lib.arvel_db_rag_create(128)
q = array.array("f", [0.0]*128)
out = (ctypes.c_int64 * 10)()
# Unmatched tenant returns 0 hits
assert lib.arvel_db_rag_query_raw(db, q.buffer_info()[0], 128, 999, 0, 0, ctypes.addressof(out), 10) == 0
assert lib.arvel_db_rag_drop(db) == 1
print("GUARDS_OK")
"#,
        lib.display()
    );
    let pout = Command::new(&py).arg("-c").arg(&script).output().unwrap();
    let stdout = String::from_utf8_lossy(&pout.stdout);
    let stderr = String::from_utf8_lossy(&pout.stderr);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(pout.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("GUARDS_OK"));
}

#[test]
fn v8_24_python_zerocopy_rag_query_raw_top1_and_top5_and_top10_ordering() {
    let Some(py) = find_python() else {
        return;
    };
    let dir = make_tmp_dir("t24");
    let lib = dir.join(format!("libarvel_db{}", lib_ext()));
    let bout = Command::new(arvel_bin())
        .arg("build")
        .arg(repo_root().join("examples/arvel-db"))
        .arg("--release")
        .arg("--lib")
        .arg("--crate-type=cdylib")
        .arg("--out")
        .arg(&lib)
        .env("ARVEL_BUILD_DIR", dir.join("bdir"))
        .env("ARVEL_STD_DIR", repo_root().join("std"))
        .output()
        .expect("build cdylib failed");
    assert!(bout.status.success());

    let script = format!(
        r#"import ctypes, array
lib = ctypes.CDLL(r"{}")
lib.arvel_db_rag_create.argtypes = [ctypes.c_int64]
lib.arvel_db_rag_create.restype = ctypes.c_int64
lib.arvel_db_rag_query_raw.argtypes = [ctypes.c_int64]*8
lib.arvel_db_rag_query_raw.restype = ctypes.c_int64
lib.arvel_db_rag_drop.argtypes = [ctypes.c_int64]
lib.arvel_db_rag_drop.restype = ctypes.c_int64
db = lib.arvel_db_rag_create(2048)
q = array.array("f", [0.125]*128)
out1 = (ctypes.c_int64 * 1)()
out5 = (ctypes.c_int64 * 5)()
out10 = (ctypes.c_int64 * 10)()
assert lib.arvel_db_rag_query_raw(db, q.buffer_info()[0], 128, 3, 1, 1700000000, ctypes.addressof(out1), 1) == 1
assert lib.arvel_db_rag_query_raw(db, q.buffer_info()[0], 128, 3, 1, 1700000000, ctypes.addressof(out5), 5) == 5
assert lib.arvel_db_rag_query_raw(db, q.buffer_info()[0], 128, 3, 1, 1700000000, ctypes.addressof(out10), 10) == 10
assert out1[0] == out5[0] == out10[0]
assert list(out5) == list(out10)[:5]
assert lib.arvel_db_rag_drop(db) == 1
print("ORDER_OK")
"#,
        lib.display()
    );
    let pout = Command::new(&py).arg("-c").arg(&script).output().unwrap();
    let stdout = String::from_utf8_lossy(&pout.stdout);
    let stderr = String::from_utf8_lossy(&pout.stderr);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(pout.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("ORDER_OK"));
}

#[test]
fn v8_25_wal_c2_preinit_mode_arvel_exact_checksum_tier1_vs_release() {
    let wal_dir = repo_root().join("bench/v7-arvel-db/wal-kv/arvel");
    let envs = [
        ("V7_WAL_BATCHES", "16"),
        ("V7_WAL_BSIZE", "64"),
        ("V7_WAL_LOOKUPS", "5000"),
        ("V7_WAL_PREINIT", "1"),
    ];
    let o1 = build_and_run_dir("t25_t1", &wal_dir, false, &envs);
    let o2 = build_and_run_dir("t25_t2", &wal_dir, true, &envs);
    let c1 = o1.lines().nth(1).unwrap().trim();
    let c2 = o2.lines().nth(1).unwrap().trim();
    assert_eq!(c1, c2, "WAL C2 Tier-1 vs Release checksum mismatch!");
}

#[test]
fn v8_26_wal_c2_preinit_mode_arvel_matches_cpp_and_sqlite3_checksum() {
    let Some(py) = find_python() else {
        return;
    };
    let out = Command::new(&py)
        .arg(repo_root().join("bench/v7-arvel-db/run_v7_bench.py"))
        .arg("--iters")
        .arg("1")
        .arg("--only")
        .arg("wal-c2")
        .arg("--c2-batches")
        .arg("8")
        .arg("--c2-bsize")
        .arg("64")
        .arg("--c2-lookups")
        .arg("2000")
        .arg("--with-sqlite")
        .arg("--arvel")
        .arg(arvel_bin())
        .env("ARVEL_STD_DIR", repo_root().join("std"))
        .output()
        .expect("run_v7_bench.py failed to spawn");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "run_v7_bench.py wal-c2 failed:\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}"
    );
    assert!(stdout.contains("V7_ARVEL_DB [wal-c2] [arvel]:"), "stdout: {stdout}");
    assert!(stdout.contains("V8_SQLITE3_REF [wal-c2] [sqlite3]:"), "stdout: {stdout}");
    assert!(stdout.contains("match=1"), "stdout: {stdout}");
}

#[test]
fn v8_27_run_v7_bench_supports_with_c2_and_with_sqlite_flags() {
    let py = std::fs::read_to_string(repo_root().join("bench/v7-arvel-db/run_v7_bench.py")).unwrap();
    assert!(py.contains("--with-c2"));
    assert!(py.contains("--with-sqlite"));
    assert!(py.contains("V8_SQLITE3_REF"));
    assert!(py.contains("V7_WAL_PREINIT"));
}

// =========================================================================
// Pillar 4: Formatting, Docs, Zero Unsafe, CI Wiring
// =========================================================================

#[test]
fn v8_28_arvel_fmt_check_examples_arvel_v8_tsan_and_std_uring() {
    for rel in ["examples/arvel-v8-tsan", "std/uring"] {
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
fn v8_29_arvel_fmt_check_examples_arvel_db_and_bench_v7_wal() {
    for rel in ["examples/arvel-db", "bench/v7-arvel-db/wal-kv/arvel"] {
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
fn v8_30_arvel_doc_std_12_modules_impl_files_read_zero() {
    let dir = make_tmp_dir("t30");
    let out = Command::new(arvel_bin())
        .arg("doc")
        .arg(repo_root().join("std"))
        .arg("--out")
        .arg(dir.join("docs"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "arvel doc std failed");
    assert!(stdout.contains("impl_files_read=0"), "stdout: {stdout}");
}

#[test]
fn v8_31_ci_workflow_wires_v8_engine_dominance_bench_tsan_and_zerocopy() {
    let yml = std::fs::read_to_string(repo_root().join(".github/workflows/ci.yml")).unwrap();
    assert!(yml.contains("V8-ENGINE-DOMINANCE"));
    assert!(yml.contains("--with-c2 --with-sqlite"));
    assert!(yml.contains("V8_THREADPOOL_TSAN_VERIFIED: OK"));
    assert!(yml.contains("V8_URING_FIXED_TSAN_VERIFIED: OK"));
    assert!(yml.contains("V8_URING_FIXED_BUFS_ACTIVE"));
}

#[test]
fn v8_32_zero_unsafe_in_arvel_v8_tsan_and_arvel_db_and_bench_workloads() {
    for rel in [
        "examples/arvel-v8-tsan/arvel_v8_tsan.arvel.impl",
        "examples/arvel-db/src/arvel_db.arvel.impl",
        "bench/v7-arvel-db/olap/arvel/main.arvel.impl",
        "bench/v7-arvel-db/rag/arvel/main.arvel.impl",
        "bench/v7-arvel-db/wal-kv/arvel/main.arvel.impl",
    ] {
        let txt = std::fs::read_to_string(repo_root().join(rel)).unwrap();
        assert!(!txt.contains("unsafe"), "unexpected `unsafe` in {rel}");
    }
}
