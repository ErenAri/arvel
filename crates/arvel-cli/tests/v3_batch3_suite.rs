//! V3-BATCH-3 Comprehensive Test Suite (56 tests):
//! - Step 0: Inline `rt_arena_insert_ptr` bump fast path in LLVM IR
//! - Step 1: `arvel-pkg` (`arvel.toml`, BLAKE3 `arvel.lock`, `--locked`, `arvel new`, `arvel init`)
//! - Step 2: `arvel-fmt` (idempotency across `std/`, `examples/`, `bench/`) & `arvel-doc` (`RL-1` `.arvel.api`-only)
//! - Step 3: `arvel daemon`, live stdio JSON-RPC `arvel-lsp` 3.17, and VS Code extension
//! - Step 4: 6-chapter Language Book & root `README.md`

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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

/// `arvel` command with a private build directory so parallel tests never share
/// object files / executables in the default `$TMP/arvel_build_<tier>` path.
fn arvel_cmd() -> Command {
    let mut c = Command::new(arvel_bin());
    c.env("ARVEL_BUILD_DIR", make_temp_dir("build"));
    c
}

fn arvel_lsp_bin() -> PathBuf {
    let exe = arvel_bin();
    let dir = exe.parent().unwrap();
    let name = if cfg!(windows) { "arvel-lsp.exe" } else { "arvel-lsp" };
    dir.join(name)
}

fn make_temp_dir(tag: &str) -> PathBuf {
    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("arvel_v3b3_{tag}_{pid}_{id}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn collect_arvel_files(root: &Path, out: &mut Vec<PathBuf>) {
    if root.is_file() {
        out.push(root.to_path_buf());
        return;
    }
    let Ok(rd) = fs::read_dir(root) else { return };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|x| x.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_arvel_files(&p, out);
        } else if let Some(s) = p.to_str()
            && (s.ends_with(".arvel.api") || s.ends_with(".arvel.impl"))
        {
            out.push(p);
        }
    }
}

// =========================================================================
// Step 0: Inline `rt_arena_insert_ptr` Bump Fast Path (3 tests)
// =========================================================================

#[test]
fn step0_inline_arena_insert_fast_path_in_llvm_ir() {
    let src_ir_emitter = fs::read_to_string(
        repo_root().join("crates/arvel-llvm-bridge/src/llvm_ir.rs"),
    )
    .unwrap();
    assert!(src_ir_emitter.contains("@llvm.memcpy.p0.p0.i64"));
    assert!(src_ir_emitter.contains("define internal i64 @rt_arena_insert_ptr"));
    assert!(src_ir_emitter.contains("alwaysinline"));
    assert!(src_ir_emitter.contains("call i64 @arvel_arena_insert"));
}

#[test]
fn step0_inline_arena_insert_e2e_parity() {
    let tmp = make_temp_dir("step0_e2e");
    fs::write(
        tmp.join("main.arvel.api"),
        "api module step0::main;\n\npub struct Node {\n    v: i64,\n    next: i64,\n}\n\npub fn main() -> i64;\n",
    )
    .unwrap();
    fs::write(
        tmp.join("main.arvel.impl"),
        "impl module step0::main;\n\nfn main() -> i64 {\n    let a = rt_arena_new(let 16, let 4, let 7);\n    let h1 = rt_arena_insert_ptr(let a, let Node.{ v: 10, next: 0 });\n    let h2 = rt_arena_insert_ptr(let a, let Node.{ v: 32, next: 1 });\n    let n1: Node = rt_arena_get_ptr(let a, let h1);\n    let n2: Node = rt_arena_get_ptr(let a, let h2);\n    let r = n1.v + n2.v;\n    rt_arena_drop(let a);\n    r\n}\n",
    )
    .unwrap();
    let out = arvel_cmd().arg("run").arg(&tmp).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("0x000000000000002a"),
        "step0 tier1 run failed: stdout={stdout} stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn step0_inline_arena_insert_tier2_release_e2e() {
    let tmp = make_temp_dir("step0_t2");
    fs::write(
        tmp.join("main.arvel.api"),
        "api module step0t2::main;\n\npub struct Pair {\n    x: i64,\n    y: i64,\n}\n\npub fn main() -> i64;\n",
    )
    .unwrap();
    fs::write(
        tmp.join("main.arvel.impl"),
        "impl module step0t2::main;\n\nfn main() -> i64 {\n    let a = rt_arena_new(let 16, let 8, let 9);\n    var sum: i64 = 0;\n    var i: i64 = 0;\n    while i < 64 {\n        let h = rt_arena_insert_ptr(let a, let Pair.{ x: i, y: i * 2 });\n        let p: Pair = rt_arena_get_ptr(let a, let h);\n        sum = sum + p.x + p.y;\n        i = i + 1;\n    }\n    rt_arena_drop(let a);\n    sum\n}\n",
    )
    .unwrap();
    let out = arvel_cmd()
        .arg("run")
        .arg("--release")
        .arg(&tmp)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    // sum_{i=0}^{63} 3i = 6048 = 0x17a0 (exercises bump fast path + cap growth fallback)
    assert!(
        out.status.success() && stdout.contains("0x00000000000017a0"),
        "step0 tier2 release run failed: stdout={stdout} stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&tmp);
}

// =========================================================================
// Step 1: Package & Workspace Manager `arvel-pkg` (12 tests)
// =========================================================================

#[test]
fn pkg_parse_manifest_basic() {
    let m = arvel_pkg::parse_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.2.0\"\nedition = \"2026\"\n",
    )
    .unwrap();
    let meta = m.package.unwrap();
    assert_eq!(meta.name, "demo");
    assert_eq!(meta.version, "0.2.0");
    assert_eq!(meta.edition, "2026");
}

