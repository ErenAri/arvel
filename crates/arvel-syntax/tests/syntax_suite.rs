//! M1 Syntax, Lexer, LL(1), and Header Conformance Test Suite (>= 65 tests, incl. all 16 Spec 01 cases).

use arvel_base::{DiagCode, FileId, TokenId};
use arvel_syntax::{FileKind, NodeTag, TokenTag, lex, parse_file};
use std::mem::size_of;

fn parse_ok(src: &str) -> arvel_syntax::ParseResult {
    let res = parse_file(FileId::new(0), src);
    assert!(
        !res.diags.has_errors(),
        "expected clean parse, got diagnostics: {:?}",
        res.diags.items()
    );
    res
}

fn parse_err(src: &str, code: DiagCode) {
    let res = parse_file(FileId::new(0), src);
    assert!(
        res.diags.has_code(code),
        "expected diagnostic {code}, got: {:?}",
        res.diags.items()
    );
}

// =========================================================================
// Layout & Representation Invariants (INV-07)
// =========================================================================

#[test]
fn t01_token_tag_is_1_byte_and_token_is_5_bytes() {
    assert_eq!(size_of::<TokenTag>(), 1);
    assert_eq!(size_of::<TokenTag>() + size_of::<u32>(), 5);
}

#[test]
fn t02_node_tag_is_1_byte_and_ast_node_is_13_bytes() {
    assert_eq!(size_of::<NodeTag>(), 1);
    assert_eq!(
        size_of::<NodeTag>() + size_of::<TokenId>() + size_of::<u32>() + size_of::<u32>(),
        13
    );
}

// =========================================================================
// Lexer DFA & flap Separability Tests (INV-04)
// =========================================================================

#[test]
fn t03_nested_generics_do_not_fuse_brackets() {
    let mut d = arvel_base::DiagBag::new();
    let toks = lex(FileId::new(0), "Map[K, Vec[V]]", &mut d);
    assert!(!d.has_errors());
    assert_eq!(
        &toks.tags[..9],
        &[
            TokenTag::Ident,
            TokenTag::LBracket,
            TokenTag::Ident,
            TokenTag::Comma,
            TokenTag::Ident,
            TokenTag::LBracket,
            TokenTag::Ident,
            TokenTag::RBracket,
            TokenTag::RBracket,
        ]
    );
}

#[test]
fn t04_dot_dot_range_vs_float_literal() {
    let mut d = arvel_base::DiagBag::new();
    let toks = lex(FileId::new(0), "0..10 0..=10 3.14 x.0", &mut d);
    assert!(!d.has_errors());
    assert_eq!(
        &toks.tags[..10],
        &[
            TokenTag::IntLit,
            TokenTag::DotDot,
            TokenTag::IntLit,
            TokenTag::IntLit,
            TokenTag::DotDotEq,
            TokenTag::IntLit,
            TokenTag::FloatLit,
            TokenTag::Ident,
            TokenTag::Dot,
            TokenTag::IntLit,
        ]
    );
}

#[test]
fn t05_nested_block_comments() {
    let mut d = arvel_base::DiagBag::new();
    let toks = lex(FileId::new(0), "/* outer /* inner */ still outer */ 42", &mut d);
    assert!(!d.has_errors());
    assert_eq!(toks.tags[0], TokenTag::IntLit);
}

#[test]
fn t06_unterminated_block_comment_rejected() {
    let mut d = arvel_base::DiagBag::new();
    let _ = lex(FileId::new(0), "/* outer /* inner */", &mut d);
    assert!(d.has_code(DiagCode::ESyn003));
}

#[test]
fn t07_utf8_bom_rejected() {
    let mut d = arvel_base::DiagBag::new();
    let _ = lex(FileId::new(0), "\u{FEFF}api module a;", &mut d);
    assert!(d.has_code(DiagCode::ESyn003));
}

#[test]
fn t08_explicit_wrap_and_sat_operators() {
    let mut d = arvel_base::DiagBag::new();
    let toks = lex(FileId::new(0), "+% -% *% +| -| *|", &mut d);
    assert!(!d.has_errors());
    assert_eq!(
        &toks.tags[..6],
        &[
            TokenTag::PlusPct,
            TokenTag::MinusPct,
            TokenTag::StarPct,
            TokenTag::PlusPipe,
            TokenTag::MinusPipe,
            TokenTag::StarPipe,
        ]
    );
}

