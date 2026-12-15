//! Golden Snapshot Tests for Rust/Elm-Grade Multi-Line Human & JSON Diagnostics (18 tests).

use arvel_base::{DiagCode, Diagnostic, FileId, Span};
use arvel_diag::{ColorMode, ErrorFormat, RichDiagnostic, SourceMap, default_help_for, render, render_human, render_json};

fn mk_sm(path: &str, src: &str) -> (FileId, SourceMap) {
    let fid = FileId::new(1);
    let mut sm = SourceMap::new();
    sm.add_file(fid, path, src);
    (fid, sm)
}

#[test]
fn diag_01_e_mem_003_aliasing_inout_with_secondary_span() {
    let src = "impl module app::m;\nfn main() -> i64 {\n    var a: i64 = 1;\n    swap(inout a, inout a);\n    a\n}\n";
    let (fid, sm) = mk_sm("src/main.arvel.impl", src);
    let first = src.find("inout a").unwrap() as u32;
    let second = src.rfind("inout a").unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(
        DiagCode::EMem003,
        Span::new(fid, second, second + 7),
        "conflicting exclusive `inout` borrow of `a`",
    ))
    .with_primary_label("second exclusive `inout` borrow occurs here")
    .with_secondary(Span::new(fid, first, first + 7), "first exclusive `inout` borrow occurs here");

    let rendered = render_human(&rd, &sm, ColorMode::Never);
    assert!(rendered.contains("error[E-MEM-003]: conflicting exclusive `inout` borrow of `a`"));
    assert!(rendered.contains("--> src/main.arvel.impl:4:19"));
    assert!(rendered.contains("4 |     swap(inout a, inout a);"));
    assert!(rendered.contains("^^^^^^^ second exclusive `inout` borrow occurs here"));
    assert!(rendered.contains("------- first exclusive `inout` borrow occurs here"));
    assert!(rendered.contains("= help: pass disjoint fields"));
}

#[test]
fn diag_02_e_mem_008_mutate_frozen_arena_cross_line_secondary() {
    let src = "impl module app::a;\nfn bad(inout a: Arena[i64]) {\n    freeze (a as ro) {\n        rt_arena_insert4(a, 1, 2, 3, 4);\n    }\n}\n";
    let (fid, sm) = mk_sm("src/arena.arvel.impl", src);
    let frz = src.find("freeze (a as ro)").unwrap() as u32;
    let mut_call = src.find("rt_arena_insert4").unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(
        DiagCode::EMem008,
        Span::new(fid, mut_call, mut_call + 16),
        "cannot mutate frozen arena `a` inside `freeze` region",
    ))
    .with_primary_label("mutation attempted here")
    .with_secondary(Span::new(fid, frz, frz + 16), "arena `a` was frozen here");

    let rendered = render_human(&rd, &sm, ColorMode::Never);
    assert!(rendered.contains("error[E-MEM-008]: cannot mutate frozen arena `a`"));
    assert!(rendered.contains("--> src/arena.arvel.impl:4:9"));
    assert!(rendered.contains("::: src/arena.arvel.impl:3:5"));
    assert!(rendered.contains("3 |     freeze (a as ro) {"));
    assert!(rendered.contains("arena `a` was frozen here"));
    assert!(rendered.contains("= help: perform arena mutations outside"));
}

#[test]
fn diag_03_e_mem_001_use_after_sink_secondary() {
    let src = "fn f(sink x: Box) -> i64 {\n    consume(sink x);\n    x.val\n}\n";
    let (fid, sm) = mk_sm("src/move.arvel.impl", src);
    let mv = src.find("sink x").unwrap() as u32;
    let use_ = src.find("x.val").unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(
        DiagCode::EMem001,
        Span::new(fid, use_, use_ + 1),
        "use of moved value `x` after `sink`",
    ))
    .with_secondary(Span::new(fid, mv, mv + 6), "value moved here");
    let rendered = render_human(&rd, &sm, ColorMode::Never);
    assert!(rendered.contains("error[E-MEM-001]"));
    assert!(rendered.contains("src/move.arvel.impl:3:5"));
    assert!(rendered.contains("value moved here"));
}

#[test]
fn diag_04_e_syn_001_braceless_if() {
    let src = "fn f() -> i64 { if x == 1 return 1; }\n";
    let (fid, sm) = mk_sm("src/syn.arvel.impl", src);
    let pos = src.find("return").unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::ESyn001, Span::new(fid, pos, pos + 6), "expected `{` after `if` condition"));
    let out = render_human(&rd, &sm, ColorMode::Never);
    assert!(out.contains("error[E-SYN-001]"));
    assert!(out.contains("ARVEL forbids braceless control flow"));
}

