//! V3-BATCH-2 Comprehensive Verification Suite (54 tests):
//! - Step 0a: End-to-End Source-to-LLVM Multi-Word Aggregates, Enums, `Option`/`Result`+`?`, `sret`, `Slice`, `Arena[Struct]`
//! - Step 0b: DWARF5 `!DILocalVariable` + `#dbg_declare` metadata & `-g` native execution
//! - Step 1:  Pure-ARVEL `std/` (`vec`, `str`, `map`, `fmt`, `io`, `fs`, `env`, `time`, `sync`)
//! - Step 2:  Non-Blocking Cancellable Reactor (`epoll`+`eventfd` / `WSAPoll`+loopback) & `std::net`
//! - Step 3:  Flagship Concurrent HTTP/1.1 KV Server + Auto `std::*` Resolution + 3 Real-World Native Struct Benchmarks

use arvel_abi::{CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy, lower_air_to_canon};
use arvel_air::{LowerTypeEnv, lower_fn_body_to_air_with_env};
use arvel_base::{FileId, NodeId};
use arvel_link::{LinkProfile, LinkRequest, host_linker};
use arvel_llvm_bridge::{
    CodegenConfig, CodegenTier, compile_canon_module_to_obj, compile_runtime_obj,
    emit_llvm_ir_with_debug,
};
use arvel_syntax::{Ast, NodeTag};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static TEST_COUNTER: AtomicU32 = AtomicU32::new(1);

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn top_level_items(ast: &Ast) -> Vec<NodeId> {
    if !ast.root.is_valid() {
        return Vec::new();
    }
    let ms = ast.lhs[ast.root.index()] as usize;
    if ms + 5 > ast.extra_data.len() {
        return Vec::new();
    }
    ast.extra_slice(ast.extra_data[ms + 3], ast.extra_data[ms + 4])
        .iter()
        .map(|&n| NodeId::new(n))
        .collect()
}

fn count_sig_params(ast: &Ast, sig_node: NodeId) -> usize {
    if !sig_node.is_valid() {
        return 0;
    }
    let sms = ast.lhs[sig_node.index()] as usize;
    ast.extra_data[sms + 4] as usize
}

/// Compile one or more ARVEL sources (plus auto-resolved `std::*` modules) natively and execute `main()`,
/// returning the `i64` value printed as hex by the entry wrapper.
fn compile_and_run_arvel(tag: &str, user_files: &[(&str, &str)], debug: bool) -> i64 {
    let root = repo_root();
    let std_root = root.join("std");
    let mut all_files: Vec<(FileId, String)> = user_files
        .iter()
        .enumerate()
        .map(|(i, (_, s))| (FileId::new(i as u32), (*s).to_owned()))
        .collect();

    // Auto-resolve `import std::<mod>::` transitively
    let mut resolved = HashSet::new();
    let mut scan = 0usize;
    while scan < all_files.len() {
        let txt = all_files[scan].1.clone();
        scan += 1;
        for line in txt.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("import std::") {
                let m: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if m.is_empty() || !resolved.insert(m.clone()) {
                    continue;
                }
                for ext in [format!("{m}.arvel.api"), format!("{m}.arvel.impl")] {
                    let p = std_root.join(&m).join(ext);
                    if let Ok(s) = std::fs::read_to_string(&p) {
                        let fid = FileId::new(all_files.len() as u32);
                        all_files.push((fid, s));
                    }
                }
            }
        }
    }

    let mut type_env = LowerTypeEnv::with_builtins();
    let mut parsed_all = Vec::with_capacity(all_files.len());
    for (fid, src) in &all_files {
        let p = arvel_syntax::parse_file(*fid, src);
        assert!(
            !p.diags.has_errors(),
            "parse errors in {tag}: {:?}",
            p.diags.items()
        );
        type_env.ingest_types(&p.ast, src);
        parsed_all.push(p);
    }
    for (p, (_, src)) in parsed_all.iter().zip(all_files.iter()) {
        type_env.ingest_fn_srets(&p.ast, src);
    }

    let mut functions = Vec::new();
    let mut defined = HashSet::new();
    let mut called = HashSet::new();
    let mut arities: HashMap<String, usize> = HashMap::new();
    for (p, (_, src)) in parsed_all.iter().zip(all_files.iter()) {
        for nid in top_level_items(&p.ast) {
            if p.ast.tags[nid.index()] == NodeTag::FnDecl {
                let fname = p.ast.token_slice(src, p.ast.main_tokens[nid.index()]).to_owned();
                let ms = p.ast.lhs[nid.index()] as usize;
                let sig = NodeId::new(p.ast.extra_data[ms + 3]);
                let extra = usize::from(type_env.sret_fns.contains_key(&fname));
                arities.insert(fname, count_sig_params(&p.ast, sig) + extra);
            }
        }
    }

    for (p, (_, src)) in parsed_all.iter().zip(all_files.iter()) {
        for nid in top_level_items(&p.ast) {
            if p.ast.tags[nid.index()] == NodeTag::FnDecl {
                let fname = p.ast.token_slice(src, p.ast.main_tokens[nid.index()]).to_owned();
                let ms = p.ast.lhs[nid.index()] as usize;
                let sig = NodeId::new(p.ast.extra_data[ms + 3]);
                let body = NodeId::new(p.ast.extra_data[ms + 4]);
                if !body.is_valid() {
                    continue;
                }
                let air = lower_fn_body_to_air_with_env(&p.ast, src, &fname, sig, body, &type_env);
                let extra = usize::from(type_env.sret_fns.contains_key(&fname));
                let pc = count_sig_params(&p.ast, sig) + extra;
                let params: Vec<(String, CanonTy)> =
                    (0..pc).map(|i| (format!("p{i}"), CanonTy::I64)).collect();
                let mut cfn = lower_air_to_canon(&air, params, CanonTy::I64);
                if fname == "main" {
                    cfn.name = "arvel_user_main".into();
                    defined.insert("arvel_user_main".into());
                } else {
                    defined.insert(fname);
                }
                for b in &cfn.blocks {
                    for inst in &b.insts {
                        if let CanonOp::Call { callee, .. } = &inst.op {
                            called.insert(callee.clone());
                        }
                    }
                }
                functions.push(cfn);
            }
        }
    }

    functions.push(CanonFn {
        name: "main".into(),
        params: Vec::new(),
        ret_ty: CanonTy::I32,
        blocks: vec![CanonBlock {
            id: 0,
            insts: vec![
                CanonInst {
                    id: 0,
                    ty: CanonTy::I64,
                    op: CanonOp::Call {
                        callee: "arvel_user_main".into(),
                        args: Vec::new(),
                    },
                },
                CanonInst {
                    id: 1,
                    ty: CanonTy::Void,
                    op: CanonOp::Call {
                        callee: "arvel_print_u64_hex".into(),
                        args: vec![0],
                    },
                },
                CanonInst {
                    id: 2,
                    ty: CanonTy::I32,
                    op: CanonOp::ConstI64(0),
                },
                CanonInst {
                    id: 3,
                    ty: CanonTy::Void,
                    op: CanonOp::Ret { val: Some(2) },
                },
            ],
        }],
        is_exported: true,
    });

    let mut extern_decls = Vec::new();
    for callee in called {
        if defined.contains(&callee)
            || callee.starts_with("arvel_")
            || callee.starts_with("rt_")
            || callee.starts_with("pal_")
        {
            continue;
        }
        let ar = arities.get(&callee).copied().unwrap_or(1);
        extern_decls.push((callee, vec![CanonTy::I64; ar], CanonTy::I64));
    }

    let cmod = CanonModule {
        name: tag.to_owned(),
        functions,
        extern_decls,
    };

    let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("arvel_v3b2_{tag}_{id}"));
    let _ = std::fs::create_dir_all(&dir);
    let obj_ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let exe_ext = if cfg!(target_os = "windows") { ".exe" } else { "" };

    let rt_c = root.join("runtime/arvel_rt.c");
    let rt_obj = dir.join(format!("arvel_rt.{obj_ext}"));
    compile_runtime_obj(&rt_c, &rt_obj, CodegenTier::Tier1Dev).expect("compile runtime");

    let cfg = if debug {
        CodegenConfig::dev_debug(format!("{tag}.arvel.impl"))
    } else {
        CodegenConfig::dev()
    };
    let cg = compile_canon_module_to_obj(&cmod, &dir, &cfg).expect("compile module");

    let exe = dir.join(format!("{tag}{exe_ext}"));
    let linker = host_linker();
    linker
        .link(&LinkRequest {
            objects: vec![cg.obj_path, rt_obj],
            dynamic_components: Vec::new(),
            output_exe: exe.clone(),
            profile: LinkProfile::Dev,
            split_dwarf: false,
            kind: arvel_link::LinkKind::Executable,
            exported_symbols: Vec::new(),
        })
        .expect("link exe");

    let out = Command::new(&exe).output().expect("run exe");
    assert!(
        out.status.success(),
        "{tag} failed with status {:?}, stderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let last_hex = stdout
        .lines()
        .rev()
        .find(|l| l.trim().starts_with("0x"))
        .unwrap_or_else(|| panic!("{tag}: missing hex output in `{stdout}`"))
        .trim();
    let raw = u64::from_str_radix(last_hex.trim_start_matches("0x"), 16)
        .unwrap_or_else(|e| panic!("{tag}: invalid hex `{last_hex}`: {e}"));
    raw as i64
}