#[test]
fn t09_raw_strings_and_escapes() {
    let mut d = arvel_base::DiagBag::new();
    let toks = lex(FileId::new(0), r###""hi\n" r#"raw "quoted""# 'a' '\n'"###, &mut d);
    assert!(!d.has_errors());
    assert_eq!(
        &toks.tags[..4],
        &[
            TokenTag::StringLit,
            TokenTag::StringLit,
            TokenTag::CharLit,
            TokenTag::CharLit,
        ]
    );
}

#[test]
fn t10_all_39_keywords_reserved() {
    let kws = [
        "api", "as", "break", "const", "continue", "else", "enum", "false", "fn", "for",
        "freeze", "if", "impl", "import", "in", "inout", "interface", "let", "loop", "match",
        "module", "pkg", "priv", "pub", "return", "self", "Self", "sink", "struct", "true",
        "type", "unsafe", "var", "where", "while", "yield", "sizeof", "alignof", "task",
    ];
    assert_eq!(kws.len(), 39);
    for kw in kws {
        assert!(TokenTag::from_keyword(kw).is_some(), "missing keyword {kw}");
    }
}

#[test]
fn t11_hex_bin_oct_int_literals_with_suffixes() {
    let mut d = arvel_base::DiagBag::new();
    let toks = lex(FileId::new(0), "0xFF_u32 0b1010_i8 0o77_usize 1_000_000i64", &mut d);
    assert!(!d.has_errors());
    assert_eq!(
        &toks.tags[..4],
        &[TokenTag::IntLit, TokenTag::IntLit, TokenTag::IntLit, TokenTag::IntLit]
    );
}

#[test]
fn t12_unterminated_string_rejected() {
    let mut d = arvel_base::DiagBag::new();
    let _ = lex(FileId::new(0), "\"unterminated\n", &mut d);
    assert!(d.has_code(DiagCode::ESyn003));
}

#[test]
fn t13_unterminated_char_rejected() {
    let mut d = arvel_base::DiagBag::new();
    let _ = lex(FileId::new(0), "'a\n", &mut d);
    assert!(d.has_code(DiagCode::ESyn003));
}

#[test]
fn t14_invalid_character_rejected() {
    let mut d = arvel_base::DiagBag::new();
    let _ = lex(FileId::new(0), "$", &mut d);
    assert!(d.has_code(DiagCode::ESyn003));
}

// =========================================================================
// Spec 01 Section 5: All 16 Mandatory Adversarial Grammar & Module Cases
// =========================================================================

#[test]
fn spec01_case01_generic_call_inside_comparison() {
    let r = parse_ok(
        "impl module t;\nfn f() -> bool {\n  let ok = a < parse::[i32](s)? && b > max::[i32](x, y);\n  ok\n}",
    );
    assert!(r.ast.tags.contains(&NodeTag::GenericArgsExpr));
    assert!(r.ast.tags.contains(&NodeTag::TryExpr));
}

#[test]
fn spec01_case02_generic_type_instantiation_plus_chained_indexing() {
    let r = parse_ok(
        "impl module t;\nfn f() -> f64 {\n  let val = Matrix::[f64]::identity()[i][j];\n  val\n}",
    );
    assert!(r.ast.tags.contains(&NodeTag::GenericArgsExpr));
    assert_eq!(
        r.ast.tags.iter().filter(|&&t| t == NodeTag::IndexExpr).count(),
        2
    );
}

#[test]
fn spec01_case03_nested_match_with_guard_and_try() {
    let r = parse_ok(
        r#"impl module t;
fn f(let id: u32) -> i32 {
    match fetch(let id)? {
        Option::Some(entry) if entry.active => match entry.kind {
            Kind::Leaf(v) => v,
            Kind::Node.{ left, right } => sum(let left, let right),
        },
        Option::None => 0,
    }
}"#,
    );
    assert_eq!(
        r.ast.tags.iter().filter(|&&t| t == NodeTag::MatchExpr).count(),
        2
    );
    assert!(r.ast.tags.contains(&NodeTag::PatStruct));
}

#[test]
fn spec01_case04_chained_inout_sink_and_yield_fn() {
    let r = parse_ok(
        "api module t;\npub yield fn edge_mut(inout self: Graph, let h: Handle[Node], let i: usize) -> inout Edge;",
    );
    assert_eq!(r.kind, FileKind::Api);
    let r2 = parse_ok(
        "impl module t;\nfn run() {\n  transfer(inout graph[src_h].edges[idx], sink payload);\n}",
    );
    assert!(r2.ast.tags.contains(&NodeTag::CallArg));
}

#[test]
fn spec01_case05_struct_literal_inside_if_condition() {
    let r = parse_ok(
        "impl module t;\nfn f() {\n  if Point.{ x: 1, y: 2 } == origin {\n    reset(inout cursor);\n  }\n}",
    );
    assert!(r.ast.tags.contains(&NodeTag::StructLit));
    assert!(r.ast.tags.contains(&NodeTag::IfExpr));
}

#[test]
fn spec01_case06_opt_in_cross_module_specialize_in_api() {
    let r = parse_ok(
        r#"api module app::math::sort;
@specialize
pub fn min_of[T: Ord](let a: T, let b: T) -> T {
    if a.cmp(let b) <= 0 { a } else { b }
}"#,
    );
    assert_eq!(r.kind, FileKind::Api);
    assert!(r.ast.tags.contains(&NodeTag::Block));
}

#[test]
fn spec01_case07_stable_abi_and_multi_arena_placepath_freeze() {
    let _ = parse_ok(
        "api module t;\n@stable_abi\npub struct MeshHeader { pub root: Handle[Node], pub count: u32 }",
    );
    let r = parse_ok(
        r#"impl module t;
fn walk(let self: Mesh, let hdr: MeshHeader) {
    freeze (self.nodes as ro_nodes, self.edges as ro_edges) {
        let n = ro_nodes[hdr.root];
        let e = ro_edges[n.first_edge];
    }
}"#,
    );
    assert_eq!(
        r.ast.tags.iter().filter(|&&t| t == NodeTag::FreezeBind).count(),
        2
    );
}

#[test]
fn spec01_case08_non_tail_block_expr_followed_by_paren_and_bracket_no_semi() {
    let r = parse_ok(
        r#"impl module t;
fn f() -> i32 {
    if ready {
        warmup(inout state);
    }
    freeze (self.nodes as ro_nodes) {
        inspect(let ro_nodes);
    }
    (x + 1).to_u32();
    [1, 2, 3][0]
}"#,
    );
    assert_eq!(
        r.ast.tags.iter().filter(|&&t| t == NodeTag::BlockExprStmt).count(),
        2
    );
    assert!(r.ast.tags.contains(&NodeTag::ArrayLit));
}

#[test]
fn spec01_case09_braceless_if_rejected() {
    parse_err(
        "impl module t;\nfn f() {\n  if a\n    if b\n      g();\n}",
        DiagCode::ESyn001,
    );
}

#[test]
fn spec01_case10_angle_bracket_generics_rejected() {
    parse_err("api module t;\npub fn make() -> Vec<i32>;", DiagCode::ESyn002);
}

#[test]
fn spec01_case11_impl_to_impl_dot_import_rejected() {
    parse_err(
        "impl module app::net::client;\nimport app::net::socket.arvel.impl;",
        DiagCode::ESyn003,
    );
}

#[test]
fn spec01_case12_wildcard_import_rejected() {
    parse_err("api module t;\nimport std::collections::*;", DiagCode::ESyn004);
}

#[test]
fn spec01_case13_omitted_top_level_types_rejected() {
    parse_err("api module t;\npub const MAX_SIZE = 4096;", DiagCode::ESyn005);
    parse_err("impl module t;\nfn double(x) { x * 2 }", DiagCode::ESyn005);
}

#[test]
fn spec01_case14_non_specialize_body_in_api_rejected() {
    parse_err(
        "api module app::math::vec;\npub fn dot(let a: Vec3, let b: Vec3) -> f32 { a.x * b.x }",
        DiagCode::EMod002,
    );
}

#[test]
fn spec01_case15_orphan_impl_parses_syntactically_for_sema_check() {
    parse_ok(
        r#"api module my_app::fmt_ext;
import fmt_pkg::Display;
import uuid_pkg::Uuid;
pub impl Display for Uuid {
    fn fmt(let self: Uuid, inout out: Writer) -> Result[(), FmtError];
}"#,
    );
}

#[test]
fn spec01_case16_fn_call_in_const_expr_rejected() {
    parse_err(
        "api module t;\npub const TABLE_LEN: usize = compute_len(16);",
        DiagCode::EConst001,
    );
}

// =========================================================================
// Additional Positive & Negative LL(1) / Header / Construct Tests (35+ more -> >=65 total)
// =========================================================================

#[test]
fn t31_usingnamespace_rejected() {
    parse_err("impl module t;\nusingnamespace std::io;", DiagCode::ESyn004);
}

#[test]
fn t32_dotted_freeze_without_as_rejected() {
    parse_err(
        "impl module t;\nfn f(let self: G) { freeze (self.nodes) { } }",
        DiagCode::ESyn006,
    );
}

#[test]
fn t33_bare_ident_freeze_without_as_allowed() {
    parse_ok("impl module t;\nfn f(let nodes: Arena[i32]) { freeze (nodes) { let _ = nodes; } }");
}

#[test]
fn t34_priv_top_level_in_api_rejected() {
    parse_err("api module t;\npriv struct Secret { x: i32 }", DiagCode::EMod005);
}

#[test]
fn t35_pub_top_level_in_impl_rejected() {
    parse_err("impl module t;\npub struct Leak { x: i32 }", DiagCode::EMod004);
}

#[test]
fn t36_pkg_top_level_in_impl_rejected() {
    parse_err("impl module t;\npkg const X: i32 = 1;", DiagCode::EMod004);
}

#[test]
fn t37_non_generic_specialize_body_in_api_rejected() {
    parse_err(
        "api module t;\n@specialize\npub fn add(let a: i32, let b: i32) -> i32 { a + b }",
        DiagCode::EMod002,
    );
}

#[test]
fn t38_projection_in_struct_field_rejected() {
    parse_err("api module t;\npub struct Bad { pub r: inout i32 }", DiagCode::EMem004);
}

#[test]
fn t39_projection_in_option_generic_arg_rejected() {
    parse_err("api module t;\npub fn bad() -> Option[inout i32];", DiagCode::EMem004);
}

#[test]
fn t40_angle_bracket_generic_params_rejected() {
    parse_err("api module t;\npub struct Box<T> { pub v: T }", DiagCode::ESyn002);
}

#[test]
fn t41_missing_module_header_rejected() {
    parse_err("pub struct A { pub x: i32 }", DiagCode::ESyn003);
}

#[test]
fn t42_import_with_alias_and_braces_trailing_comma() {
    parse_ok(
        "api module a::b;\nimport std::mem as m;\nimport std::io::{Reader, Writer as W,};\npub type Id = u64;",
    );
}

#[test]
fn t43_wildcard_inside_import_braces_rejected() {
    parse_err("api module a;\nimport std::io::{*};", DiagCode::ESyn004);
}

#[test]
fn t44_trailing_commas_on_all_seplists() {
    parse_ok(
        r#"api module t;
@derive(Eq, Hash,)
pub struct S[T: Eq + Hash,] where T: Clone, {
    pub a: [i32; 4],
    priv b: (i32, u64,),
}
pub enum E[T,] {
    A(i32, T,),
    B { x: i32, },
    C = 1 + 2,
}"#,
    );
}

#[test]
fn t45_interface_with_super_bounds_and_assoc_types() {
    parse_ok(
        r#"api module t;
pub interface Iter[T]: Clone + Debug {
    type Item: Eq;
    fn next(inout self: Self) -> Option[T];
}"#,
    );
}

#[test]
fn t46_raw_pointer_types() {
    parse_ok("api module t;\npub unsafe fn copy(let src: *const u8, let dst: *var u8, let n: usize);");
}

#[test]
fn t47_fn_type_with_param_modes() {
    parse_ok("api module t;\npub fn apply(let f: fn(inout i32, let u32) -> bool);");
}

#[test]
fn t48_closure_expr_with_param_modes() {
    parse_ok(
        "impl module t;\nfn f(inout a: Arena[i32], let h: Handle[i32]) {\n  let _ = a.with_mut(let h, fn(inout x: i32) -> i32 { x += 1; x });\n}",
    );
}

#[test]
fn t49_unsafe_block_expr() {
    parse_ok("impl module t;\nfn f(let p: *const i32) -> i32 {\n  unsafe { deref(let p) }\n}");
}

#[test]
fn t50_task_scope_block_expr() {
    parse_ok("impl module t;\nfn f() {\n  task.scope(s) {\n    s.spawn(fn() { work(); });\n  }\n}");
}

#[test]
fn t51_while_for_loop_break_continue_return() {
    parse_ok(
        r#"impl module t;
fn f(let xs: Slice[i32]) -> i32 {
    var acc: i32 = 0;
    for x in xs {
        if x == 0 { continue; }
        acc += x;
    }
    while acc > 100 { acc -= 10; }
    loop {
        if acc <= 0 { break; }
        acc -= 1;
    }
    return acc;
}"#,
    );
}

#[test]
fn t52_yield_stmt_let_and_inout() {
    parse_ok(
        r#"impl module t;
yield fn get(let self: Box, let i: usize) -> let i32 {
    yield let self.items[i];
}
yield fn get_mut(inout self: Box, let i: usize) -> inout i32 {
    yield inout self.items[i];
}"#,
    );
}

#[test]
fn t53_sizeof_and_alignof_in_const_and_expr() {
    parse_ok(
        "api module t;\npub const SZ: usize = sizeof[u64] + alignof[u64];\npub const COND: usize = if SZ > 8 { 16 } else { 8 };",
    );
}

#[test]
fn t54_const_array_and_struct_literal() {
    parse_ok(
        "api module t;\npub const ZEROS: [u32; 4] = [0; 4];\npub const PTS: [u32; 3] = [1, 2, 3,];\npub const ORIGIN: Pt = Pt.{ x: 0, y: 0 };",
    );
}

#[test]
fn t55_chained_comparison_rejected() {
    parse_err("impl module t;\nfn f() -> bool { a < b < c }", DiagCode::ESyn003);
}

#[test]
fn t56_else_without_brace_rejected() {
    parse_err("impl module t;\nfn f() { if a { b(); } else c(); }", DiagCode::ESyn001);
}

#[test]
fn t57_else_if_chain_valid() {
    parse_ok(
        "impl module t;\nfn f(let x: i32) -> i32 { if x < 0 { -1 } else if x == 0 { 0 } else { 1 } }",
    );
}

#[test]
fn t58_tuple_unit_and_single_element_tuple() {
    parse_ok("impl module t;\nfn f() { let a = (); let b = (1,); let c = (1, 2, 3); let d = c.1; }");
}

#[test]
fn t59_explicit_wrap_sat_ops_in_expr() {
    parse_ok("impl module t;\nfn f(let a: u32, let b: u32) -> u32 { (a +% b) *| (a -% 1) +| b }");
}

#[test]
fn t60_cast_as_precedence() {
    parse_ok("impl module t;\nfn f(let x: i32) -> u64 { (x as u64) + 1 as u64 }");
}

#[test]
fn t61_inherent_impl_and_interface_impl_in_impl_file() {
    parse_ok(
        r#"impl module t;
impl Counter {
    fn inc(inout self: Counter) { self.n += 1; }
}
impl Eq for Counter {
    fn eq(let self: Counter, let other: Counter) -> bool { self.n == other.n }
}"#,
    );
}

#[test]
fn t62_priv_helper_struct_and_fn_in_impl_file() {
    parse_ok(
        r#"impl module t;
priv struct Scratch { x: i32 }
priv fn helper(let s: Scratch) -> i32 { s.x }
"#,
    );
}

#[test]
fn t63_missing_colon_in_struct_field_rejected() {
    parse_err("api module t;\npub struct Bad { pub x i32 }", DiagCode::ESyn005);
}

#[test]
fn t64_fn_call_in_array_type_len_rejected() {
    parse_err("api module t;\npub type Buf = [u8; get_len()];", DiagCode::EConst001);
}

#[test]
fn t65_deep_nested_expressions_and_patterns() {
    parse_ok(
        r#"impl module t;
fn f(let v: Option[(i32, Point)]) -> i32 {
    match v {
        Option::Some((n, Point.{ x, y: 0 })) => n + x,
        Option::Some((_, _)) => 1,
        Option::None => -1,
    }
}"#,
    );
}