#[test]
fn diag_05_e_syn_002_angle_bracket_generics() {
    let src = "pub fn id<T>(let x: T) -> T;\n";
    let (fid, sm) = mk_sm("src/gen.arvel.api", src);
    let pos = src.find("<T>").unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::ESyn002, Span::new(fid, pos, pos + 3), "angle-bracket generics `<T>` are forbidden"));
    let out = render_human(&rd, &sm, ColorMode::Never);
    assert!(out.contains("error[E-SYN-002]"));
    assert!(out.contains("use square brackets `[T]`"));
}

#[test]
fn diag_06_e_syn_004_wildcard_import() {
    let src = "import std::io::*;\n";
    let (fid, sm) = mk_sm("src/imp.arvel.impl", src);
    let pos = src.find('*').unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::ESyn004, Span::new(fid, pos, pos + 1), "wildcard imports are forbidden"));
    let out = render_human(&rd, &sm, ColorMode::Never);
    assert!(out.contains("error[E-SYN-004]"));
    assert!(out.contains("import symbols explicitly"));
}

#[test]
fn diag_07_e_mod_001_impl_import_firewall() {
    let src = "import app::secret.impl;\n";
    let (fid, sm) = mk_sm("src/b.arvel.impl", src);
    let pos = src.find(".impl").unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::EMod001, Span::new(fid, pos, pos + 5), "cannot import `.arvel.impl` file"));
    let out = render_human(&rd, &sm, ColorMode::Never);
    assert!(out.contains("error[E-MOD-001]"));
    assert!(out.contains(".arvel.api"));
}

#[test]
fn diag_08_warning_w_mem_001_severity() {
    let src = "pub struct Node { pub next: Option[Shared[Node]] }\n";
    let (fid, sm) = mk_sm("src/cyc.arvel.api", src);
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::WMem001, Span::new(fid, 11, 15), "potential strong Shared[T] cycle"));
    let out = render_human(&rd, &sm, ColorMode::Never);
    assert!(out.starts_with("warning[W-MEM-001]:"));
    assert!(out.contains("Weak[T]"));
}

#[test]
fn diag_09_ansi_color_always_vs_never() {
    let src = "fn f() {}\n";
    let (fid, sm) = mk_sm("src/c.arvel.impl", src);
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::ESyn003, Span::new(fid, 0, 2), "test"));
    let colored = render_human(&rd, &sm, ColorMode::Always);
    let plain = render_human(&rd, &sm, ColorMode::Never);
    assert!(colored.contains("\x1b[1;31m"));
    assert!(!plain.contains("\x1b["));
}

#[test]
fn diag_10_json_schema_primary_and_secondary() {
    let src = "fn main() -> i64 {\n    swap(inout a, inout a);\n}\n";
    let (fid, sm) = mk_sm("src/main.arvel.impl", src);
    let p1 = src.find("inout a").unwrap() as u32;
    let p2 = src.rfind("inout a").unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(
        DiagCode::EMem003,
        Span::new(fid, p2, p2 + 7),
        "conflicting \"inout\" borrow",
    ))
    .with_secondary(Span::new(fid, p1, p1 + 7), "first borrow")
    .with_note("Law of Exclusivity");

    let j = render_json(&rd, &sm);
    assert!(j.starts_with('{') && j.ends_with('}'));
    assert!(j.contains("\"severity\":\"error\""));
    assert!(j.contains("\"code\":\"E-MEM-003\""));
    assert!(j.contains("\"message\":\"conflicting \\\"inout\\\" borrow\""));
    assert!(j.contains("\"file\":\"src/main.arvel.impl\""));
    assert!(j.contains("\"line\":2,\"col\":19"));
    assert!(j.contains("\"secondary\":[{\"file\":\"src/main.arvel.impl\",\"line\":2,\"col\":10"));
    assert!(j.contains("\"note\":\"Law of Exclusivity\""));
    assert!(j.contains("\"help\":"));
}

#[test]
fn diag_11_json_warning_severity() {
    let src = "pub struct N { pub s: Shared[N] }\n";
    let (fid, sm) = mk_sm("a.arvel.api", src);
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::WMem001, Span::new(fid, 11, 12), "cycle"));
    let j = render_json(&rd, &sm);
    assert!(j.contains("\"severity\":\"warning\""));
    assert!(j.contains("\"code\":\"W-MEM-001\""));
}

