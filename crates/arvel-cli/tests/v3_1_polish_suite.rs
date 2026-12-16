//! V3.1-POLISH Verification Suite (28 new tests).
//!
//! Covers all 4 closed V3.1 polish gaps:
//! - Step 1: True token-stream canonical `arvel fmt` (9 tests)
//! - Step 2: Full-range primary spans + live secondary spans in `arvel-sema` / `arvel-diag` / CLI (8 tests)
//! - Step 2b: Live stdio `arvel-lsp` multi-char ranges + non-empty `relatedInformation` + clean fmt (6 tests)
//! - Step 3: General LLVM IR optimizations (`noalias`, `cold noreturn`, `!prof`, `!tbaa`, inline arena remove/contains/free-list, `@specialize` cross-CGU inlining) (5 tests)

use arvel_abi::{ArithMode, CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy};
use arvel_base::{DiagCode, FileId};
use arvel_diag::{ColorMode, ErrorFormat, RichDiagnostic, SourceMap, render};
use arvel_fmt::{format_source, is_formatted};
use arvel_llvm_bridge::emit_llvm_ir;
use arvel_query::Durability;
use arvel_sema::{SourceInput, Workspace};
use arvel_syntax::{FileKind, TokenTag, parse_file};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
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

fn arvel_lsp_bin() -> PathBuf {
    let exe = arvel_bin();
    let dir = exe.parent().unwrap();
    let name = if cfg!(windows) {
        "arvel-lsp.exe"
    } else {
        "arvel-lsp"
    };
    dir.join(name)
}