#[test]
fn pkg_parse_manifest_workspace_and_deps() {
    let src = "[workspace]\nmembers = [\"crates/a\", \"crates/b\"]\n[dependencies]\nutil = { path = \"../util\" }\n";
    let m = arvel_pkg::parse_manifest(src).unwrap();
    assert_eq!(m.workspace_members, vec!["crates/a", "crates/b"]);
    assert!(m.dependencies.contains_key("util"));
    assert_eq!(m.dependencies["util"].path, PathBuf::from("../util"));
}

#[test]
fn pkg_discover_manifest_ancestor() {
    let tmp = make_temp_dir("pkg_disc");
    let nested = tmp.join("src/deep/sub");
    fs::create_dir_all(&nested).unwrap();
    fs::write(tmp.join("arvel.toml"), "[package]\nname = \"root\"\nversion = \"0.1.0\"\n").unwrap();
    let found = arvel_pkg::discover_manifest(&nested).unwrap();
    assert_eq!(found, tmp.join("arvel.toml"));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pkg_scaffold_new_binary_structure() {
    let tmp = make_temp_dir("pkg_new_bin");
    let created = arvel_pkg::scaffold_new(&tmp, "mybin", false).unwrap();
    assert!(created.join("arvel.toml").is_file());
    assert!(created.join("arvel.lock").is_file());
    assert!(created.join("src/main.arvel.api").is_file());
    assert!(created.join("src/main.arvel.impl").is_file());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pkg_scaffold_new_lib_structure() {
    let tmp = make_temp_dir("pkg_new_lib");
    let created = arvel_pkg::scaffold_new(&tmp, "mylib", true).unwrap();
    assert!(created.join("arvel.toml").is_file());
    assert!(created.join("src/lib.arvel.api").is_file());
    assert!(created.join("src/lib.arvel.impl").is_file());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pkg_init_in_existing_dir() {
    let tmp = make_temp_dir("pkg_init");
    arvel_pkg::init_in_dir(&tmp, "inited", false).unwrap();
    assert!(tmp.join("arvel.toml").is_file());
    assert!(tmp.join("arvel.lock").is_file());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pkg_deterministic_blake3_lockfile() {
    let tmp = make_temp_dir("pkg_det");
    let proj = arvel_pkg::scaffold_new(&tmp, "detpkg", false).unwrap();
    let ws1 = arvel_pkg::resolve_workspace(&proj.join("arvel.toml")).unwrap();
    let ws2 = arvel_pkg::resolve_workspace(&proj.join("arvel.toml")).unwrap();
    assert_eq!(
        arvel_pkg::Lockfile::from_workspace(&ws1).to_toml(),
        arvel_pkg::Lockfile::from_workspace(&ws2).to_toml()
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pkg_locked_mode_passes_when_fresh() {
    let tmp = make_temp_dir("pkg_lock_ok");
    let proj = arvel_pkg::scaffold_new(&tmp, "lockok", false).unwrap();
    let ws = arvel_pkg::resolve_workspace(&proj.join("arvel.toml")).unwrap();
    assert!(arvel_pkg::sync_or_verify_lockfile(&ws, true).is_ok());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pkg_locked_mode_fails_when_stale() {
    let tmp = make_temp_dir("pkg_lock_stale");
    let proj = arvel_pkg::scaffold_new(&tmp, "lockstale", false).unwrap();
    fs::write(
        proj.join("src/main.arvel.impl"),
        "impl module lockstale::main;\nfn compute_answer(let x: i64) -> i64 { x + 99 }\nfn main() -> i64 { 0 }\n",
    )
    .unwrap();
    let ws = arvel_pkg::resolve_workspace(&proj.join("arvel.toml")).unwrap();
    let err = arvel_pkg::sync_or_verify_lockfile(&ws, true).unwrap_err();
    assert!(err.contains("--locked"), "expected --locked error, got: {err}");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pkg_path_dependency_resolution_order() {
    let tmp = make_temp_dir("pkg_path_dep");
    let _lib = arvel_pkg::scaffold_new(&tmp, "mathlib", true).unwrap();
    let app = tmp.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("arvel.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nmathlib = { path = \"../mathlib\" }\n",
    )
    .unwrap();
    fs::write(app.join("src/main.arvel.api"), "api module app::main;\npub fn main() -> i64;\n").unwrap();
    fs::write(app.join("src/main.arvel.impl"), "impl module app::main;\nfn main() -> i64 { 0 }\n").unwrap();
    let ws = arvel_pkg::resolve_workspace(&app.join("arvel.toml")).unwrap();
    assert_eq!(ws.packages.len(), 2);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pkg_path_dependency_blake3_mismatch_rejected() {
    let tmp = make_temp_dir("pkg_b3_bad");
    let _lib = arvel_pkg::scaffold_new(&tmp, "badlib", true).unwrap();
    let app = tmp.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("arvel.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nbadlib = { path = \"../badlib\", blake3 = \"0000000000000000\" }\n",
    )
    .unwrap();
    let err = arvel_pkg::resolve_workspace(&app.join("arvel.toml")).unwrap_err();
    assert!(err.contains("BLAKE3 mismatch"), "got: {err}");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pkg_cli_new_fmt_doc_build_run_e2e() {
    let tmp = make_temp_dir("pkg_e2e_cli");
    assert!(arvel_cmd().current_dir(&tmp).args(["new", "hello"]).status().unwrap().success());
    let proj = tmp.join("hello");
    assert!(arvel_cmd().current_dir(&proj).args(["fmt", "--check"]).status().unwrap().success());
    assert!(arvel_cmd().current_dir(&proj).args(["doc"]).status().unwrap().success());
    assert!(proj.join("target/doc/index.html").is_file());
    assert!(proj.join("target/doc/search-index.json").is_file());
    assert!(arvel_cmd().current_dir(&proj).args(["check", "--locked"]).status().unwrap().success());
    assert!(arvel_cmd().current_dir(&proj).args(["build", "--locked"]).status().unwrap().success());
    assert!(arvel_cmd().current_dir(&proj).args(["run", "--locked"]).status().unwrap().success());
    let _ = fs::remove_dir_all(&tmp);
}

// =========================================================================
// Step 2a: Canonical Formatter `arvel-fmt` (10 tests)
// =========================================================================

#[test]
fn fmt_normalizes_indentation_and_trailing_spaces() {
    let messy = "impl module a::b;   \nfn f(let x: i64) -> i64 {  \n  if x > 0 {\n  return x;\n  }\nreturn 0;\n}\n";
    let clean = arvel_fmt::format_source(messy);
    assert!(clean.contains("    if x > 0 {\n        return x;\n    }\n"));
    assert!(!clean.contains("   \n"));
}

#[test]
fn fmt_preserves_line_and_doc_comments() {
    let src = "/// Doc comment\napi module m::n;\n// inline note\npub fn f() -> i64;\n";
    let clean = arvel_fmt::format_source(src);
    assert!(clean.contains("/// Doc comment"));
    assert!(clean.contains("// inline note"));
}

#[test]
fn fmt_is_idempotent_on_complex_syntax() {
    let src = "impl module x::y;\nfn f(let a: i64, inout b: i64) -> i64 {\n    let mut s: i64 = 0;\n    while s < a {\n        s = s + 1;\n    }\n    return s + b;\n}\n";
    let f1 = arvel_fmt::format_source(src);
    let f2 = arvel_fmt::format_source(&f1);
    assert_eq!(f1, f2);
}

#[test]
fn fmt_diff_summary_reports_changes() {
    let orig = "fn f() -> i64 {\nreturn 1;\n}\n";
    let fmt = arvel_fmt::format_source(orig);
    let summary = arvel_fmt::diff_summary("test.arvel.impl", orig, &fmt);
    assert!(!summary.is_empty());
}

#[test]
fn fmt_check_flag_detects_unformatted_file() {
    let tmp = make_temp_dir("fmt_check");
    fs::write(tmp.join("a.arvel.impl"), "impl module a::b;\nfn f() -> i64 {\nreturn 1;\n}\n").unwrap();
    let st = arvel_cmd().args(["fmt", "--check"]).arg(&tmp).status().unwrap();
    assert!(!st.success(), "expected fmt --check to fail on unformatted file");
    assert!(arvel_cmd().arg("fmt").arg(&tmp).status().unwrap().success());
    assert!(arvel_cmd().args(["fmt", "--check"]).arg(&tmp).status().unwrap().success());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn fmt_all_20_std_files_idempotent_and_parse_clean() {
    let mut files = Vec::new();
    collect_arvel_files(&repo_root().join("std"), &mut files);
    assert!(files.len() >= 22, "expected at least 22 std files (11 stdlib modules), got {}", files.len());
    for (idx, f) in files.iter().enumerate() {
        let src = fs::read_to_string(f).unwrap();
        let f1 = arvel_fmt::format_source(&src);
        let f2 = arvel_fmt::format_source(&f1);
        assert_eq!(f1, f2, "non-idempotent on {}", f.display());
        let parsed = arvel_syntax::parser::parse_file(arvel_base::FileId::new(idx as u32), &f1);
        let errs: Vec<_> = parsed.diags.items().iter().filter(|d| d.is_error()).collect();
        assert!(errs.is_empty(), "formatted {} had parse errors: {errs:?}", f.display());
    }
}

#[test]
fn fmt_kv_server_idempotent_and_parse_clean() {
    let mut files = Vec::new();
    collect_arvel_files(&repo_root().join("examples/arvel-kv-server"), &mut files);
    assert!(!files.is_empty());
    for (idx, f) in files.iter().enumerate() {
        let src = fs::read_to_string(f).unwrap();
        let f1 = arvel_fmt::format_source(&src);
        let f2 = arvel_fmt::format_source(&f1);
        assert_eq!(f1, f2, "non-idempotent on {}", f.display());
        let parsed = arvel_syntax::parser::parse_file(arvel_base::FileId::new(idx as u32), &f1);
        assert!(parsed.diags.items().iter().all(|d| !d.is_error()));
    }
}

#[test]
fn fmt_real_world_benchmarks_idempotent_and_parse_clean() {
    let mut files = Vec::new();
    collect_arvel_files(&repo_root().join("bench/real-world"), &mut files);
    assert!(!files.is_empty());
    for (idx, f) in files.iter().enumerate() {
        let src = fs::read_to_string(f).unwrap();
        let f1 = arvel_fmt::format_source(&src);
        let f2 = arvel_fmt::format_source(&f1);
        assert_eq!(f1, f2, "non-idempotent on {}", f.display());
        let parsed = arvel_syntax::parser::parse_file(arvel_base::FileId::new(idx as u32), &f1);
        assert!(parsed.diags.items().iter().all(|d| !d.is_error()));
    }
}

#[test]
fn fmt_preserves_string_literals_with_braces() {
    let src = "impl module s::t;\nfn f() -> i64 {\n    let msg: str = \"{ hello } [world]\";\n    return 0;\n}\n";
    let f1 = arvel_fmt::format_source(src);
    assert!(f1.contains("\"{ hello } [world]\""));
}

#[test]
fn fmt_normalizes_blank_lines() {
    let src = "api module a::b;\n\n\n\npub fn f() -> i64;\n";
    let f1 = arvel_fmt::format_source(src);
    assert!(!f1.contains("\n\n\n"));
}

// =========================================================================
// Step 2b: API Documentation Generator `arvel-doc` (8 tests)
// =========================================================================

#[test]
fn doc_extracts_module_structs_enums_fns_and_conventions() {
    let api = "/// Math helpers.\napi module demo::math;\n\n/// 2D point.\npub struct Pt { pub x: i64, pub y: i64 }\n\n/// Sum point.\npub fn add_pt(let a: Pt, inout b: Pt, sink c: i64) -> i64;\n";
    let md = arvel_doc::extract_api_doc(Path::new("math.arvel.api"), api).unwrap();
    assert_eq!(md.module_name, "demo::math");
    assert!(md.items.len() >= 2);
}

#[test]
fn doc_rejects_impl_files_rl1() {
    let err = arvel_doc::extract_api_doc(
        Path::new("secret.arvel.impl"),
        "impl module a::b;\nfn hidden() -> i64 { 0 }\n",
    )
    .unwrap_err();
    assert!(err.contains("RL-1") || err.contains(".arvel.api"), "got: {err}");
}

#[test]
fn doc_generates_static_html_and_search_index() {
    let tmp = make_temp_dir("doc_gen");
    fs::write(tmp.join("m.arvel.api"), "/// Mod.\napi module m::api;\npub fn ping(let x: i64) -> i64;\n").unwrap();
    let out = tmp.join("out_doc");
    let rep = arvel_doc::generate_docs(&tmp, &out).unwrap();
    assert_eq!(rep.modules_documented, 1);
    assert_eq!(rep.files_read_impl, 0);
    assert!(out.join("index.html").is_file());
    assert!(out.join("search-index.json").is_file());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn doc_renders_convention_badges_let_inout_sink_yield() {
    let tmp = make_temp_dir("doc_badges");
    fs::write(
        tmp.join("b.arvel.api"),
        "api module b::m;\npub fn convs(let a: i64, inout b: i64, sink c: i64, yield d: i64) -> i64;\n",
    )
    .unwrap();
    let out = tmp.join("doc");
    arvel_doc::generate_docs(&tmp, &out).unwrap();
    let mut html_all = String::new();
    for entry in fs::read_dir(&out).unwrap().flatten() {
        if entry.path().extension().and_then(|s| s.to_str()) == Some("html") {
            html_all.push_str(&fs::read_to_string(entry.path()).unwrap());
        }
    }
    assert!(html_all.contains("let") && html_all.contains("inout") && html_all.contains("sink"));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn doc_std_all_10_modules_zero_impl_files_read() {
    let tmp = make_temp_dir("doc_std");
    let rep = arvel_doc::generate_docs(&repo_root().join("std"), &tmp).unwrap();
    assert!(rep.modules_documented >= 11, "expected at least 11 std modules, got {}", rep.modules_documented);
    assert_eq!(rep.files_read_impl, 0, "RL-1 violated: impl files were read!");
    assert!(rep.items_documented >= 30);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn doc_html_escapes_special_characters() {
    let tmp = make_temp_dir("doc_esc");
    fs::write(
        tmp.join("e.arvel.api"),
        "/// Check a < b & c > d.\napi module e::m;\npub fn cmp(let a: i64) -> i64;\n",
    )
    .unwrap();
    let out = tmp.join("doc");
    arvel_doc::generate_docs(&tmp, &out).unwrap();
    let mut found = false;
    for entry in fs::read_dir(&out).unwrap().flatten() {
        if entry.path().extension().and_then(|s| s.to_str()) == Some("html") {
            let txt = fs::read_to_string(entry.path()).unwrap();
            if txt.contains("&lt;") && txt.contains("&amp;") && txt.contains("&gt;") {
                found = true;
            }
        }
    }
    assert!(found, "expected HTML-escaped doc comments");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn doc_cli_subcommand_writes_target_doc() {
    let tmp = make_temp_dir("doc_cli");
    fs::write(tmp.join("a.arvel.api"), "api module a::m;\npub fn ok() -> i64;\n").unwrap();
    let out = tmp.join("custom_doc");
    assert!(arvel_cmd().arg("doc").arg(&tmp).arg("--out").arg(&out).status().unwrap().success());
    assert!(out.join("index.html").is_file());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn doc_search_index_valid_json_structure() {
    let tmp = make_temp_dir("doc_json");
    arvel_doc::generate_docs(&repo_root().join("std"), &tmp).unwrap();
    let js = fs::read_to_string(tmp.join("search-index.json")).unwrap();
    assert!(js.trim().starts_with('[') && js.trim().ends_with(']'));
    assert!(js.contains("std::vec") && js.contains("std::net"));
    let _ = fs::remove_dir_all(&tmp);
}

// =========================================================================
// Step 3a: Persistent Warm Daemon (5 tests)
// =========================================================================

#[test]
fn daemon_start_status_check_stop_roundtrip() {
    let tmp = make_temp_dir("daemon_rt");
    let port_file = tmp.join("daemon.port");
    let proj = arvel_pkg::scaffold_new(&tmp, "dproj", false).unwrap();

    assert!(arvel_cmd().env("ARVEL_DAEMON_PORT_FILE", &port_file).args(["daemon", "start"]).status().unwrap().success());
    assert!(arvel_cmd().env("ARVEL_DAEMON_PORT_FILE", &port_file).args(["daemon", "status"]).status().unwrap().success());
    let out = arvel_cmd()
        .env("ARVEL_DAEMON_PORT_FILE", &port_file)
        .args(["check", "--daemon"])
        .arg(&proj)
        .output()
        .unwrap();
    assert!(out.status.success(), "daemon check failed: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("errors=0"));
    assert!(arvel_cmd().env("ARVEL_DAEMON_PORT_FILE", &port_file).args(["daemon", "stop"]).status().unwrap().success());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn daemon_warm_edit_check_rechecks_only_one_body() {
    let tmp = make_temp_dir("daemon_warm");
    let port_file = tmp.join("daemon.port");
    let proj = arvel_pkg::scaffold_new(&tmp, "wproj", false).unwrap();

    assert!(arvel_cmd().env("ARVEL_DAEMON_PORT_FILE", &port_file).args(["daemon", "start"]).status().unwrap().success());
    assert!(arvel_cmd().env("ARVEL_DAEMON_PORT_FILE", &port_file).args(["check", "--daemon"]).arg(&proj).status().unwrap().success());
    let impl_file = proj.join("src/main.arvel.impl");
    let orig = fs::read_to_string(&impl_file).unwrap();
    fs::write(&impl_file, orig.replace("x * 2 + 2", "x * 2 + 2 + 0")).unwrap();
    let out = arvel_cmd()
        .env("ARVEL_DAEMON_PORT_FILE", &port_file)
        .args(["check", "--daemon"])
        .arg(&impl_file)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "warm edit check failed: {stdout}");
    assert!(stdout.contains("errors=0"), "got: {stdout}");
    // Leaf compilation: a body-only edit must not invalidate any Layout/Type/Value/API unit.
    for zero in ["Layout=0", "Type=0", "Value=0", "ModuleApiHash=0"] {
        assert!(stdout.contains(zero), "expected {zero} after body-only edit, got: {stdout}");
    }
    assert!(stdout.contains("bodies_rechecked=1"), "expected exactly 1 body re-checked, got: {stdout}");
    assert!(arvel_cmd().env("ARVEL_DAEMON_PORT_FILE", &port_file).args(["daemon", "stop"]).status().unwrap().success());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn daemon_status_reports_stopped_when_not_running() {
    let tmp = make_temp_dir("daemon_stopped");
    let port_file = tmp.join("nonexistent.port");
    let st = arvel_cmd()
        .env("ARVEL_DAEMON_PORT_FILE", &port_file)
        .args(["daemon", "status"])
        .status()
        .unwrap();
    assert!(!st.success());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn daemon_check_without_daemon_reports_clear_error() {
    let tmp = make_temp_dir("daemon_nocfg");
    let port_file = tmp.join("missing.port");
    let out = arvel_cmd()
        .env("ARVEL_DAEMON_PORT_FILE", &port_file)
        .args(["check", "--daemon"])
        .arg(&tmp)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("daemon is not running"));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn daemon_multiple_sequential_checks_stay_warm() {
    let tmp = make_temp_dir("daemon_multi");
    let port_file = tmp.join("daemon.port");
    let proj = arvel_pkg::scaffold_new(&tmp, "mproj", false).unwrap();
    assert!(arvel_cmd().env("ARVEL_DAEMON_PORT_FILE", &port_file).args(["daemon", "start"]).status().unwrap().success());
    for _ in 0..3 {
        assert!(arvel_cmd().env("ARVEL_DAEMON_PORT_FILE", &port_file).args(["check", "--daemon"]).arg(&proj).status().unwrap().success());
    }
    assert!(arvel_cmd().env("ARVEL_DAEMON_PORT_FILE", &port_file).args(["daemon", "stop"]).status().unwrap().success());
    let _ = fs::remove_dir_all(&tmp);
}

// =========================================================================
// Step 3b: Live End-to-End Stdio JSON-RPC `arvel-lsp` 3.17 (10 tests)
// =========================================================================

struct LspClient {
    child: Child,
    reader: BufReader<std::process::ChildStdout>,
}

impl LspClient {
    fn spawn() -> Self {
        let mut child = Command::new(arvel_lsp_bin())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to spawn arvel-lsp");
        let stdout = child.stdout.take().unwrap();
        Self { child, reader: BufReader::new(stdout) }
    }

    fn send(&mut self, json: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        let header = format!("Content-Length: {}\r\n\r\n", json.len());
        stdin.write_all(header.as_bytes()).unwrap();
        stdin.write_all(json.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    fn recv(&mut self) -> String {
        let mut content_len = 0usize;
        loop {
            let mut line = String::new();
            let n = self.reader.read_line(&mut line).unwrap();
            assert!(n > 0, "unexpected EOF from arvel-lsp");
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(v) = trimmed.strip_prefix("Content-Length:") {
                content_len = v.trim().parse().unwrap();
            }
        }
        let mut buf = vec![0u8; content_len];
        self.reader.read_exact(&mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    fn shutdown(mut self) {
        self.send(r#"{"jsonrpc":"2.0","id":999,"method":"shutdown","params":null}"#);
        let _ = self.recv();
        self.send(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#);
        let _ = self.child.wait();
    }
}

#[test]
fn lsp_live_initialize_and_capabilities() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#);
    let resp = c.recv();
    assert!(resp.contains("\"hoverProvider\":true"));
    assert!(resp.contains("\"definitionProvider\":true"));
    assert!(resp.contains("\"documentFormattingProvider\":true"));
    assert!(resp.contains("\"documentSymbolProvider\":true"));
    c.shutdown();
}

#[test]
fn lsp_live_did_open_clean_zero_diagnostics() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///clean.arvel.api","languageId":"arvel","version":1,"text":"api module clean::m;\npub fn add(let a: i64, let b: i64) -> i64;\n"}}}"#);
    let note = c.recv();
    assert!(note.contains("textDocument/publishDiagnostics"));
    assert!(note.contains("\"diagnostics\":[]"), "expected empty diags, got: {note}");
    c.shutdown();
}

#[test]
fn lsp_live_did_open_mvs_error_publishes_diagnostic() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///bad.arvel.impl","languageId":"arvel","version":1,"text":"impl module bad::m;\nfn swap(inout a: i64, inout b: i64) -> i64 { a + b }\nfn main() -> i64 { var x: i64 = 1; swap(inout x, inout x) }\n"}}}"#);
    let note = c.recv();
    assert!(note.contains("textDocument/publishDiagnostics"));
    assert!(note.contains("E2001") || note.contains("\"severity\":1"), "got: {note}");
    c.shutdown();
}

#[test]
fn lsp_live_did_change_clears_diagnostic_on_fix() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///fix.arvel.impl","languageId":"arvel","version":1,"text":"impl module fix::m;\nfn f() -> i64 { let x: i64 = ; }\n"}}}"#);
    let bad = c.recv();
    assert!(!bad.contains("\"diagnostics\":[]"), "expected error diag");
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///fix.arvel.impl","version":2},"contentChanges":[{"text":"impl module fix::m;\nfn f() -> i64 { 0 }\n"}]}}"#);
    let fixed = c.recv();
    assert!(fixed.contains("\"diagnostics\":[]"), "expected cleared diags, got: {fixed}");
    c.shutdown();
}

#[test]
fn lsp_live_hover_returns_signature_markdown() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///h.arvel.api","languageId":"arvel","version":1,"text":"api module h::m;\npub fn compute(let x: i64) -> i64;\n"}}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///h.arvel.api"},"position":{"line":1,"character":9}}}"#);
    let resp = c.recv();
    assert!(resp.contains("compute"), "got: {resp}");
    c.shutdown();
}

#[test]
fn lsp_live_goto_definition_api_to_impl() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///def.arvel.api","languageId":"arvel","version":1,"text":"api module def::m;\npub fn target_fn(let x: i64) -> i64;\n"}}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///def.arvel.impl","languageId":"arvel","version":1,"text":"impl module def::m;\nfn target_fn(let x: i64) -> i64 { x }\nfn caller() -> i64 { target_fn(let 5) }\n"}}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///def.arvel.impl"},"position":{"line":2,"character":24}}}"#);
    let resp = c.recv();
    assert!(resp.contains("def.arvel."), "got: {resp}");
    c.shutdown();
}

#[test]
fn lsp_live_completion_returns_keywords_and_symbols() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///cmp.arvel.impl","languageId":"arvel","version":1,"text":"impl module cmp::m;\nfn helper_val() -> i64 { 1 }\n"}}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///cmp.arvel.impl"},"position":{"line":1,"character":5}}}"#);
    let resp = c.recv();
    assert!(resp.contains("inout") && resp.contains("freeze") && resp.contains("helper_val"), "got: {resp}");
    c.shutdown();
}

#[test]
fn lsp_live_formatting_returns_canonical_text_edit() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///fmt.arvel.impl","languageId":"arvel","version":1,"text":"impl module fmt::m;\nfn f() -> i64 {\nreturn 1;\n}\n"}}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","id":5,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///fmt.arvel.impl"},"options":{"tabSize":4,"insertSpaces":true}}}"#);
    let resp = c.recv();
    assert!(resp.contains("newText") && resp.contains("    return 1;"), "got: {resp}");
    c.shutdown();
}

#[test]
fn lsp_live_document_symbol_returns_structs_and_fns() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///sym.arvel.api","languageId":"arvel","version":1,"text":"api module sym::m;\npub struct Boxed { v: i64 }\npub fn make_box() -> i64;\n"}}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","id":6,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///sym.arvel.api"}}}"#);
    let resp = c.recv();
    assert!(resp.contains("Boxed") && resp.contains("make_box"), "got: {resp}");
    c.shutdown();
}

#[test]
fn lsp_live_shutdown_and_exit_cleanly() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown","params":null}"#);
    let resp = c.recv();
    assert!(resp.contains("\"id\":2"));
    c.send(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#);
    let st = c.child.wait().unwrap();
    assert!(st.success());
}

// =========================================================================
// Step 3c: VS Code Extension Integrity (4 tests)
// =========================================================================

#[test]
fn vscode_package_json_valid_and_complete() {
    let txt = fs::read_to_string(repo_root().join("editors/vscode/package.json")).unwrap();
    assert!(txt.contains("\"arvel\"") && txt.contains(".arvel.api") && txt.contains(".arvel.impl"));
    assert!(txt.contains("arvel.lsp.path"));
}

#[test]
fn vscode_language_configuration_valid() {
    let txt = fs::read_to_string(repo_root().join("editors/vscode/language-configuration.json")).unwrap();
    assert!(txt.contains("lineComment") && txt.contains("brackets"));
}

#[test]
fn vscode_tm_grammar_covers_arvel_keywords() {
    let txt = fs::read_to_string(repo_root().join("editors/vscode/syntaxes/arvel.tmLanguage.json")).unwrap();
    for kw in ["inout", "sink", "yield", "freeze", "Arena", "Handle", "Shared", "task"] {
        assert!(txt.contains(kw), "grammar missing keyword {kw}");
    }
}

#[test]
fn vscode_extension_js_references_arvel_lsp() {
    let txt = fs::read_to_string(repo_root().join("editors/vscode/extension.js")).unwrap();
    assert!(txt.contains("arvel-lsp") && txt.contains("activate") && txt.contains("deactivate"));
}

// =========================================================================
// Step 4: Language Book & README Verification (4 tests)
// =========================================================================

#[test]
fn book_all_six_chapters_present_and_nonempty() {
    let chapters = [
        "docs/book/01-getting-started.md",
        "docs/book/02-modules-and-leaf-compilation.md",
        "docs/book/03-memory-model-mvs-arenas-freeze.md",
        "docs/book/04-colorless-concurrency-and-net.md",
        "docs/book/05-standard-library.md",
        "docs/book/06-zero-one-bootstrap-and-ddc.md",
    ];
    for ch in chapters {
        let p = repo_root().join(ch);
        let content = fs::read_to_string(&p).unwrap_or_else(|_| panic!("missing {ch}"));
        assert!(content.len() > 400, "chapter {ch} too short");
    }
}

#[test]
fn readme_documents_v3_toolchain_commands() {
    let txt = fs::read_to_string(repo_root().join("README.md")).unwrap();
    for cmd in ["arvel new", "arvel fmt", "arvel doc", "arvel daemon", "arvel-lsp"] {
        assert!(txt.contains(cmd), "README missing {cmd}");
    }
}

#[test]
fn workspace_manifest_includes_all_v3_crates() {
    let txt = fs::read_to_string(repo_root().join("Cargo.toml")).unwrap();
    for c in ["crates/arvel-pkg", "crates/arvel-fmt", "crates/arvel-doc", "crates/arvel-lsp"] {
        assert!(txt.contains(c), "Cargo.toml missing {c}");
    }
}

#[test]
fn ci_workflow_contains_v3_batch3_gates() {
    let txt = fs::read_to_string(repo_root().join(".github/workflows/ci.yml")).unwrap();
    assert!(txt.contains("arvel new hello") && txt.contains("arvel daemon"));
}