#[test]
fn diag_12_render_dispatch_human_and_json() {
    let src = "fn x() {}\n";
    let (fid, sm) = mk_sm("x.arvel.impl", src);
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::ESyn005, Span::new(fid, 0, 2), "missing type"));
    let h = render(&rd, &sm, ErrorFormat::Human, ColorMode::Never);
    let j = render(&rd, &sm, ErrorFormat::Json, ColorMode::Never);
    assert!(h.contains("error[E-SYN-005]"));
    assert!(j.contains("\"code\":\"E-SYN-005\""));
}

#[test]
fn diag_13_crlf_line_endings_stripped_cleanly() {
    let src = "line1\r\nfn bad(let x) -> i64 {}\r\n";
    let (fid, sm) = mk_sm("win.arvel.impl", src);
    let pos = src.find("let x").unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::ESyn005, Span::new(fid, pos, pos + 5), "missing type"));
    let out = render_human(&rd, &sm, ColorMode::Never);
    assert!(!out.contains('\r'));
    assert!(out.contains("--> win.arvel.impl:2:8"));
}

#[test]
fn diag_14_unknown_file_id_does_not_panic() {
    let sm = SourceMap::new();
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::EMem009, Span::new(FileId::new(99), 0, 4), "Shared forbidden"));
    let h = render_human(&rd, &sm, ColorMode::Never);
    let j = render_json(&rd, &sm);
    assert!(h.contains("error[E-MEM-009]"));
    assert!(j.contains("\"file\":\"<unknown>\""));
}

#[test]
fn diag_15_note_and_custom_help_rendered() {
    let src = "fn f() {}\n";
    let (fid, sm) = mk_sm("n.arvel.impl", src);
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::EMem006, Span::new(fid, 0, 2), "data race"))
        .with_note("task.scope forbids inout captures")
        .with_help("use freeze (a as ro)");
    let out = render_human(&rd, &sm, ColorMode::Never);
    assert!(out.contains(" = note: task.scope forbids inout captures"));
    assert!(out.contains(" = help: use freeze (a as ro)"));
}

#[test]
fn diag_16_all_canonical_codes_have_actionable_help() {
    let all = [
        DiagCode::ESyn001, DiagCode::ESyn002, DiagCode::ESyn003, DiagCode::ESyn004, DiagCode::ESyn005, DiagCode::ESyn006,
        DiagCode::EMod001, DiagCode::EMod002, DiagCode::EMod003, DiagCode::EMod004, DiagCode::EMod005, DiagCode::EMod006, DiagCode::EMod007,
        DiagCode::ERes001, DiagCode::EConst001, DiagCode::EConst002, DiagCode::EDrv001, DiagCode::EDrv002,
        DiagCode::ETyp001, DiagCode::ETyp002, DiagCode::ETyp003, DiagCode::ETyp004,
        DiagCode::EMem001, DiagCode::EMem002, DiagCode::EMem003, DiagCode::EMem004, DiagCode::EMem005,
        DiagCode::EMem006, DiagCode::EMem007, DiagCode::EMem008, DiagCode::EMem009, DiagCode::EMem010, DiagCode::WMem001,
    ];
    for c in all {
        assert!(default_help_for(c).is_some(), "missing help hint for {c}");
    }
}

#[test]
fn diag_17_multiline_gutter_alignment() {
    let mut src = String::new();
    for i in 1..=12 {
        src.push_str(&format!("let v{i}: i64 = {i};\n"));
    }
    let (fid, sm) = mk_sm("big.arvel.impl", &src);
    let pos = src.find("v12").unwrap() as u32;
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::ETyp002, Span::new(fid, pos, pos + 3), "type needed"));
    let out = render_human(&rd, &sm, ColorMode::Never);
    assert!(out.contains("12 | let v12: i64 = 12;"));
    assert!(out.contains("--> big.arvel.impl:12:5"));
}

#[test]
fn diag_18_e_mem_010_denied_shared_cycle_help() {
    let src = "@deny(shared_cycles)\npub struct C { pub n: Option[Shared[C]] }\n";
    let (fid, sm) = mk_sm("c.arvel.api", src);
    let rd = RichDiagnostic::from_diag(Diagnostic::new(DiagCode::EMem010, Span::new(fid, 32, 33), "denied cycle"));
    let out = render_human(&rd, &sm, ColorMode::Never);
    assert!(out.contains("error[E-MEM-010]"));
    assert!(out.contains("Weak[T]"));
}
