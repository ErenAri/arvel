//! V4-OSS-BENCH-2 Integration & Verification Suite (28 tests)
//! Covers:
//!   - Cached runtime object (`libarvel_rt_<key>`) hit, invalidation on edit, and bit-exact parity
//!   - `nativejson` 3-corpus DOM parsing, frozen `PinnedHandle` traversal, bit-exact C++23 parity,
//!     and malformed JSON rejection
//!   - `redis-resp2` wire-protocol parsing/encoding (`PING`, `SET`, `GET`, `DEL`, `INCR`, nil,
//!     pipelined frames), concurrent multi-client E2E correctness, and graceful shutdown (`open_sockets=0`)

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arvel_llvm_bridge::{CodegenTier, compile_runtime_obj, detect_clang, runtime_cache_key};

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
    let d = std::env::temp_dir().join(format!("arvel_v4b2_{tag}_{}_{ns}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn clang_cc(cpp: bool) -> String {
    let candidates: &[&str] = if cpp {
        &["clang++-22", "clang++"]
    } else {
        &["clang-22", "clang"]
    };
    for c in candidates {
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

fn build_gen_data(dir: &Path) -> PathBuf {
    let exe = dir.join(if cfg!(windows) { "gen_data.exe" } else { "gen_data" });
    let st = Command::new(clang_cc(false))
        .args(["-O3"])
        .arg(repo_root().join("bench/oss-suite/gen_data.c"))
        .arg("-o")
        .arg(&exe)
        .status()
        .expect("spawn clang for gen_data");
    assert!(st.success(), "gen_data compile failed");
    exe
}

fn build_arvel_pkg(pkg_rel: &str, dir: &Path, name: &str, release: bool) -> PathBuf {
    let out = dir.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });
    let mut cmd = Command::new(arvel_bin());
    cmd.current_dir(repo_root())
        .env("ARVEL_BUILD_DIR", dir.join(format!("ab_{name}")))
        .arg("build")
        .arg(repo_root().join(pkg_rel))
        .arg(if release { "--release" } else { "--tier1" })
        .arg("--out")
        .arg(&out);
    let o = cmd.output().expect("spawn arvel build");
    assert!(
        o.status.success(),
        "arvel build {pkg_rel} failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    out
}

fn build_nativejson_cpp(dir: &Path) -> PathBuf {
    let out = dir.join(if cfg!(windows) { "nj_cpp.exe" } else { "nj_cpp" });
    let mut cmd = Command::new(clang_cc(true));
    cmd.args(["-std=c++23", "-O3"]);
    if cfg!(windows) {
        cmd.arg("-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH");
    }
    cmd.arg(repo_root().join("bench/oss-suite/nativejson/cpp/main.cpp"))
        .arg("-o")
        .arg(&out);
    if !cfg!(windows) {
        cmd.args(["-lm", "-pthread"]);
    }
    let o = cmd.output().expect("spawn clang++ for nativejson");
    assert!(o.status.success(), "nativejson cpp build failed: {}", String::from_utf8_lossy(&o.stderr));
    out
}

fn build_resp2_driver(dir: &Path) -> PathBuf {
    let out = dir.join(if cfg!(windows) { "bench_driver.exe" } else { "bench_driver" });
    let mut cmd = Command::new(clang_cc(false));
    cmd.args(["-O3"])
        .arg(repo_root().join("bench/oss-suite/redis-resp2/bench_driver.c"));
    if cfg!(windows) {
        cmd.arg("-lws2_32");
    } else {
        cmd.arg("-pthread");
    }
    cmd.arg("-o").arg(&out);
    let o = cmd.output().expect("spawn clang for bench_driver");
    assert!(o.status.success(), "bench_driver compile failed: {}", String::from_utf8_lossy(&o.stderr));
    out
}

fn extract_nj_sig(stdout: &str) -> String {
    let line = stdout
        .lines()
        .find(|l| l.contains("NATIVEJSON:"))
        .unwrap_or_else(|| panic!("no NATIVEJSON line in: {stdout}"));
    let start = line.find("bytes=").unwrap();
    let end = line.find(" ms=").unwrap();
    line[start..end].to_owned()
}

fn spawn_resp2_server(exe: &Path, is_arvel: bool) -> (std::process::Child, BufReader<std::process::ChildStdout>, u16) {
    let mut cmd = Command::new(exe);
    cmd.env("OSS_RESP2_PORT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !is_arvel {
        cmd.arg("0");
    }
    let mut child = cmd.spawn().expect("spawn resp2 server");
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read RESP2_READY");
    assert!(line.contains("RESP2_READY port="), "expected RESP2_READY, got: {line}");
    let port_str = line.split("port=").nth(1).unwrap().trim();
    let port: u16 = port_str.parse().expect("parse ready port");
    (child, reader, port)
}

fn send_recv_resp(port: u16, payload: &[u8]) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect resp2");
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(payload).unwrap();
    let _ = s.shutdown(std::net::Shutdown::Write);
    let mut resp = Vec::new();
    let _ = s.read_to_end(&mut resp);
    String::from_utf8_lossy(&resp).into_owned()
}

fn send_shutdown(port: u16) {
    let rep = send_recv_resp(port, b"*1\r\n$8\r\nSHUTDOWN\r\n");
    assert!(rep.contains("+OK\r\n"), "shutdown reply was: {rep:?}");
}

// ---- Step 0: Cached Runtime & Toolchain Tests (1..6) ----

#[test]
fn v4b2_01_rt_cache_key_is_deterministic() {
    let rt = repo_root().join("runtime/arvel_rt.c");
    let k1 = runtime_cache_key(&rt, CodegenTier::Tier2Release).unwrap();
    let k2 = runtime_cache_key(&rt, CodegenTier::Tier2Release).unwrap();
    assert_eq!(k1, k2);
    assert!(k1.starts_with("O3_"));
}

#[test]
fn v4b2_02_rt_cache_key_differs_between_tier1_and_tier2() {
    let rt = repo_root().join("runtime/arvel_rt.c");
    let k1 = runtime_cache_key(&rt, CodegenTier::Tier1Dev).unwrap();
    let k2 = runtime_cache_key(&rt, CodegenTier::Tier2Release).unwrap();
    assert_ne!(k1, k2);
    assert!(k1.starts_with("O0_"));
    assert!(k2.starts_with("O3_"));
}

#[test]
fn v4b2_03_rt_cache_key_invalidates_on_source_edit() {
    let dir = uniq_dir("rt_inv");
    let c1 = dir.join("arvel_rt.c");
    std::fs::write(&c1, "int dummy(void) { return 1; }\n").unwrap();
    let k1 = runtime_cache_key(&c1, CodegenTier::Tier2Release).unwrap();
    std::fs::write(&c1, "int dummy(void) { return 2; }\n").unwrap();
    let k2 = runtime_cache_key(&c1, CodegenTier::Tier2Release).unwrap();
    assert_ne!(k1, k2, "editing runtime source must invalidate cache key");
}

#[test]
fn v4b2_04_rt_cache_hit_and_bit_exact_object_parity() {
    let dir = uniq_dir("rt_hit");
    let rt = repo_root().join("runtime/arvel_rt.c");
    let ext = if cfg!(windows) { "obj" } else { "o" };
    let o1 = dir.join(format!("first.{ext}"));
    let o2 = dir.join(format!("second.{ext}"));
    compile_runtime_obj(&rt, &o1, CodegenTier::Tier2Release).unwrap();
    compile_runtime_obj(&rt, &o2, CodegenTier::Tier2Release).unwrap();
    let b1 = std::fs::read(&o1).unwrap();
    let b2 = std::fs::read(&o2).unwrap();
    assert!(!b1.is_empty());
    assert_eq!(b1, b2, "cached runtime object must be bit-exact identical");
}

#[test]
fn v4b2_05_rt_cache_nocache_env_override_works() {
    let dir = uniq_dir("rt_nc");
    let out = dir.join(if cfg!(windows) { "rt_nc.exe" } else { "rt_nc" });
    let o = Command::new(arvel_bin())
        .current_dir(repo_root())
        .env("ARVEL_RT_NO_CACHE", "1")
        .env("ARVEL_BUILD_DIR", dir.join("ab"))
        .args(["build", "bench/oss-suite/nativejson/arvel", "--tier1", "--out"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(o.status.success(), "ARVEL_RT_NO_CACHE=1 build failed");
    assert!(out.exists());
}

#[test]
fn v4b2_06_detect_clang_returns_working_compiler() {
    let c = detect_clang().expect("clang should be detected");
    let o = Command::new(c).arg("--version").output().unwrap();
    assert!(o.status.success());
}

// ---- Formatting & Generator Tests (7..9) ----

#[test]
fn v4b2_07_nativejson_arvel_fmt_clean() {
    let o = Command::new(arvel_bin())
        .current_dir(repo_root())
        .args(["fmt", "--check", "bench/oss-suite/nativejson/arvel"])
        .output()
        .unwrap();
    assert!(o.status.success(), "nativejson arvel fmt failed:\n{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn v4b2_08_resp2_arvel_fmt_clean() {
    let o = Command::new(arvel_bin())
        .current_dir(repo_root())
        .args(["fmt", "--check", "bench/oss-suite/redis-resp2/arvel"])
        .output()
        .unwrap();
    assert!(o.status.success(), "redis-resp2 arvel fmt failed:\n{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn v4b2_09_gen_data_nativejson_produces_3_corpora() {
    let dir = uniq_dir("gen_nj");
    let gen_bin = build_gen_data(&dir);
    let st = Command::new(&gen_bin).args(["--nativejson"]).arg(&dir).status().unwrap();
    assert!(st.success());
    for name in ["twitter.json", "citm_catalog.json", "canada.json"] {
        let sz = std::fs::metadata(dir.join(name)).unwrap().len();
        assert!(sz > 200_000, "{name} too small: {sz}");
    }
}

// ---- Workload 4: nativejson Tests (10..20) ----

#[test]
fn v4b2_10_nativejson_arvel_tier1_and_release_parity_twitter() {
    let dir = uniq_dir("nj_t1_rel");
    let gen_bin = build_gen_data(&dir);
    assert!(Command::new(&gen_bin).args(["--nativejson"]).arg(&dir).status().unwrap().success());
    let t1 = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_t1", false);
    let rel = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_rel", true);
    let tw = dir.join("twitter.json");
    let o1 = Command::new(&t1).env("OSS_JSON_FILE", &tw).env("OSS_JSON_ITERS", "1").output().unwrap();
    let o2 = Command::new(&rel).env("OSS_JSON_FILE", &tw).env("OSS_JSON_ITERS", "1").output().unwrap();
    assert!(o1.status.success() && o2.status.success());
    assert_eq!(
        extract_nj_sig(&String::from_utf8_lossy(&o1.stdout)),
        extract_nj_sig(&String::from_utf8_lossy(&o2.stdout))
    );
}

#[test]
fn v4b2_11_nativejson_arvel_parses_citm_catalog_cleanly() {
    let dir = uniq_dir("nj_citm");
    let gen_bin = build_gen_data(&dir);
    assert!(Command::new(&gen_bin).args(["--nativejson"]).arg(&dir).status().unwrap().success());
    let rel = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_rel", true);
    let o = Command::new(&rel)
        .env("OSS_JSON_FILE", dir.join("citm_catalog.json"))
        .env("OSS_JSON_ITERS", "1")
        .output()
        .unwrap();
    assert!(o.status.success());
    let sig = extract_nj_sig(&String::from_utf8_lossy(&o.stdout));
    assert!(sig.contains("obj=8253") && sig.contains("num=29200"), "unexpected sig: {sig}");
}

#[test]
fn v4b2_12_nativejson_arvel_parses_canada_geojson_cleanly() {
    let dir = uniq_dir("nj_canada");
    let gen_bin = build_gen_data(&dir);
    assert!(Command::new(&gen_bin).args(["--nativejson"]).arg(&dir).status().unwrap().success());
    let rel = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_rel", true);
    let o = Command::new(&rel)
        .env("OSS_JSON_FILE", dir.join("canada.json"))
        .env("OSS_JSON_ITERS", "1")
        .output()
        .unwrap();
    assert!(o.status.success());
    let sig = extract_nj_sig(&String::from_utf8_lossy(&o.stdout));
    assert!(sig.contains("arr=91322") && sig.contains("num=182400"), "unexpected sig: {sig}");
}

#[test]
fn v4b2_13_nativejson_arvel_matches_cpp_bit_exact_on_twitter() {
    let dir = uniq_dir("nj_cmp_tw");
    let gen_bin = build_gen_data(&dir);
    assert!(Command::new(&gen_bin).args(["--nativejson"]).arg(&dir).status().unwrap().success());
    let ar = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_ar", true);
    let cp = build_nativejson_cpp(&dir);
    let f = dir.join("twitter.json");
    let oa = Command::new(&ar).env("OSS_JSON_FILE", &f).env("OSS_JSON_ITERS", "1").output().unwrap();
    let oc = Command::new(&cp).arg(&f).arg("1").output().unwrap();
    assert!(oa.status.success() && oc.status.success());
    assert_eq!(
        extract_nj_sig(&String::from_utf8_lossy(&oa.stdout)),
        extract_nj_sig(&String::from_utf8_lossy(&oc.stdout))
    );
}

#[test]
fn v4b2_14_nativejson_arvel_matches_cpp_bit_exact_on_citm() {
    let dir = uniq_dir("nj_cmp_citm");
    let gen_bin = build_gen_data(&dir);
    assert!(Command::new(&gen_bin).args(["--nativejson"]).arg(&dir).status().unwrap().success());
    let ar = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_ar", true);
    let cp = build_nativejson_cpp(&dir);
    let f = dir.join("citm_catalog.json");
    let oa = Command::new(&ar).env("OSS_JSON_FILE", &f).env("OSS_JSON_ITERS", "1").output().unwrap();
    let oc = Command::new(&cp).arg(&f).arg("1").output().unwrap();
    assert!(oa.status.success() && oc.status.success());
    assert_eq!(
        extract_nj_sig(&String::from_utf8_lossy(&oa.stdout)),
        extract_nj_sig(&String::from_utf8_lossy(&oc.stdout))
    );
}

#[test]
fn v4b2_15_nativejson_arvel_matches_cpp_bit_exact_on_canada() {
    let dir = uniq_dir("nj_cmp_can");
    let gen_bin = build_gen_data(&dir);
    assert!(Command::new(&gen_bin).args(["--nativejson"]).arg(&dir).status().unwrap().success());
    let ar = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_ar", true);
    let cp = build_nativejson_cpp(&dir);
    let f = dir.join("canada.json");
    let oa = Command::new(&ar).env("OSS_JSON_FILE", &f).env("OSS_JSON_ITERS", "1").output().unwrap();
    let oc = Command::new(&cp).arg(&f).arg("1").output().unwrap();
    assert!(oa.status.success() && oc.status.success());
    assert_eq!(
        extract_nj_sig(&String::from_utf8_lossy(&oa.stdout)),
        extract_nj_sig(&String::from_utf8_lossy(&oc.stdout))
    );
}

#[test]
fn v4b2_16_nativejson_rejects_unclosed_string() {
    let dir = uniq_dir("nj_bad1");
    let ar = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_ar", false);
    let bad = dir.join("bad.json");
    std::fs::write(&bad, r#"{"a": "unterminated}"#).unwrap();
    let o = Command::new(&ar).env("OSS_JSON_FILE", &bad).env("OSS_JSON_ITERS", "1").output().unwrap();
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(!s.contains("NATIVEJSON:") && s.contains("0x0000000000000002"), "unclosed string must be rejected, got: {s}");
}

#[test]
fn v4b2_17_nativejson_rejects_unclosed_array() {
    let dir = uniq_dir("nj_bad2");
    let ar = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_ar", false);
    let bad = dir.join("bad.json");
    std::fs::write(&bad, "[1, 2, 3").unwrap();
    let o = Command::new(&ar).env("OSS_JSON_FILE", &bad).env("OSS_JSON_ITERS", "1").output().unwrap();
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(!s.contains("NATIVEJSON:") && s.contains("0x0000000000000002"), "unclosed array must be rejected, got: {s}");
}

#[test]
fn v4b2_18_nativejson_rejects_trailing_garbage() {
    let dir = uniq_dir("nj_bad3");
    let ar = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_ar", false);
    let bad = dir.join("bad.json");
    std::fs::write(&bad, r#"{"ok": true} trailing"#).unwrap();
    let o = Command::new(&ar).env("OSS_JSON_FILE", &bad).env("OSS_JSON_ITERS", "1").output().unwrap();
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(!s.contains("NATIVEJSON:") && s.contains("0x0000000000000002"), "trailing garbage must be rejected, got: {s}");
}

#[test]
fn v4b2_19_nativejson_rejects_invalid_escape() {
    let dir = uniq_dir("nj_bad4");
    let ar = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_ar", false);
    let bad = dir.join("bad.json");
    std::fs::write(&bad, r#"{"x": "\q"}"#).unwrap();
    let o = Command::new(&ar).env("OSS_JSON_FILE", &bad).env("OSS_JSON_ITERS", "1").output().unwrap();
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(!s.contains("NATIVEJSON:") && s.contains("0x0000000000000002"), "invalid escape must be rejected, got: {s}");
}

#[test]
fn v4b2_20_nativejson_handles_escaped_unicode_and_scientific_numbers() {
    let dir = uniq_dir("nj_sci");
    let ar = build_arvel_pkg("bench/oss-suite/nativejson/arvel", &dir, "nj_ar", true);
    let cp = build_nativejson_cpp(&dir);
    let f = dir.join("sci.json");
    std::fs::write(
        &f,
        r#"{"u":"\u0041\n\t\"\\","pos":1.25e+3,"neg":-0.0042E-2,"b":[true,false,null]}"#,
    )
    .unwrap();
    let oa = Command::new(&ar).env("OSS_JSON_FILE", &f).env("OSS_JSON_ITERS", "1").output().unwrap();
    let oc = Command::new(&cp).arg(&f).arg("1").output().unwrap();
    assert!(oa.status.success() && oc.status.success());
    assert_eq!(
        extract_nj_sig(&String::from_utf8_lossy(&oa.stdout)),
        extract_nj_sig(&String::from_utf8_lossy(&oc.stdout))
    );
}

// ---- Workload 5: redis-resp2 Tests (21..28) ----

#[test]
fn v4b2_21_resp2_arvel_builds_tier1_and_release() {
    let dir = uniq_dir("r2_build");
    let t1 = build_arvel_pkg("bench/oss-suite/redis-resp2/arvel", &dir, "r2_t1", false);
    let rel = build_arvel_pkg("bench/oss-suite/redis-resp2/arvel", &dir, "r2_rel", true);
    assert!(t1.exists() && rel.exists());
}

#[test]
fn v4b2_22_resp2_arvel_ping_and_graceful_shutdown_zero_leaks() {
    let dir = uniq_dir("r2_ping");
    let exe = build_arvel_pkg("bench/oss-suite/redis-resp2/arvel", &dir, "r2_srv", true);
    let (mut child, mut reader, port) = spawn_resp2_server(&exe, true);
    let rep = send_recv_resp(port, b"*1\r\n$4\r\nPING\r\n");
    assert_eq!(rep, "+PONG\r\n");
    send_shutdown(port);
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    let st = child.wait().unwrap();
    assert!(st.success(), "server exit code non-zero");
    assert!(rest.contains("RESP2_DONE open_sockets=0"), "got: {rest}");
}

#[test]
fn v4b2_23_resp2_arvel_set_get_del_nil_protocol() {
    let dir = uniq_dir("r2_crud");
    let exe = build_arvel_pkg("bench/oss-suite/redis-resp2/arvel", &dir, "r2_srv", true);
    let (mut child, mut reader, port) = spawn_resp2_server(&exe, true);

    assert_eq!(send_recv_resp(port, b"*2\r\n$3\r\nGET\r\n$3\r\nfoo\r\n"), "$-1\r\n");
    assert_eq!(
        send_recv_resp(port, b"*3\r\n$3\r\nSET\r\n$3\r\nfoo\r\n$5\r\nhello\r\n"),
        "+OK\r\n"
    );
    assert_eq!(
        send_recv_resp(port, b"*2\r\n$3\r\nGET\r\n$3\r\nfoo\r\n"),
        "$5\r\nhello\r\n"
    );
    assert_eq!(send_recv_resp(port, b"*2\r\n$3\r\nDEL\r\n$3\r\nfoo\r\n"), ":1\r\n");
    assert_eq!(send_recv_resp(port, b"*2\r\n$3\r\nDEL\r\n$3\r\nfoo\r\n"), ":0\r\n");
    assert_eq!(send_recv_resp(port, b"*2\r\n$3\r\nGET\r\n$3\r\nfoo\r\n"), "$-1\r\n");

    send_shutdown(port);
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(rest.contains("RESP2_DONE open_sockets=0"));
}

#[test]
fn v4b2_24_resp2_arvel_incr_sequential_and_missing_key() {
    let dir = uniq_dir("r2_incr");
    let exe = build_arvel_pkg("bench/oss-suite/redis-resp2/arvel", &dir, "r2_srv", true);
    let (mut child, mut reader, port) = spawn_resp2_server(&exe, true);

    assert_eq!(send_recv_resp(port, b"*2\r\n$4\r\nINCR\r\n$3\r\ncnt\r\n"), ":1\r\n");
    assert_eq!(send_recv_resp(port, b"*2\r\n$4\r\nINCR\r\n$3\r\ncnt\r\n"), ":2\r\n");
    assert_eq!(send_recv_resp(port, b"*2\r\n$4\r\nINCR\r\n$3\r\ncnt\r\n"), ":3\r\n");
    assert_eq!(send_recv_resp(port, b"*2\r\n$3\r\nGET\r\n$3\r\ncnt\r\n"), "$1\r\n3\r\n");

    send_shutdown(port);
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(rest.contains("RESP2_DONE open_sockets=0"));
}

#[test]
fn v4b2_25_resp2_arvel_pipelined_batch_frame_parsing() {
    let dir = uniq_dir("r2_pipe");
    let exe = build_arvel_pkg("bench/oss-suite/redis-resp2/arvel", &dir, "r2_srv", true);
    let (mut child, mut reader, port) = spawn_resp2_server(&exe, true);

    let batch = concat!(
        "*1\r\n$4\r\nPING\r\n",
        "*3\r\n$3\r\nSET\r\n$2\r\nk1\r\n$2\r\nv1\r\n",
        "*2\r\n$3\r\nGET\r\n$2\r\nk1\r\n",
        "*2\r\n$4\r\nINCR\r\n$2\r\nc1\r\n",
        "*2\r\n$3\r\nDEL\r\n$2\r\nk1\r\n"
    );
    let rep = send_recv_resp(port, batch.as_bytes());
    assert_eq!(rep, "+PONG\r\n+OK\r\n$2\r\nv1\r\n:1\r\n:1\r\n");

    send_shutdown(port);
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(rest.contains("RESP2_DONE open_sockets=0"));
}

#[test]
fn v4b2_26_resp2_arvel_multi_client_concurrent_driver_e2e() {
    let dir = uniq_dir("r2_e2e_arvel");
    let drv = build_resp2_driver(&dir);
    let exe = build_arvel_pkg("bench/oss-suite/redis-resp2/arvel", &dir, "r2_srv", true);
    let (mut child, mut reader, port) = spawn_resp2_server(&exe, true);

    let o = Command::new(&drv)
        .args([&port.to_string(), "8", "160"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "driver failed: {out}");
    assert!(out.contains("verified=2560/2560"), "unexpected driver output: {out}");

    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(rest.contains("RESP2_DONE open_sockets=0"));
}

#[test]
fn v4b2_27_resp2_cpp_multi_client_concurrent_driver_e2e() {
    let dir = uniq_dir("r2_e2e_cpp");
    let drv = build_resp2_driver(&dir);
    let cpp_exe = dir.join(if cfg!(windows) { "r2_cpp.exe" } else { "r2_cpp" });
    let mut cmd = Command::new(clang_cc(true));
    cmd.args(["-std=c++23", "-O3"]);
    if cfg!(windows) {
        cmd.args(["-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH", "-lws2_32"]);
    } else {
        cmd.arg("-pthread");
    }
    cmd.arg(repo_root().join("bench/oss-suite/redis-resp2/cpp/main.cpp"))
        .arg("-o")
        .arg(&cpp_exe);
    assert!(cmd.status().unwrap().success());

    let (mut child, mut reader, port) = spawn_resp2_server(&cpp_exe, false);
    let o = Command::new(&drv)
        .args([&port.to_string(), "8", "160"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "cpp driver failed: {out}");
    assert!(out.contains("verified=2560/2560"), "unexpected driver output: {out}");

    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(rest.contains("RESP2_DONE open_sockets=0"));
}

#[test]
fn v4b2_28_oss_bench_2_files_and_runner_exist() {
    let root = repo_root();
    for rel in [
        "bench/oss-suite/run_oss_bench_2.py",
        "bench/oss-suite/nativejson/cpp/main.cpp",
        "bench/oss-suite/nativejson/rust/main.rs",
        "bench/oss-suite/nativejson/zig/main.zig",
        "bench/oss-suite/nativejson/go/main.go",
        "bench/oss-suite/nativejson/arvel/main.arvel.api",
        "bench/oss-suite/nativejson/arvel/main.arvel.impl",
        "bench/oss-suite/redis-resp2/bench_driver.c",
        "bench/oss-suite/redis-resp2/cpp/main.cpp",
        "bench/oss-suite/redis-resp2/rust/main.rs",
        "bench/oss-suite/redis-resp2/zig/main.zig",
        "bench/oss-suite/redis-resp2/go/main.go",
        "bench/oss-suite/redis-resp2/arvel/main.arvel.api",
        "bench/oss-suite/redis-resp2/arvel/main.arvel.impl",
    ] {
        assert!(root.join(rel).exists(), "missing {rel}");
    }
}