fn emit_ir_for_arvel(src: &str, debug_file: Option<&str>) -> String {
    let p = arvel_syntax::parse_file(FileId::new(0), src);
    assert!(!p.diags.has_errors(), "parse errors: {:?}", p.diags.items());
    let mut env = LowerTypeEnv::with_builtins();
    env.ingest_ast(&p.ast, src);
    let mut fns = Vec::new();
    for nid in top_level_items(&p.ast) {
        if p.ast.tags[nid.index()] == NodeTag::FnDecl {
            let fname = p.ast.token_slice(src, p.ast.main_tokens[nid.index()]).to_owned();
            let ms = p.ast.lhs[nid.index()] as usize;
            let sig = NodeId::new(p.ast.extra_data[ms + 3]);
            let body = NodeId::new(p.ast.extra_data[ms + 4]);
            if !body.is_valid() {
                continue;
            }
            let air = lower_fn_body_to_air_with_env(&p.ast, src, &fname, sig, body, &env);
            let pc = count_sig_params(&p.ast, sig) + usize::from(env.sret_fns.contains_key(&fname));
            let params = (0..pc).map(|i| (format!("p{i}"), CanonTy::I64)).collect();
            fns.push(lower_air_to_canon(&air, params, CanonTy::I64));
        }
    }
    let cmod = CanonModule {
        name: "dbg_test".into(),
        functions: fns,
        extern_decls: Vec::new(),
    };
    emit_llvm_ir_with_debug(&cmod, debug_file).expect("emit ir")
}

// =========================================================================
// Step 0a: Source-to-LLVM Multi-Word Aggregates, Enums, Option/Result, ? (12)
// =========================================================================