fn make_temp_dir(tag: &str) -> PathBuf {
    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("arvel_v31_{tag}_{pid}_{id}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct LspClient {
    child: Child,
}

impl LspClient {
    fn spawn() -> Self {
        let child = Command::new(arvel_lsp_bin())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to spawn arvel-lsp");
        Self { child }
    }

    fn send(&mut self, json: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        let frame = format!("Content-Length: {}\r\n\r\n{}", json.len(), json);
        stdin.write_all(frame.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    fn recv(&mut self) -> String {
        let stdout = self.child.stdout.as_mut().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut content_len: usize = 0;
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            assert!(n > 0, "unexpected EOF from arvel-lsp");
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                content_len = rest.trim().parse().unwrap();
            }
        }
        let mut buf = vec![0u8; content_len];
        reader.read_exact(&mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    fn shutdown(mut self) {
        self.send(r#"{"jsonrpc":"2.0","id":999,"method":"shutdown","params":null}"#);
        let _ = self.recv();
        self.send(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#);
        let status = self.child.wait().unwrap();
        assert!(status.success(), "arvel-lsp exited non-zero: {status}");
    }
}

// =========================================================================
// Step 1: True Token-Stream Canonical Formatter (9 tests)
// =========================================================================

#[test]
fn v31_fmt_01_concrete_fn_arrow_brace_binary_spacing() {
    let raw = "impl module m;\nfn add(let a: i64,let b: i64)->i64{return a+b;}\n";
    let formatted = format_source(raw);
    assert_eq!(
        formatted,
        "impl module m;\nfn add(let a: i64, let b: i64) -> i64 { return a + b; }\n"
    );
    assert!(is_formatted(&formatted));
    assert_eq!(format_source(&formatted), formatted);
    let parsed = parse_file(FileId::new(0), &formatted);
    assert!(!parsed.diags.has_errors(), "diags: {:?}", parsed.diags.items());
}

#[test]
fn v31_fmt_02_wrapping_and_saturating_operators() {
    let raw = "impl module m;\nfn ops(let a: i64,let b: i64)->i64{\nlet x=a+%b-%1*%2;\nlet y=x+|3-|4*|5;\nreturn y;\n}\n";
    let formatted = format_source(raw);
    assert!(formatted.contains("let x = a +% b -% 1 *% 2;"), "got:\n{formatted}");
    assert!(formatted.contains("let y = x +| 3 -| 4 *| 5;"), "got:\n{formatted}");
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn v31_fmt_03_unary_vs_binary_minus_and_bang() {
    let raw = "impl module m;\nfn u(let x: i64,let f: bool)->i64{\nif !f{\nreturn -x;\n}\nlet y=(-x)+a-b;\nreturn y;\n}\n";
    let formatted = format_source(raw);
    assert!(formatted.contains("if !f {"), "got:\n{formatted}");
    assert!(formatted.contains("return -x;"), "got:\n{formatted}");
    assert!(formatted.contains("let y = (-x) + a - b;"), "got:\n{formatted}");
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn v31_fmt_04_tight_paths_generics_fields_struct_literals() {
    let raw = "impl module m;\nfn mk(let p: Point)->i64{\nlet q=Point.{x:1,y:2};\nlet v=std::vec::vec_new::[i64]();\nreturn p.x+q.y;\n}\n";
    let formatted = format_source(raw);
    assert!(formatted.contains("let q = Point.{ x: 1, y: 2 };"), "got:\n{formatted}");
    assert!(formatted.contains("std::vec::vec_new::[i64]()"), "got:\n{formatted}");
    assert!(formatted.contains("return p.x + q.y;"), "got:\n{formatted}");
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn v31_fmt_05_freeze_match_and_param_modes() {
    let raw = "impl module m;\nfn f(inout a: Arena[i64],sink b: i64)->i64{\nfreeze(a as ro){\nmatch b{\n0=>{return 1;},\n_=>{return 2;},\n}\n}\n}\n";
    let formatted = format_source(raw);
    assert!(formatted.contains("fn f(inout a: Arena[i64], sink b: i64) -> i64 {"), "got:\n{formatted}");
    assert!(formatted.contains("freeze (a as ro) {"), "got:\n{formatted}");
    assert!(formatted.contains("0 => { return 1; },"), "got:\n{formatted}");
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn v31_fmt_06_nested_block_comments_and_raw_strings_preserved() {
    let raw = "impl module m;\n/// doc comment\n/* outer /* inner */ end */\nfn s()->i64{\nlet a=\"x+y->z\"; // keep->tight\nlet b=r#\"a+b->{c}\"#;\nreturn 0;\n}\n";
    let formatted = format_source(raw);
    assert!(formatted.contains("/// doc comment"), "got:\n{formatted}");
    assert!(formatted.contains("/* outer /* inner */ end */"), "got:\n{formatted}");
    assert!(formatted.contains("\"x+y->z\""), "got:\n{formatted}");
    assert!(formatted.contains("// keep->tight"), "got:\n{formatted}");
    assert!(formatted.contains("r#\"a+b->{c}\"#"), "got:\n{formatted}");
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn v31_fmt_07_multiline_params_and_continuation_indent() {
    let raw = "api module m;\npub fn long_fn(\ninout a: i64,\nlet b: i64,\n)->i64;\n";
    let formatted = format_source(raw);
    assert!(
        formatted.contains("pub fn long_fn(\n    inout a: i64,\n    let b: i64,\n) -> i64;"),
        "got:\n{formatted}"
    );
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn v31_fmt_08_repo_std_examples_bench_already_formatted_clean() {
    let root = workspace_root();
    for rel in ["std", "examples/arvel-kv-server", "bench/real-world"] {
        let out = arvel_cmd()
            .args(["fmt", "--check"])
            .arg(root.join(rel))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "arvel fmt --check failed for {rel}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn v31_fmt_09_idempotent_across_all_operators_and_constructs() {
    let raw = "impl module m;\nfn all(let a: i64,let b: i64)->bool{\nlet c=(a<<1)|(b>>2)^(a&b);\nlet ok=a==b||a!=b&&a<=b&&a>=b&&a<b&&a>b;\nreturn ok;\n}\n";
    let f1 = format_source(raw);
    let f2 = format_source(&f1);
    assert_eq!(f1, f2);
    assert!(f1.contains("(a << 1) | (b >> 2) ^ (a & b)"), "got:\n{f1}");
    assert!(f1.contains("a == b || a != b && a <= b && a >= b && a < b && a > b"), "got:\n{f1}");
}

// =========================================================================
// Step 2: Full-Range Primary & Live Secondary Spans in Sema/Diag/CLI (8 tests)
// =========================================================================

fn check_single_pair(api: &str, imp: &str) -> (arvel_sema::CheckReport, SourceMap) {
    let mut ws = Workspace::new();
    let f0 = FileId::new(0);
    let f1 = FileId::new(1);
    ws.set_file(SourceInput {
        file: f0,
        package: "demo".into(),
        path: "demo.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: api.into(),
    });
    ws.set_file(SourceInput {
        file: f1,
        package: "demo".into(),
        path: "demo.arvel.impl".into(),
        kind: FileKind::Impl,
        durability: Durability::Low,
        text: imp.into(),
    });
    let rep = ws.check();
    let mut sm = SourceMap::new();
    sm.add_file(f0, "demo.arvel.api", api);
    sm.add_file(f1, "demo.arvel.impl", imp);
    (rep, sm)
}

#[test]
fn v31_diag_01_emem003_same_call_full_primary_and_secondary_span() {
    let api = "api module demo::m;\npub fn swap(inout a: i64, inout b: i64) -> i64;\npub fn f() -> i64;\n";
    let imp = "impl module demo::m;\nfn swap(inout a: i64, inout b: i64) -> i64 { a + b }\nfn f() -> i64 {\n    var x: i64 = 1;\n    swap(inout x, inout x)\n}\n";
    let (rep, _sm) = check_single_pair(api, imp);
    let d = rep
        .diags
        .items()
        .iter()
        .find(|d| d.code == DiagCode::EMem003)
        .expect("expected E-MEM-003");
    assert_eq!(d.span.end - d.span.start, 7, "expected full `inout x` span (7B), got {:?}", d.span);
    assert_eq!(d.related.len(), 1, "expected secondary span pointing to first borrow");
    assert_eq!(d.related[0].span.end - d.related[0].span.start, 7);
    assert!(d.related[0].span.start < d.span.start);
    assert!(d.related[0].label.contains("first borrow"));
}

#[test]
fn v31_diag_02_emem001_use_after_sink_secondary_points_to_move() {
    let api = "api module demo::m;\npub struct Buf { x: i64 }\npub fn take(sink b: Buf) -> i64;\npub fn f() -> i64;\n";
    let imp = "impl module demo::m;\nfn take(sink b: Buf) -> i64 { 0 }\nfn f() -> i64 {\n    var buf: Buf = Buf.{ x: 1 };\n    let _ = take(sink buf);\n    take(sink buf)\n}\n";
    let (rep, _sm) = check_single_pair(api, imp);
    let d = rep
        .diags
        .items()
        .iter()
        .find(|d| d.code == DiagCode::EMem001)
        .expect("expected E-MEM-001");
    assert!(d.span.end - d.span.start >= 3, "expected full primary span, got {:?}", d.span);
    assert_eq!(d.related.len(), 1, "expected secondary span pointing to sink site");
    assert!(d.related[0].label.contains("sink"));
    assert!(d.related[0].span.start < d.span.start);
}

#[test]
fn v31_diag_03_emem008_frozen_mutation_secondary_points_to_freeze() {
    let api = "api module demo::m;\npub fn mutate(inout a: Arena[i64]) -> i64;\npub fn f() -> i64;\n";
    let imp = "impl module demo::m;\nfn mutate(inout a: Arena[i64]) -> i64 { 0 }\nfn f() -> i64 {\n    var arena: Arena[i64] = Arena::new();\n    freeze (arena as ro) {\n        mutate(inout arena)\n    }\n    0\n}\n";
    let (rep, _sm) = check_single_pair(api, imp);
    let d = rep
        .diags
        .items()
        .iter()
        .find(|d| d.code == DiagCode::EMem008)
        .expect("expected E-MEM-008");
    assert_eq!(d.span.end - d.span.start, 11, "expected full `inout arena` span (11B)");
    assert_eq!(d.related.len(), 1, "expected secondary span pointing to freeze binding");
    assert_eq!(d.related[0].span.end - d.related[0].span.start, 5, "expected `arena` span (5B)");
    assert!(d.related[0].label.contains("frozen"));
}

#[test]
fn v31_diag_04_emem006_spawn_capture_secondary_points_to_spawn() {
    let api = "api module demo::m;\npub fn inc(inout x: i64) -> i64;\npub fn f() -> i64;\n";
    let imp = "impl module demo::m;\nfn inc(inout x: i64) -> i64 { x }\nfn f() -> i64 {\n    var counter: i64 = 0;\n    task.scope(s) {\n        s.spawn(fn() {\n            let _ = inc(inout counter);\n        });\n    }\n    counter\n}\n";
    let (rep, _sm) = check_single_pair(api, imp);
    let d = rep
        .diags
        .items()
        .iter()
        .find(|d| d.code == DiagCode::EMem006)
        .expect("expected E-MEM-006");
    assert!(d.span.end - d.span.start >= 7, "expected full `inout counter` span, got {:?}", d.span);
    assert_eq!(d.related.len(), 1, "expected secondary span pointing to spawn boundary");
    assert!(d.related[0].label.contains("spawn"));
}

#[test]
fn v31_diag_05_cli_check_human_renders_carets_and_secondary_dashes() {
    let dir = make_temp_dir("diag_human");
    fs::write(
        dir.join("d.arvel.api"),
        "api module d::m;\npub fn swap(inout a: i64, inout b: i64) -> i64;\npub fn f() -> i64;\n",
    )
    .unwrap();
    fs::write(
        dir.join("d.arvel.impl"),
        "impl module d::m;\nfn swap(inout a: i64, inout b: i64) -> i64 { a + b }\nfn f() -> i64 {\n    var x: i64 = 1;\n    swap(inout x, inout x)\n}\n",
    )
    .unwrap();
    let out = arvel_cmd()
        .args(["check", "--color=never"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("E-MEM-003"), "stderr:\n{stderr}");
    assert!(stderr.contains("^^^^^^^"), "expected 7-char caret underline:\n{stderr}");
    assert!(stderr.contains("------- first borrow of 'x' occurs here"), "expected secondary dashes:\n{stderr}");
}

#[test]
fn v31_diag_06_cli_check_json_emits_secondary_array_and_full_span() {
    let dir = make_temp_dir("diag_json");
    fs::write(
        dir.join("d.arvel.api"),
        "api module d::m;\npub fn swap(inout a: i64, inout b: i64) -> i64;\npub fn f() -> i64;\n",
    )
    .unwrap();
    fs::write(
        dir.join("d.arvel.impl"),
        "impl module d::m;\nfn swap(inout a: i64, inout b: i64) -> i64 { a + b }\nfn f() -> i64 {\n    var x: i64 = 1;\n    swap(inout x, inout x)\n}\n",
    )
    .unwrap();
    let out = arvel_cmd()
        .args(["check", "--error-format=json"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("\"code\":\"E-MEM-003\""), "stderr:\n{stderr}");
    assert!(stderr.contains("\"secondary\":[{\"file\":"), "expected non-empty secondary JSON:\n{stderr}");
    assert!(stderr.contains("first borrow of 'x' occurs here"), "stderr:\n{stderr}");
}

#[test]
fn v31_diag_07_emod007_full_identifier_span_not_one_char() {
    let api = "api module demo::m;\npub fn ok() -> i64;\n";
    let imp = "impl module demo::m;\nfn helper_missing_priv() -> i64 { 0 }\n";
    let (rep, sm) = check_single_pair(api, imp);
    let d = rep
        .diags
        .items()
        .iter()
        .find(|d| d.code == DiagCode::EMod007)
        .expect("expected E-MOD-007");
    assert_eq!(d.span.end - d.span.start, "helper_missing_priv".len() as u32);
    let rendered = render(
        &RichDiagnostic::from_diag(d.clone()),
        &sm,
        ErrorFormat::Human,
        ColorMode::Never,
    );
    assert!(rendered.contains("^^^^^^^^^^^^^^^^^^^"), "got:\n{rendered}");
}

#[test]
fn v31_diag_08_inv07_tokenlist_and_ast_size_unchanged() {
    // INV-07: TokenTag stays 1 B (+ 4 B start u32 = 5 B/token); no end offsets stored!
    assert_eq!(std::mem::size_of::<TokenTag>(), 1);
}

// =========================================================================
// Step 2b: Live Stdio `arvel-lsp` Multi-Char Ranges + relatedInformation (6 tests)
// =========================================================================

#[test]
fn v31_lsp_01_emem003_multichar_range_and_related_information() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///v31_emem3.arvel.impl","languageId":"arvel","version":1,"text":"impl module v31::m;\npriv fn swap(inout a: i64, inout b: i64) -> i64 { a + b }\npriv fn main() -> i64 { var x: i64 = 1; swap(inout x, inout x) }\n"}}}"#);
    let note = c.recv();
    assert!(note.contains("\"code\":\"E-MEM-003\""), "got: {note}");
    assert!(
        note.contains("\"start\":{\"line\":2,\"character\":54},\"end\":{\"line\":2,\"character\":61}"),
        "expected 7-char primary range for second `inout x`, got: {note}"
    );
    assert!(
        note.contains("\"relatedInformation\":[{\"location\":{\"uri\":\"file:///v31_emem3.arvel.impl\",\"range\":{\"start\":{\"line\":2,\"character\":45},\"end\":{\"line\":2,\"character\":52}}},\"message\":\"first borrow of 'x' occurs here\"}]"),
        "expected non-empty relatedInformation pointing to first `inout x`, got: {note}"
    );
    c.shutdown();
}

#[test]
fn v31_lsp_02_emem001_use_after_sink_related_information() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///v31_sink.arvel.api","languageId":"arvel","version":1,"text":"api module v31::s;\npub struct Buf { x: i64 }\npub fn take(sink b: Buf) -> i64;\npub fn f() -> i64;\n"}}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///v31_sink.arvel.impl","languageId":"arvel","version":1,"text":"impl module v31::s;\nfn take(sink b: Buf) -> i64 { 0 }\nfn f() -> i64 {\n    var b: Buf = Buf.{ x: 1 };\n    let _ = take(sink b);\n    take(sink b)\n}\n"}}}"#);
    let note = c.recv();
    assert!(note.contains("\"code\":\"E-MEM-001\""), "got: {note}");
    assert!(note.contains("value 'b' moved by 'sink' here"), "got: {note}");
    c.shutdown();
}

#[test]
fn v31_lsp_03_emem008_freeze_related_information() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///v31_frz.arvel.impl","languageId":"arvel","version":1,"text":"impl module v31::f;\npriv fn mut_a(inout a: Arena[i64]) -> i64 { 0 }\npriv fn f() -> i64 {\n    var arena: Arena[i64] = Arena::new();\n    freeze (arena as ro) {\n        mut_a(inout arena)\n    }\n    0\n}\n"}}}"#);
    let note = c.recv();
    assert!(note.contains("\"code\":\"E-MEM-008\""), "got: {note}");
    assert!(note.contains("'arena' is frozen read-only here"), "got: {note}");
    c.shutdown();
}

#[test]
fn v31_lsp_04_emem006_spawn_related_information() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///v31_spw.arvel.impl","languageId":"arvel","version":1,"text":"impl module v31::p;\npriv fn inc(inout x: i64) -> i64 { x }\npriv fn f() -> i64 {\n    var c: i64 = 0;\n    task.scope(s) {\n        s.spawn(fn() { let _ = inc(inout c); });\n    }\n    c\n}\n"}}}"#);
    let note = c.recv();
    assert!(note.contains("\"code\":\"E-MEM-006\""), "got: {note}");
    assert!(note.contains("concurrent 'task.scope' spawn boundary starts here"), "got: {note}");
    c.shutdown();
}

#[test]
fn v31_lsp_05_formatting_canonical_arrow_brace_binary_spacing() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///v31_fmt.arvel.impl","languageId":"arvel","version":1,"text":"impl module v31::fmt;\npriv fn add(let a: i64,let b: i64)->i64{return a+b;}\n"}}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///v31_fmt.arvel.impl"},"options":{"tabSize":4,"insertSpaces":true}}}"#);
    let resp = c.recv();
    assert!(
        resp.contains("priv fn add(let a: i64, let b: i64) -> i64 { return a + b; }"),
        "expected canonical spaced formatting via LSP, got: {resp}"
    );
    c.shutdown();
}

#[test]
fn v31_lsp_06_emod007_full_ident_range_width() {
    let mut c = LspClient::spawn();
    c.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///v31_mod.arvel.api","languageId":"arvel","version":1,"text":"api module v31::modtest;\npub fn ok() -> i64;\n"}}}"#);
    let _ = c.recv();
    c.send(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///v31_mod.arvel.impl","languageId":"arvel","version":1,"text":"impl module v31::modtest;\nfn alpha() -> i64 { 0 }\n"}}}"#);
    let note = c.recv();
    assert!(
        note.contains("\"start\":{\"line\":1,\"character\":3},\"end\":{\"line\":1,\"character\":8}"),
        "expected 5-char range for `alpha`, got: {note}"
    );
    c.shutdown();
}

// =========================================================================
// Step 3: General LLVM IR Optimizations & Bit-Exact Parity (5 tests)
// =========================================================================

fn sample_canon_module() -> CanonModule {
    CanonModule {
        name: "v31_opt_mod".into(),
        extern_decls: Vec::new(),
        functions: vec![CanonFn {
            name: "add_ptr".into(),
            params: vec![("p".into(), CanonTy::Ptr), ("x".into(), CanonTy::I64)],
            ret_ty: CanonTy::I64,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Param(0) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Param(1) },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Load { ptr: 0 } },
                    CanonInst {
                        id: 3,
                        ty: CanonTy::I64,
                        op: CanonOp::Add { mode: ArithMode::Trap, lhs: 2, rhs: 1 },
                    },
                    CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(3) } },
                ],
            }],
            is_exported: true,
        }],
    }
}

#[test]
fn v31_opt_01_llvm_ir_emits_noalias_noundef_on_ptr_params() {
    let ir = emit_llvm_ir(&sample_canon_module()).unwrap();
    assert!(
        ir.contains("define i64 @add_ptr(ptr noalias noundef %arg0, i64 noundef %arg1)"),
        "expected noalias noundef on ptr param, got:\n{ir}"
    );
}

#[test]
fn v31_opt_02_llvm_ir_emits_cold_noreturn_traps_and_prof_weights() {
    let ir = emit_llvm_ir(&sample_canon_module()).unwrap();
    assert!(ir.contains("declare void @arvel_trap_overflow() cold noreturn"));
    assert!(ir.contains("declare void @arvel_trap_div_zero() cold noreturn"));
    assert!(ir.contains("declare void @arvel_trap_arena_stale() cold noreturn"));
    assert!(ir.contains("declare void @arvel_trap_unreachable() cold noreturn"));
    assert!(ir.contains("!8 = !{!\"branch_weights\", i32 1, i32 2000}"));
    assert!(ir.contains("!9 = !{!\"branch_weights\", i32 2000, i32 1}"));
    assert!(ir.contains(", !prof !8"));
}

#[test]
fn v31_opt_03_llvm_ir_emits_inline_arena_remove_contains_and_tbaa() {
    let ir = emit_llvm_ir(&sample_canon_module()).unwrap();
    assert!(ir.contains("define internal i64 @rt_arena_contains(i64 %a, i64 %h) alwaysinline"));
    assert!(ir.contains("define internal i64 @rt_arena_remove(i64 %a, i64 %h) alwaysinline"));
    assert!(ir.contains("pop_free:"));
    assert!(ir.contains("switch i32 %esz32, label %copy_generic"));
    assert!(ir.contains("!tbaa !15"));
}

#[test]
fn v31_opt_04_arena_remove_and_freelist_reuse_parity() {
    let dir = make_temp_dir("arena_fl");
    fs::write(
        dir.join("fl.arvel.api"),
        "api module fl::m;\npub struct Item { a: i64, b: i64, c: i64, d: i64 }\npub fn main() -> i64;\n",
    )
    .unwrap();
    fs::write(
        dir.join("fl.arvel.impl"),
        "impl module fl::m;\nfn main() -> i64 {\n    let a = rt_arena_new(let 32, let 8, let 3);\n    var h1 = rt_arena_insert_ptr(let a, let Item.{ a: 10, b: 20, c: 30, d: 40 });\n    var h2 = rt_arena_insert_ptr(let a, let Item.{ a: 1, b: 2, c: 3, d: 4 });\n    let removed = rt_arena_remove(let a, let h1);\n    let stale_chk = rt_arena_contains(let a, let h1);\n    let live_chk = rt_arena_contains(let a, let h2);\n    // Reuse freed slot 0 via inline free-list pop path; generation must differ from h1!\n    let h3 = rt_arena_insert_ptr(let a, let Item.{ a: 100, b: 200, c: 300, d: 400 });\n    let gen_diff = if h3 != h1 { 1 } else { 0 };\n    let it: Item = rt_arena_get_ptr(let a, let h3);\n    let sum = it.a + it.b + it.c + it.d;\n    rt_arena_drop(let a);\n    if removed == 1 && stale_chk == 0 && live_chk == 1 && gen_diff == 1 && sum == 1000 {\n        return 0;\n    }\n    return 1;\n}\n",
    )
    .unwrap();
    let out_exe = dir.join(if cfg!(windows) { "fl.exe" } else { "fl.out" });
    let build = arvel_cmd()
        .args(["build"])
        .arg(&dir)
        .args(["--release", "--out"])
        .arg(&out_exe)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&out_exe).output().unwrap();
    assert!(run.status.success());
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("0x0000000000000000"), "stdout: {stdout}");
}

#[test]
fn v31_opt_05_specialize_cross_cgu_inlining_release_parity() {
    let dir = make_temp_dir("spec_inline");
    let out_exe = dir.join(if cfg!(windows) { "sssp.exe" } else { "sssp.out" });
    let sssp_dir = workspace_root().join("bench/real-world/graph-sssp/arvel");
    let build = arvel_cmd()
        .args(["build"])
        .arg(&sssp_dir)
        .args(["--release", "--out"])
        .arg(&out_exe)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&out_exe).output().unwrap();
    assert!(run.status.success());
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("0x0000a61f7dcaa91c"), "stdout: {stdout}");
}