#[test]
fn v3b2_01_struct_literal_and_field_reads() {
    let src = r#"
impl module t::s1;
struct Vec3 { x: i64, y: i64, z: i64 }
fn main() -> i64 {
    let v = Vec3.{ x: 10, y: 20, z: 30 };
    v.x * 100 + v.y * 10 + v.z
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_01", &[("m.impl", src)], false), 1230);
}

#[test]
fn v3b2_02_struct_field_mutation_and_compound_assign() {
    let src = r#"
impl module t::s2;
struct Counter { a: i64, b: i64 }
fn main() -> i64 {
    var c: Counter = Counter.{ a: 5, b: 10 };
    c.a = 12;
    c.b += 8;
    c.a * c.b
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_02", &[("m.impl", src)], false), 216);
}

#[test]
fn v3b2_03_sret_multi_word_struct_return() {
    let src = r#"
impl module t::s3;
struct Big4 { a: i64, b: i64, c: i64, d: i64 }
fn make_big(let k: i64) -> Big4 {
    Big4.{ a: k, b: k + 1, c: k + 2, d: k + 3 }
}
fn main() -> i64 {
    let x: Big4 = make_big(let 10);
    x.a + x.b + x.c + x.d
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_03", &[("m.impl", src)], false), 46);
}

#[test]
fn v3b2_04_sret_chained_struct_calls() {
    let src = r#"
impl module t::s4;
struct Pair { lo: i64, hi: i64 }
fn mk(let a: i64, let b: i64) -> Pair { Pair.{ lo: a, hi: b } }
fn add_pairs(let p: Pair, let q: Pair) -> Pair {
    mk(let p.lo + q.lo, let p.hi + q.hi)
}
fn main() -> i64 {
    let p: Pair = mk(let 3, let 7);
    let q: Pair = mk(let 11, let 19);
    let r: Pair = add_pairs(let p, let q);
    r.lo * 100 + r.hi
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_04", &[("m.impl", src)], false), 1426);
}

#[test]
fn v3b2_05_disjoint_inout_field_mutation() {
    let src = r#"
impl module t::s5;
struct Twin { left: i64, right: i64 }
fn swap_ptrs(let a_ptr: i64, let b_ptr: i64) -> i64 {
    let av = pal_load_i64(let a_ptr);
    let bv = pal_load_i64(let b_ptr);
    pal_store_i64(let a_ptr, let bv);
    pal_store_i64(let b_ptr, let av);
    0
}
fn main() -> i64 {
    var t: Twin = Twin.{ left: 42, right: 99 };
    swap_ptrs(inout t.left, inout t.right);
    t.left * 100 + t.right
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_05", &[("m.impl", src)], false), 9942);
}

#[test]
fn v3b2_06_tagged_enum_and_match_destructuring() {
    let src = r#"
impl module t::s6;
enum Shape {
    Empty,
    Circle(i64),
    Rect(i64, i64),
}
fn area(let s: Shape) -> i64 {
    match s {
        Shape::Empty => 0,
        Shape::Circle(r) => r * r * 3,
        Shape::Rect(w, h) => w * h,
    }
}
fn main() -> i64 {
    let a = area(let Shape::Empty);
    let b = area(let Shape::Circle(let 5));
    let c = area(let Shape::Rect(let 6, let 7));
    a + b + c
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_06", &[("m.impl", src)], false), 117);
}

#[test]
fn v3b2_07_option_some_none_match() {
    let src = r#"
impl module t::s7;
fn find_val(let x: i64) -> Option[i64] {
    if x > 0 { Option::Some(let x * 2) } else { Option::None }
}
fn main() -> i64 {
    let a = match find_val(let 21) { Option::Some(v) => v, Option::None => -1 };
    let b = match find_val(let 0) { Option::Some(v) => v, Option::None => 100 };
    a + b
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_07", &[("m.impl", src)], false), 142);
}

#[test]
fn v3b2_08_result_ok_err_and_try_question_mark() {
    let src = r#"
impl module t::s8;
fn checked_div(let a: i64, let b: i64) -> Result[i64, i64] {
    if b == 0 { return Result::Err(let 999); }
    Result::Ok(let a / b)
}
fn pipeline(let a: i64, let b: i64) -> Result[i64, i64] {
    let q = checked_div(let a, let b)?;
    Result::Ok(let q + 10)
}
fn main() -> i64 {
    let ok_v = match pipeline(let 80, let 4) { Result::Ok(v) => v, Result::Err(e) => e };
    let err_v = match pipeline(let 80, let 0) { Result::Ok(v) => v, Result::Err(e) => e };
    ok_v * 1000 + err_v
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_08", &[("m.impl", src)], false), 30999);
}

#[test]
fn v3b2_09_slice_struct_and_const_str_literal() {
    let src = r#"
impl module t::s9;
fn main() -> i64 {
    let s = "ARVEL\n";
    let sl = Slice.{ ptr: s, len: pal_cstr_len(let s) };
    sl.len * 1000 + pal_load_u8(let sl.ptr) + pal_load_u8(let sl.ptr + 5)
}
"#;
    // len=6, 'A'=65, '\n'=10 -> 6075
    assert_eq!(compile_and_run_arvel("v3b2_09", &[("m.impl", src)], false), 6075);
}

#[test]
fn v3b2_10_arena_native_struct_insert_get_pinned() {
    let src = r#"
impl module t::s10;
struct Node { id: i64, weight: i64, next: i64 }
fn main() -> i64 {
    let a = rt_arena_new(let 24, let 16, let 1);
    let n1 = Node.{ id: 7, weight: 42, next: 0 };
    let h1 = rt_arena_insert_ptr(let a, let n1);
    let p1: Node = rt_arena_get_ptr(let a, let h1);
    p1.weight = 100;
    let sum = freeze (a as ro) {
        let pin = rt_arena_pin(let ro, let h1);
        let pn: Node = rt_arena_get_pinned_ptr(let ro, let pin);
        pn.id + pn.weight
    };
    rt_arena_drop(let a);
    sum
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_10", &[("m.impl", src)], false), 107);
}

#[test]
fn v3b2_11_top_level_const_resolution() {
    let src = r#"
impl module t::s11;
const BASE: i64 = 4000;
const STEP: i64 = 23;
fn main() -> i64 { BASE + STEP * 2 }
"#;
    assert_eq!(compile_and_run_arvel("v3b2_11", &[("m.impl", src)], false), 4046);
}

#[test]
fn v3b2_12_entry_block_alloca_hoisting_in_loop() {
    let src = r#"
impl module t::s12;
struct Rec { a: i64, b: i64, c: i64, d: i64 }
fn main() -> i64 {
    var i: i64 = 0;
    var acc: i64 = 0;
    while i < 100000 {
        let r = Rec.{ a: i, b: 1, c: 2, d: 3 };
        acc = acc + r.b;
        i = i + 1;
    }
    acc
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_12", &[("m.impl", src)], false), 100000);
}

// =========================================================================
// Step 0b: DWARF5 `!DILocalVariable` + `#dbg_declare` (4 tests)
// =========================================================================

#[test]
fn v3b2_13_dwarf5_local_var_metadata_emitted() {
    let src = "impl module t::d1;\nfn main() -> i64 {\n    let alpha: i64 = 16384;\n    let beta: i64 = alpha + 1;\n    beta\n}\n";
    let ir = emit_ir_for_arvel(src, Some("src/d1.arvel.impl"));
    assert!(ir.contains("!DILocalVariable(name: \"alpha\""), "missing alpha DILocalVariable");
    assert!(ir.contains("!DILocalVariable(name: \"beta\""), "missing beta DILocalVariable");
    assert!(ir.contains("@llvm.dbg.declare("), "missing @llvm.dbg.declare");
    assert!(ir.contains("line: 3"), "missing exact line 3");
}

#[test]
fn v3b2_14_dwarf5_param_arg_indices_emitted() {
    let src = "impl module t::d2;\nfn add2(let lhs: i64, let rhs: i64) -> i64 {\n    lhs + rhs\n}\n";
    let ir = emit_ir_for_arvel(src, Some("src/d2.arvel.impl"));
    assert!(ir.contains("!DILocalVariable(name: \"lhs\", arg: 1"));
    assert!(ir.contains("!DILocalVariable(name: \"rhs\", arg: 2"));
}

#[test]
fn v3b2_15_dwarf5_compiles_with_clang_and_runs() {
    let src = "impl module t::d3;\nfn main() -> i64 {\n    let magic: i64 = 31337;\n    magic\n}\n";
    assert_eq!(compile_and_run_arvel("v3b2_15", &[("m.impl", src)], true), 31337);
}

#[test]
fn v3b2_16_non_debug_build_omits_dbg_declare() {
    let src = "impl module t::d4;\nfn main() -> i64 {\n    let x: i64 = 7;\n    x\n}\n";
    let ir = emit_ir_for_arvel(src, None);
    assert!(!ir.contains("@llvm.dbg.declare"));
    assert!(!ir.contains("!DILocalVariable"));
}

// =========================================================================
// Step 1: Pure-ARVEL `std/` Modules (28 tests)
// =========================================================================

#[test]
fn v3b2_17_std_vec_new_empty_and_push_len() {
    let src = r#"
impl module t::v1;
import std::vec::Vec;
fn main() -> i64 {
    var v: Vec = vec_new();
    let e0 = vec_is_empty(let v);
    vec_push(inout v, sink 11);
    vec_push(inout v, sink 22);
    let e1 = vec_is_empty(let v);
    let n = vec_len(let v);
    vec_drop(sink v);
    e0 * 100 + e1 * 10 + n
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_17", &[("m.impl", src)], false), 102);
}

#[test]
fn v3b2_18_std_vec_growth_realloc_100_items() {
    let src = r#"
impl module t::v2;
import std::vec::Vec;
fn main() -> i64 {
    var v: Vec = vec_with_capacity(let 4);
    var i: i64 = 0;
    while i < 100 {
        vec_push(inout v, sink i);
        i = i + 1;
    }
    var sum: i64 = 0;
    i = 0;
    while i < 100 {
        sum = sum + vec_get(let v, let i);
        i = i + 1;
    }
    vec_drop(sink v);
    sum
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_18", &[("m.impl", src)], false), 4950);
}

#[test]
fn v3b2_19_std_vec_pop_some_and_none() {
    let src = r#"
impl module t::v3;
import std::vec::Vec;
fn main() -> i64 {
    var v: Vec = vec_new();
    vec_push(inout v, sink 77);
    let a = match vec_pop(inout v) { Option::Some(x) => x, Option::None => -1 };
    let b = match vec_pop(inout v) { Option::Some(x) => x, Option::None => 99 };
    vec_drop(sink v);
    a * 100 + b
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_19", &[("m.impl", src)], false), 7799);
}

#[test]
fn v3b2_20_std_vec_set_updates_element() {
    let src = r#"
impl module t::v4;
import std::vec::Vec;
fn main() -> i64 {
    var v: Vec = vec_new();
    vec_push(inout v, sink 1);
    vec_push(inout v, sink 2);
    vec_set(inout v, let 1, let 55);
    let r = vec_get(let v, let 0) + vec_get(let v, let 1);
    vec_drop(sink v);
    r
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_20", &[("m.impl", src)], false), 56);
}

#[test]
fn v3b2_21_std_str_utf8_valid_ascii_and_multibyte() {
    let src = r#"
impl module t::st1;
import std::str::String;
fn main() -> i64 {
    let buf = pal_alloc(let 8);
    // "A" (0x41) + U+00E9 (0xC3 0xA9) + U+20AC (0xE2 0x82 0xAC)
    pal_store_u8(let buf + 0, let 65);
    pal_store_u8(let buf + 1, let 195);
    pal_store_u8(let buf + 2, let 169);
    pal_store_u8(let buf + 3, let 226);
    pal_store_u8(let buf + 4, let 130);
    pal_store_u8(let buf + 5, let 172);
    let ok = match str_from_bytes(let buf, let 6) {
        Result::Ok(sbox) => {
            let p = pal_load_i64(let sbox);
            let n = pal_load_i64(let sbox + 8);
            pal_free(let p);
            pal_free(let sbox);
            n
        },
        Result::Err(_) => -1,
    };
    pal_free(let buf);
    ok
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_21", &[("m.impl", src)], false), 6);
}

#[test]
fn v3b2_22_std_str_utf8_rejects_invalid_bytes() {
    let src = r#"
impl module t::st2;
import std::str::String;
fn main() -> i64 {
    let buf = pal_alloc(let 4);
    // Invalid standalone continuation byte 0x80 and surrogate 0xED 0xA0 0x80
    pal_store_u8(let buf + 0, let 237);
    pal_store_u8(let buf + 1, let 160);
    pal_store_u8(let buf + 2, let 128);
    let res = match str_from_bytes(let buf, let 3) {
        Result::Ok(_) => 0,
        Result::Err(e) => e,
    };
    pal_free(let buf);
    res
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_22", &[("m.impl", src)], false), 1);
}

#[test]
fn v3b2_23_std_str_push_str_and_eq() {
    let src = r#"
impl module t::st3;
import std::str::String;
fn main() -> i64 {
    var a: String = str_from_cstr(let "arvel");
    let b = str_from_cstr(let "-v3");
    let exp = str_from_cstr(let "arvel-v3");
    str_push_str(inout a, let b);
    let eq = str_eq(let a, let exp);
    let len = str_len(let a);
    str_drop(sink a);
    str_drop(sink b);
    str_drop(sink exp);
    eq * 100 + len
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_23", &[("m.impl", src)], false), 108);
}

#[test]
fn v3b2_24_std_str_starts_with_and_contains() {
    let src = r#"
impl module t::st4;
import std::str::String;
fn main() -> i64 {
    let s = str_from_cstr(let "PUT /kv/hello HTTP/1.1");
    let p = str_from_cstr(let "PUT ");
    let n = str_from_cstr(let "/kv/hello");
    let miss = str_from_cstr(let "DELETE");
    let r = str_starts_with(let s, let p) * 100 + str_contains(let s, let n) * 10 + str_contains(let s, let miss);
    str_drop(sink s); str_drop(sink p); str_drop(sink n); str_drop(sink miss);
    r
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_24", &[("m.impl", src)], false), 110);
}

#[test]
fn v3b2_25_std_str_trim() {
    let src = r#"
impl module t::st5;
import std::str::String;
fn main() -> i64 {
    let s = str_from_cstr(let "  \t hello \r\n ");
    let t = str_trim(let s);
    let exp = str_from_cstr(let "hello");
    let ok = str_eq(let t, let exp);
    let n = str_len(let t);
    str_drop(sink s); str_drop(sink t); str_drop(sink exp);
    ok * 10 + n
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_25", &[("m.impl", src)], false), 15);
}

#[test]
fn v3b2_26_std_str_split_once() {
    let src = r#"
impl module t::st6;
import std::str::String;
fn main() -> i64 {
    let s = str_from_cstr(let "key=12345");
    let sp = str_split_once(let s, let 61);
    let r = if sp.found == 1 {
        let llen = pal_load_i64(let sp.left + 8);
        let rlen = pal_load_i64(let sp.right + 8);
        pal_free(let pal_load_i64(let sp.left));
        pal_free(let sp.left);
        pal_free(let pal_load_i64(let sp.right));
        pal_free(let sp.right);
        llen * 10 + rlen
    } else { 0 };
    str_drop(sink s);
    r
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_26", &[("m.impl", src)], false), 35);
}

#[test]
fn v3b2_27_std_str_parse_i64_valid_and_negative() {
    let src = r#"
impl module t::st7;
import std::str::String;
fn main() -> i64 {
    let s1 = str_from_cstr(let "4200");
    let s2 = str_from_cstr(let "-123");
    let a = match str_parse_i64(let s1) { Result::Ok(v) => v, Result::Err(_) => 0 };
    let b = match str_parse_i64(let s2) { Result::Ok(v) => v, Result::Err(_) => 0 };
    str_drop(sink s1); str_drop(sink s2);
    a + b
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_27", &[("m.impl", src)], false), 4077);
}

#[test]
fn v3b2_28_std_str_parse_i64_rejects_garbage() {
    let src = r#"
impl module t::st8;
import std::str::String;
fn main() -> i64 {
    let bad = str_from_cstr(let "12x3");
    let empty = str_from_cstr(let "");
    let e1 = match str_parse_i64(let bad) { Result::Ok(_) => 0, Result::Err(e) => e };
    let e2 = match str_parse_i64(let empty) { Result::Ok(_) => 0, Result::Err(e) => e };
    str_drop(sink bad); str_drop(sink empty);
    e1 * 10 + e2
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_28", &[("m.impl", src)], false), 21);
}

#[test]
fn v3b2_29_std_map_insert_and_get() {
    let src = r#"
impl module t::m1;
import std::map::HashMap;
fn main() -> i64 {
    var m: HashMap = map_new();
    map_insert(inout m, let 10, let 100);
    map_insert(inout m, let 20, let 200);
    let a = match map_get(let m, let 10) { Option::Some(v) => v, Option::None => -1 };
    let b = match map_get(let m, let 99) { Option::Some(v) => v, Option::None => 7 };
    map_drop(sink m);
    a + b
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_29", &[("m.impl", src)], false), 107);
}

#[test]
fn v3b2_30_std_map_overwrite_preserves_len() {
    let src = r#"
impl module t::m2;
import std::map::HashMap;
fn main() -> i64 {
    var m: HashMap = map_new();
    map_insert(inout m, let 5, let 11);
    map_insert(inout m, let 5, let 99);
    let v = match map_get(let m, let 5) { Option::Some(x) => x, Option::None => 0 };
    let n = map_len(let m);
    map_drop(sink m);
    v * 10 + n
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_30", &[("m.impl", src)], false), 991);
}

#[test]
fn v3b2_31_std_map_200_keys_automatic_rehash() {
    let src = r#"
impl module t::m3;
import std::map::HashMap;
fn main() -> i64 {
    var m: HashMap = map_new();
    var i: i64 = 1;
    while i <= 200 {
        map_insert(inout m, let i, let i * 3);
        i = i + 1;
    }
    var sum: i64 = 0;
    i = 1;
    while i <= 200 {
        let v = match map_get(let m, let i) { Option::Some(x) => x, Option::None => 0 };
        sum = sum + v;
        i = i + 1;
    }
    map_drop(sink m);
    sum
}
"#;
    // 3 * (200 * 201 / 2) = 60300
    assert_eq!(compile_and_run_arvel("v3b2_31", &[("m.impl", src)], false), 60300);
}

#[test]
fn v3b2_32_std_map_remove_tombstones_and_reinsert() {
    let src = r#"
impl module t::m4;
import std::map::HashMap;
fn main() -> i64 {
    var m: HashMap = map_new();
    var i: i64 = 1;
    while i <= 30 {
        map_insert(inout m, let i, let i * 10);
        i = i + 1;
    }
    var removed: i64 = 0;
    i = 1;
    while i <= 15 {
        let r = match map_remove(inout m, let i) { Option::Some(v) => v, Option::None => 0 };
        removed = removed + r;
        i = i + 1;
    }
    map_insert(inout m, let 5, let 555);
    let v5 = match map_get(let m, let 5) { Option::Some(v) => v, Option::None => 0 };
    let n = map_len(let m);
    map_drop(sink m);
    removed + v5 + n
}
"#;
    // removed = 10 * (15*16/2) = 1200, v5 = 555, n = 16 -> 1771
    assert_eq!(compile_and_run_arvel("v3b2_32", &[("m.impl", src)], false), 1771);
}

#[test]
fn v3b2_33_std_map_contains_key() {
    let src = r#"
impl module t::m5;
import std::map::HashMap;
fn main() -> i64 {
    var m: HashMap = map_new();
    map_insert(inout m, let 42, let 1);
    let c1 = map_contains_key(let m, let 42);
    let c0 = map_contains_key(let m, let 43);
    map_drop(sink m);
    c1 * 10 + c0
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_33", &[("m.impl", src)], false), 10);
}

#[test]
fn v3b2_34_std_fmt_format_i64_zero_pos_neg() {
    let src = r#"
impl module t::f1;
import std::str::String;
import std::fmt::format_i64;
fn main() -> i64 {
    let z = format_i64(let 0);
    let p = format_i64(let 12345);
    let n = format_i64(let -987);
    let ez = str_from_cstr(let "0");
    let ep = str_from_cstr(let "12345");
    let en = str_from_cstr(let "-987");
    let ok = str_eq(let z, let ez) + str_eq(let p, let ep) + str_eq(let n, let en);
    str_drop(sink z); str_drop(sink p); str_drop(sink n);
    str_drop(sink ez); str_drop(sink ep); str_drop(sink en);
    ok
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_34", &[("m.impl", src)], false), 3);
}

#[test]
fn v3b2_35_std_fmt_format_hex() {
    let src = r#"
impl module t::f2;
import std::str::String;
import std::fmt::format_hex;
fn main() -> i64 {
    let h = format_hex(let 255);
    let exp = str_from_cstr(let "0x00000000000000ff");
    let ok = str_eq(let h, let exp);
    str_drop(sink h); str_drop(sink exp);
    ok
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_35", &[("m.impl", src)], false), 1);
}

#[test]
fn v3b2_36_std_io_stdout_write_and_println() {
    let src = r#"
impl module t::io1;
import std::str::String;
import std::io::println;
fn main() -> i64 {
    let s = str_from_cstr(let "arvel_io_ok");
    let n = println(let s);
    str_drop(sink s);
    n
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_36", &[("m.impl", src)], false), 12);
}

#[test]
fn v3b2_37_std_fs_write_exists_read_remove_roundtrip() {
    let tmp_path = std::env::temp_dir()
        .join("arvel_v3b2_fs_test.txt")
        .to_string_lossy()
        .replace('\\', "/");
    let src = format!(
        r#"
impl module t::fs1;
import std::str::String;
import std::fs::fs_write_all;
fn main() -> i64 {{
    let p = str_from_cstr(let "{tmp_path}");
    let body = str_from_cstr(let "ARVEL_FS_PAYLOAD_2026");
    let w = match fs_write_all(let p, let body) {{ Result::Ok(n) => n, Result::Err(_) => -1 }};
    let ex1 = fs_exists(let p);
    let rlen = match fs_read_to_string(let p) {{
        Result::Ok(sbox) => {{
            let bp = pal_load_i64(let sbox);
            let bl = pal_load_i64(let sbox + 8);
            let eq = if bl == body.len && pal_memcmp(let bp, let body.ptr, let bl) == 0 {{ 1 }} else {{ 0 }};
            pal_free(let bp);
            pal_free(let sbox);
            eq * 100 + bl
        }},
        Result::Err(_) => -1,
    }};
    let _ = fs_remove_file(let p);
    let ex2 = fs_exists(let p);
    str_drop(sink p); str_drop(sink body);
    w * 10000 + ex1 * 1000 + ex2 * 100 + rlen
}}
"#
    );
    // w=21, ex1=1, ex2=0, rlen=121 -> 211121
    assert_eq!(compile_and_run_arvel("v3b2_37", &[("m.impl", &src)], false), 211121);
}

#[test]
fn v3b2_38_std_fs_missing_file_returns_err() {
    let src = r#"
impl module t::fs2;
import std::str::String;
import std::fs::fs_read_to_string;
fn main() -> i64 {
    let p = str_from_cstr(let "/nonexistent_arvel_path_999999.txt");
    let r = match fs_read_to_string(let p) { Result::Ok(_) => 0, Result::Err(e) => e };
    str_drop(sink p);
    r
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_38", &[("m.impl", src)], false), 1);
}

#[test]
fn v3b2_39_std_str_as_bytes_slice() {
    let src = r#"
impl module t::st9;
import std::str::String;
fn main() -> i64 {
    let s = str_from_cstr(let "XYZ");
    let sl = str_as_bytes(let s);
    let sum = sl.len + pal_load_u8(let sl.ptr) + pal_load_u8(let sl.ptr + 2);
    str_drop(sink s);
    sum
}
"#;
    // 3 + 88 + 90 = 181
    assert_eq!(compile_and_run_arvel("v3b2_39", &[("m.impl", src)], false), 181);
}

#[test]
fn v3b2_40_std_env_var_lookup() {
    let src = r#"
impl module t::env1;
import std::str::String;
import std::env::env_var;
fn main() -> i64 {
    let k = str_from_cstr(let "PATH");
    let found = match env_var(let k) {
        Option::Some(sbox) => {
            let p = pal_load_i64(let sbox);
            let n = pal_load_i64(let sbox + 8);
            pal_free(let p);
            pal_free(let sbox);
            if n > 0 { 1 } else { 0 }
        },
        Option::None => 0,
    };
    let miss_k = str_from_cstr(let "ARVEL_DEFINITELY_UNSET_VAR_999");
    let miss = match env_var(let miss_k) { Option::Some(_) => 1, Option::None => 0 };
    str_drop(sink k); str_drop(sink miss_k);
    found * 10 + miss
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_40", &[("m.impl", src)], false), 10);
}

#[test]
fn v3b2_41_std_time_instant_monotonic() {
    let src = r#"
impl module t::tm1;
import std::time::Instant;
fn main() -> i64 {
    let t0 = instant_now();
    pal_sleep_ms(let 2);
    let el = instant_elapsed_ns(let t0);
    if el >= 1000000 { 1 } else { 0 }
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_41", &[("m.impl", src)], false), 1);
}

#[test]
fn v3b2_42_std_sync_mutex_lock_get_set_unlock() {
    let src = r#"
impl module t::sy1;
import std::sync::Mutex;
fn main() -> i64 {
    var m: Mutex = mutex_new(let 10);
    mutex_lock(inout m);
    let old = mutex_get(let m);
    mutex_set(inout m, let old + 32);
    let now = mutex_get(let m);
    mutex_unlock(inout m);
    mutex_drop(sink m);
    now
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_42", &[("m.impl", src)], false), 42);
}

#[test]
fn v3b2_43_std_sync_channel_fifo_send_recv() {
    let src = r#"
impl module t::sy2;
import std::sync::Channel;
fn main() -> i64 {
    let ch = chan_new(let 4);
    let _ = chan_send(let ch, sink 10, let 0);
    let _ = chan_send(let ch, sink 20, let 0);
    let _ = chan_send(let ch, sink 30, let 0);
    let a = match chan_recv(let ch, let 0) { Result::Ok(v) => v, Result::Err(_) => 0 };
    let b = match chan_recv(let ch, let 0) { Result::Ok(v) => v, Result::Err(_) => 0 };
    let c = match chan_recv(let ch, let 0) { Result::Ok(v) => v, Result::Err(_) => 0 };
    chan_drop(sink ch);
    a * 100 + b * 10 + c
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_43", &[("m.impl", src)], false), 1230);
}

#[test]
fn v3b2_44_std_sync_channel_cancel_and_close() {
    let src = r#"
impl module t::sy3;
import std::sync::Channel;
fn main() -> i64 {
    let ch = chan_new(let 2);
    let cancel = rt_cancel_new();
    rt_cancel_trigger(let cancel);
    let e_cancel = match chan_recv(let ch, let cancel) { Result::Ok(_) => 0, Result::Err(e) => e };
    chan_close(let ch);
    let e_closed = match chan_recv(let ch, let 0) { Result::Ok(_) => 0, Result::Err(e) => e };
    rt_cancel_drop(let cancel);
    chan_drop(sink ch);
    e_cancel * 10 + e_closed
}
"#;
    // CHAN_ERR_CANCELLED=2, CHAN_ERR_CLOSED=3 -> 23
    assert_eq!(compile_and_run_arvel("v3b2_44", &[("m.impl", src)], false), 23);
}

// =========================================================================
// Step 2: Non-Blocking Cancellable Reactor & `std::net` (5 tests)
// =========================================================================

#[test]
fn v3b2_45_net_tcp_bind_ephemeral_port_and_zero_leaks() {
    let src = r#"
impl module t::n1;
import std::net::TcpListener;
fn main() -> i64 {
    let l = match tcp_bind(let 0) { Result::Ok(h) => h, Result::Err(_) => 0 };
    let port = tcp_local_port(let l);
    tcp_listener_close(let l);
    let leaked = pal_open_socket_count();
    if port > 0 && leaked == 0 { 1 } else { 0 }
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_45", &[("m.impl", src)], false), 1);
}

#[test]
fn v3b2_46_net_tcp_loopback_echo() {
    let src = r#"
impl module t::n2;
import std::str::String;
import std::net::TcpListener;
fn main() -> i64 {
    let l = match tcp_bind(let 0) { Result::Ok(h) => h, Result::Err(_) => { return -1; } };
    let port = tcp_local_port(let l);
    let host = str_from_cstr(let "127.0.0.1");
    let c = match tcp_connect(let host, let port, let 0) { Result::Ok(h) => h, Result::Err(_) => { return -2; } };
    let s = match tcp_accept(let l, let 0) { Result::Ok(h) => h, Result::Err(_) => { return -3; } };
    let msg = "PING_ARVEL";
    let _ = tcp_write_all(let c, let msg, let 10, let 0);
    let buf = pal_alloc(let 32);
    let n = match tcp_read(let s, let buf, let 32, let 0) { Result::Ok(k) => k, Result::Err(_) => -4 };
    let eq = if n == 10 && pal_memcmp(let buf, let msg, let 10) == 0 { 1 } else { 0 };
    pal_free(let buf);
    str_drop(sink host);
    tcp_close(let s);
    tcp_close(let c);
    tcp_listener_close(let l);
    eq * 10 + (if pal_open_socket_count() == 0 { 1 } else { 0 })
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_46", &[("m.impl", src)], false), 11);
}

#[test]
fn v3b2_47_net_accept_pre_cancelled_returns_cancelled() {
    let src = r#"
impl module t::n3;
import std::net::TcpListener;
fn main() -> i64 {
    let l = match tcp_bind(let 0) { Result::Ok(h) => h, Result::Err(_) => { return -1; } };
    let cancel = rt_cancel_new();
    rt_cancel_trigger(let cancel);
    let e = match tcp_accept(let l, let cancel) { Result::Ok(_) => 0, Result::Err(c) => c };
    rt_cancel_drop(let cancel);
    tcp_listener_close(let l);
    e
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_47", &[("m.impl", src)], false), 2);
}

#[test]
fn v3b2_48_net_read_pre_cancelled_returns_cancelled() {
    let src = r#"
impl module t::n4;
import std::str::String;
import std::net::TcpListener;
fn main() -> i64 {
    let l = match tcp_bind(let 0) { Result::Ok(h) => h, Result::Err(_) => { return -1; } };
    let port = tcp_local_port(let l);
    let host = str_from_cstr(let "127.0.0.1");
    let c = match tcp_connect(let host, let port, let 0) { Result::Ok(h) => h, Result::Err(_) => { return -2; } };
    let s = match tcp_accept(let l, let 0) { Result::Ok(h) => h, Result::Err(_) => { return -3; } };
    let cancel = rt_cancel_new();
    rt_cancel_trigger(let cancel);
    let buf = pal_alloc(let 16);
    let e = match tcp_read(let s, let buf, let 16, let cancel) { Result::Ok(_) => 0, Result::Err(k) => k };
    pal_free(let buf);
    rt_cancel_drop(let cancel);
    str_drop(sink host);
    tcp_close(let s);
    tcp_close(let c);
    tcp_listener_close(let l);
    e
}
"#;
    assert_eq!(compile_and_run_arvel("v3b2_48", &[("m.impl", src)], false), 2);
}

#[test]
fn v3b2_49_net_reactor_live_async_cancel_and_kv_stress() {
    let root = repo_root();
    let clang = arvel_llvm_bridge::detect_clang().expect("clang");
    let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let exe_ext = if cfg!(target_os = "windows") { ".exe" } else { "" };
    let exe = std::env::temp_dir().join(format!("arvel_kv_stress_{id}{exe_ext}"));
    let mut cmd = Command::new(clang);
    cmd.arg("-std=c11")
        .arg("-O2")
        .arg("-I")
        .arg(root.join("runtime"))
        .arg(root.join("examples/arvel-kv-server/kv_tsan_bench.c"))
        .arg(root.join("runtime/arvel_rt.c"));
    if cfg!(target_os = "windows") {
        cmd.arg("-D_CRT_SECURE_NO_WARNINGS")
            .arg("-lws2_32")
            .arg("-lpsapi");
    } else {
        cmd.arg("-pthread").arg("-lm");
    }
    cmd.arg("-o").arg(&exe);
    let build = cmd.output().expect("compile kv_tsan_bench");
    assert!(
        build.status.success(),
        "kv_tsan_bench compile failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&exe).arg("--tsan").output().expect("run kv_tsan_bench");
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success(),
        "kv_tsan_bench failed: stdout={stdout} stderr={}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(stdout.contains("REACTOR_CANCEL_WAKEUP: accept_rc=NetError::Cancelled"));
    assert!(stdout.contains("read_rc=NetError::Cancelled"));
    assert!(stdout.contains("open_sockets=0"));
    assert!(stdout.contains("ARVEL_KV_BENCH: reqs=2000/2000"));
}

// =========================================================================
// Step 3: Flagship HTTP/1.1 KV Server + 3 Real-World Native Struct Parity (5)
// =========================================================================

#[test]
fn v3b2_50_std_modules_all_parse_zero_errors() {
    let std_root = repo_root().join("std");
    let mods = ["vec", "str", "map", "fmt", "io", "fs", "env", "time", "sync", "net"];
    for m in mods {
        for ext in [format!("{m}.arvel.api"), format!("{m}.arvel.impl")] {
            let p = std_root.join(m).join(&ext);
            let src = std::fs::read_to_string(&p)
                .unwrap_or_else(|e| panic!("missing std file {}: {e}", p.display()));
            let parsed = arvel_syntax::parse_file(FileId::new(0), &src);
            assert!(
                !parsed.diags.has_errors(),
                "parse errors in std/{m}/{ext}: {:?}",
                parsed.diags.items()
            );
        }
    }
}

#[test]
fn v3b2_51_kv_server_pure_arvel_e2e_build_and_run() {
    let root = repo_root();
    let api = std::fs::read_to_string(root.join("examples/arvel-kv-server/server.arvel.api")).unwrap();
    let imp = std::fs::read_to_string(root.join("examples/arvel-kv-server/server.arvel.impl")).unwrap();
    let r = compile_and_run_arvel(
        "v3b2_51_kv",
        &[("server.arvel.api", &api), ("server.arvel.impl", &imp)],
        false,
    );
    assert_eq!(r, 7, "expected all 7 pure-ARVEL HTTP/1.1 KV checks to pass");
}

#[test]
fn v3b2_52_real_world_json_arena_native_structs_checksum() {
    let root = repo_root();
    let api = std::fs::read_to_string(root.join("bench/real-world/json-arena/arvel/dom.arvel.api")).unwrap();
    let imp = std::fs::read_to_string(root.join("bench/real-world/json-arena/arvel/dom.arvel.impl")).unwrap();
    let r = compile_and_run_arvel(
        "v3b2_52_json",
        &[("dom.arvel.api", &api), ("dom.arvel.impl", &imp)],
        false,
    );
    assert_eq!(r as u64, 0x0000b50c00402dca);
}

#[test]
fn v3b2_53_real_world_lru_kv_native_structs_checksum() {
    let root = repo_root();
    let api = std::fs::read_to_string(root.join("bench/real-world/lru-kv/arvel/cache.arvel.api")).unwrap();
    let imp = std::fs::read_to_string(root.join("bench/real-world/lru-kv/arvel/cache.arvel.impl")).unwrap();
    let r = compile_and_run_arvel(
        "v3b2_53_lru",
        &[("cache.arvel.api", &api), ("cache.arvel.impl", &imp)],
        false,
    );
    assert_eq!(r as u64, 0x000031872aea4a3a);
}

#[test]
fn v3b2_54_real_world_graph_sssp_native_structs_checksum() {
    let root = repo_root();
    let api = std::fs::read_to_string(root.join("bench/real-world/graph-sssp/arvel/dijkstra.arvel.api")).unwrap();
    let imp = std::fs::read_to_string(root.join("bench/real-world/graph-sssp/arvel/dijkstra.arvel.impl")).unwrap();
    let r = compile_and_run_arvel(
        "v3b2_54_sssp",
        &[("dijkstra.arvel.api", &api), ("dijkstra.arvel.impl", &imp)],
        false,
    );
    assert_eq!(r as u64, 0x0000a61f7dcaa91c);
}
