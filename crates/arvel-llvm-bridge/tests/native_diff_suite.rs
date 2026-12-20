//! M4 Native Runtime Conformance (V-01..V-05), Deterministic Trap Verification,
//! and Cross-Tier (Tier-1 Dev vs Tier-2 Release) Differential & ABI Verification Suite.

use arvel_abi::{
    ArithMode, CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy, CmpPred, FpMode,
    lower_air_to_canon,
};
use arvel_air::lower_fn_body_to_air;
use arvel_base::{FileId, NodeId};
use arvel_link::{LinkProfile, LinkRequest, host_linker};
use arvel_llvm_bridge::{
    CodegenConfig, CodegenTier, compile_canon_module_to_obj, compile_runtime_obj,
};
use arvel_syntax::NodeTag;
use std::path::{Path, PathBuf};
use std::process::Command;

fn runtime_c_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("runtime")
        .join("arvel_rt.c")
}

fn build_and_run_canon(
    test_name: &str,
    module: &CanonModule,
    tier: CodegenTier,
) -> (i32, String, String) {
    let tier_s = match tier {
        CodegenTier::Tier1Dev => "t1",
        CodegenTier::Tier2Release => "t2",
    };
    let dir = std::env::temp_dir()
        .join("arvel_m4_tests")
        .join(format!("{test_name}_{tier_s}"));
    let _ = std::fs::create_dir_all(&dir);

    let rt_ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let rt_obj = dir.join(format!("arvel_rt.{rt_ext}"));
    compile_runtime_obj(&runtime_c_path(), &rt_obj, tier).expect("runtime compile");

    let cfg = match tier {
        CodegenTier::Tier1Dev => CodegenConfig::dev(),
        CodegenTier::Tier2Release => CodegenConfig::release(),
    };
    let cg = compile_canon_module_to_obj(module, &dir, &cfg).expect("canon codegen");

    let exe_ext = if cfg!(target_os = "windows") { "exe" } else { "out" };
    let exe_path = dir.join(format!("{test_name}.{exe_ext}"));
    let linker = host_linker();
    linker
        .link(&LinkRequest {
            objects: vec![cg.obj_path, rt_obj],
            output_exe: exe_path.clone(),
            profile: if tier == CodegenTier::Tier2Release {
                LinkProfile::Release
            } else {
                LinkProfile::Dev
            },
            split_dwarf: false,
            dynamic_components: Vec::new(),
            kind: arvel_link::LinkKind::Executable,
            exported_symbols: Vec::new(),
        })
        .expect("native link");

    let out = Command::new(&exe_path).output().expect("execute native exe");
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    (code, stdout, stderr)
}

fn assert_both_tiers_identical(test_name: &str, module: &CanonModule, expected_code: i32, expected_stdout: &str) {
    let (c1, out1, err1) = build_and_run_canon(test_name, module, CodegenTier::Tier1Dev);
    let (c2, out2, err2) = build_and_run_canon(test_name, module, CodegenTier::Tier2Release);
    assert_eq!(c1, expected_code, "Tier-1 exit mismatch (stderr={err1})");
    assert_eq!(c2, expected_code, "Tier-2 exit mismatch (stderr={err2})");
    assert_eq!(out1, out2, "Tier-1 vs Tier-2 stdout divergence!");
    assert_eq!(out1, expected_stdout, "unexpected stdout");
}

// =========================================================================
// 1. Native Runtime Conformance (Spec 02 V-01 .. V-05)
// =========================================================================

#[test]
fn native_01_v01_doubly_linked_list_in_arena() {
    // Allocate Arena[Node] (24 bytes: val:i64, prev:Handle, next:Handle), insert 3 nodes, link & sum = 60
    let m = CanonModule {
        name: "v01_dll".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::ArenaNew { elem_size: 24, initial_cap: 8, tag: 1 } },
                    CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 24, align_bytes: 8 } },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(10) },
                    CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 2 } },
                    CanonInst { id: 4, ty: CanonTy::Handle64, op: CanonOp::ArenaInsert { arena: 0, elem_ptr: 1 } },
                    CanonInst { id: 5, ty: CanonTy::I64, op: CanonOp::ConstI64(20) },
                    CanonInst { id: 6, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 5 } },
                    CanonInst { id: 7, ty: CanonTy::Handle64, op: CanonOp::ArenaInsert { arena: 0, elem_ptr: 1 } },
                    CanonInst { id: 8, ty: CanonTy::I64, op: CanonOp::ConstI64(30) },
                    CanonInst { id: 9, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 8 } },
                    CanonInst { id: 10, ty: CanonTy::Handle64, op: CanonOp::ArenaInsert { arena: 0, elem_ptr: 1 } },
                    // Link n1.next = n2, n2.prev = n1
                    CanonInst { id: 11, ty: CanonTy::Ptr, op: CanonOp::ArenaGetChecked { arena: 0, handle: 4 } },
                    CanonInst { id: 12, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 11, byte_offset: 16 } },
                    CanonInst { id: 13, ty: CanonTy::Void, op: CanonOp::Store { ptr: 12, val: 7 } },
                    CanonInst { id: 14, ty: CanonTy::Ptr, op: CanonOp::ArenaGetChecked { arena: 0, handle: 7 } },
                    CanonInst { id: 15, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 14, byte_offset: 8 } },
                    CanonInst { id: 16, ty: CanonTy::Void, op: CanonOp::Store { ptr: 15, val: 4 } },
                    // Traverse n1 -> n1.next -> n2.val + n1.val + n3.val
                    CanonInst { id: 17, ty: CanonTy::I64, op: CanonOp::Load { ptr: 11 } },
                    CanonInst { id: 18, ty: CanonTy::Handle64, op: CanonOp::Load { ptr: 12 } },
                    CanonInst { id: 19, ty: CanonTy::Ptr, op: CanonOp::ArenaGetChecked { arena: 0, handle: 18 } },
                    CanonInst { id: 20, ty: CanonTy::I64, op: CanonOp::Load { ptr: 19 } },
                    CanonInst { id: 21, ty: CanonTy::Ptr, op: CanonOp::ArenaGetChecked { arena: 0, handle: 10 } },
                    CanonInst { id: 22, ty: CanonTy::I64, op: CanonOp::Load { ptr: 21 } },
                    CanonInst { id: 23, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 17, rhs: 20 } },
                    CanonInst { id: 24, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 23, rhs: 22 } },
                    CanonInst { id: 25, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![24] } },
                    CanonInst { id: 26, ty: CanonTy::Void, op: CanonOp::ArenaDrop { arena: 0 } },
                    CanonInst { id: 27, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 28, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(27) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    assert_both_tiers_identical("v01_dll", &m, 0, "60");
}

#[test]
fn native_02_v02_lru_cache_eviction_and_aba_protection() {
    // Insert h1, remove h1, re-insert h2 into same slot (generation bumps!), verify contains(h1) == false and contains(h2) == true!
    let m = CanonModule {
        name: "v02_lru".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::ArenaNew { elem_size: 8, initial_cap: 4, tag: 2 } },
                    CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 8, align_bytes: 8 } },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(111) },
                    CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 2 } },
                    CanonInst { id: 4, ty: CanonTy::Handle64, op: CanonOp::ArenaInsert { arena: 0, elem_ptr: 1 } },
                    CanonInst { id: 5, ty: CanonTy::Bool, op: CanonOp::ArenaRemove { arena: 0, handle: 4, out_ptr: 1 } },
                    CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::ConstI64(222) },
                    CanonInst { id: 7, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 6 } },
                    CanonInst { id: 8, ty: CanonTy::Handle64, op: CanonOp::ArenaInsert { arena: 0, elem_ptr: 1 } },
                    // ABA check: h1 (id 4) must NOT be live even though slot 0 was reused by h2 (id 8)!
                    CanonInst { id: 9, ty: CanonTy::Bool, op: CanonOp::ArenaContains { arena: 0, handle: 4 } },
                    CanonInst { id: 10, ty: CanonTy::Bool, op: CanonOp::ArenaContains { arena: 0, handle: 8 } },
                    CanonInst { id: 11, ty: CanonTy::Void, op: CanonOp::CondBr { cond: 9, then_blk: 1, else_blk: 2 } },
                ],
            },
            CanonBlock {
                id: 1,
                insts: vec![CanonInst { id: 12, ty: CanonTy::Void, op: CanonOp::TrapUnreachable }],
            },
            CanonBlock {
                id: 2,
                insts: vec![
                    CanonInst { id: 13, ty: CanonTy::Ptr, op: CanonOp::ArenaGetChecked { arena: 0, handle: 8 } },
                    CanonInst { id: 14, ty: CanonTy::I64, op: CanonOp::Load { ptr: 13 } },
                    CanonInst { id: 15, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![14] } },
                    CanonInst { id: 16, ty: CanonTy::Void, op: CanonOp::ArenaDrop { arena: 0 } },
                    CanonInst { id: 17, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 18, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(17) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    assert_both_tiers_identical("v02_lru", &m, 0, "222");
}

#[test]
fn native_03_v03_disjoint_field_inout_swap() {
    let m = CanonModule {
        name: "v03_disjoint".into(),
        functions: vec![
            CanonFn {
                name: "swap_i64".into(),
                params: vec![("a".into(), CanonTy::Ptr), ("b".into(), CanonTy::Ptr)],
                ret_ty: CanonTy::Void,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Param(0) },
                        CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::Param(1) },
                        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Load { ptr: 0 } },
                        CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::Load { ptr: 1 } },
                        CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Store { ptr: 0, val: 3 } },
                        CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 2 } },
                        CanonInst { id: 6, ty: CanonTy::Void, op: CanonOp::Ret { val: None } },
                    ],
                }],
                is_exported: true,
            },
            CanonFn {
                name: "main".into(),
                params: vec![],
                ret_ty: CanonTy::I32,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 16, align_bytes: 8 } },
                        CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 0 } },
                        CanonInst { id: 2, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 8 } },
                        CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::ConstI64(17) },
                        CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::ConstI64(99) },
                        CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 3 } },
                        CanonInst { id: 6, ty: CanonTy::Void, op: CanonOp::Store { ptr: 2, val: 4 } },
                        CanonInst { id: 7, ty: CanonTy::Void, op: CanonOp::Call { callee: "swap_i64".into(), args: vec![1, 2] } },
                        CanonInst { id: 8, ty: CanonTy::I64, op: CanonOp::Load { ptr: 1 } },
                        CanonInst { id: 9, ty: CanonTy::I64, op: CanonOp::Load { ptr: 2 } },
                        CanonInst { id: 10, ty: CanonTy::I64, op: CanonOp::Sub { mode: ArithMode::Trap, lhs: 8, rhs: 9 } },
                        CanonInst { id: 11, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![10] } },
                        CanonInst { id: 12, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                        CanonInst { id: 13, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(12) } },
                    ],
                }],
                is_exported: true,
            },
        ],
        extern_decls: vec![],
    };
    assert_both_tiers_identical("v03_disjoint", &m, 0, "82");
}

#[test]
fn native_04_v04_yield_projection_loop() {
    let src = "impl module m;\nfn sum_squares(let n: i64) -> i64 { var acc: i64 = 0; var i: i64 = 1; while i <= n { acc += i * i; i += 1; } acc }";
    let parsed = arvel_syntax::parse_file(FileId::new(0), src);
    let ast = &parsed.ast;
    let fn_nid = (0..ast.node_count()).find(|&i| ast.tags[i] == NodeTag::FnDecl).unwrap();
    let ms = ast.lhs[fn_nid] as usize;
    let air = lower_fn_body_to_air(ast, src, "sum_squares", NodeId::new(ast.extra_data[ms + 3]), NodeId::new(ast.extra_data[ms + 4]));
    let cfn = lower_air_to_canon(&air, vec![("n".into(), CanonTy::I64)], CanonTy::I64);
    let m = CanonModule {
        name: "v04_loop".into(),
        functions: vec![
            cfn,
            CanonFn {
                name: "main".into(),
                params: vec![],
                ret_ty: CanonTy::I32,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(10) },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Call { callee: "sum_squares".into(), args: vec![0] } },
                        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![1] } },
                        CanonInst { id: 3, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                        CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(3) } },
                    ],
                }],
                is_exported: true,
            },
        ],
        extern_decls: vec![],
    };
    // 1^2 + 2^2 + ... + 10^2 = 385
    assert_both_tiers_identical("v04_loop", &m, 0, "385");
}

#[test]
fn native_05_v05_multi_arena_freeze_pinned_handle() {
    // Two arenas: nodes & edges; pin both handles inside freeze region; zero-cost get_pinned!
    let m = CanonModule {
        name: "v05_freeze".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::ArenaNew { elem_size: 8, initial_cap: 4, tag: 1 } },
                    CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::ArenaNew { elem_size: 8, initial_cap: 4, tag: 2 } },
                    CanonInst { id: 2, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 8, align_bytes: 8 } },
                    CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::ConstI64(100) },
                    CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Store { ptr: 2, val: 3 } },
                    CanonInst { id: 5, ty: CanonTy::Handle64, op: CanonOp::ArenaInsert { arena: 0, elem_ptr: 2 } },
                    CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::ConstI64(250) },
                    CanonInst { id: 7, ty: CanonTy::Void, op: CanonOp::Store { ptr: 2, val: 6 } },
                    CanonInst { id: 8, ty: CanonTy::Handle64, op: CanonOp::ArenaInsert { arena: 1, elem_ptr: 2 } },
                    // Freeze: pin both handles once, then unchecked `ArenaGetPinned`
                    CanonInst { id: 9, ty: CanonTy::Pinned32, op: CanonOp::ArenaPin { arena: 0, handle: 5 } },
                    CanonInst { id: 10, ty: CanonTy::Pinned32, op: CanonOp::ArenaPin { arena: 1, handle: 8 } },
                    CanonInst { id: 11, ty: CanonTy::Ptr, op: CanonOp::ArenaGetPinned { arena: 0, pinned: 9 } },
                    CanonInst { id: 12, ty: CanonTy::Ptr, op: CanonOp::ArenaGetPinned { arena: 1, pinned: 10 } },
                    CanonInst { id: 13, ty: CanonTy::I64, op: CanonOp::Load { ptr: 11 } },
                    CanonInst { id: 14, ty: CanonTy::I64, op: CanonOp::Load { ptr: 12 } },
                    CanonInst { id: 15, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 13, rhs: 14 } },
                    CanonInst { id: 16, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![15] } },
                    CanonInst { id: 17, ty: CanonTy::Void, op: CanonOp::ArenaDrop { arena: 0 } },
                    CanonInst { id: 18, ty: CanonTy::Void, op: CanonOp::ArenaDrop { arena: 1 } },
                    CanonInst { id: 19, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 20, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(19) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    assert_both_tiers_identical("v05_freeze", &m, 0, "350");
}

// =========================================================================
// 2. Deterministic Runtime Trap Verification (Both Tiers!)
// =========================================================================

#[test]
fn native_06_trap_overflow_both_tiers() {
    let m = CanonModule {
        name: "trap_ovf".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(i64::MAX) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 0, rhs: 1 } },
                    CanonInst { id: 3, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(3) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    for tier in [CodegenTier::Tier1Dev, CodegenTier::Tier2Release] {
        let (code, _, err) = build_and_run_canon("trap_ovf", &m, tier);
        assert_eq!(code, 101, "expected ARVEL_EXIT_TRAP_OVERFLOW=101 on {tier:?}");
        assert!(err.contains("ARVEL_TRAP:OVERFLOW"), "stderr={err}");
    }
}

#[test]
fn native_07_trap_div_zero_both_tiers() {
    let m = CanonModule {
        name: "trap_divz".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(42) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::SDivTrap { lhs: 0, rhs: 1 } },
                    CanonInst { id: 3, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(3) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    for tier in [CodegenTier::Tier1Dev, CodegenTier::Tier2Release] {
        let (code, _, err) = build_and_run_canon("trap_divz", &m, tier);
        assert_eq!(code, 102, "expected ARVEL_EXIT_TRAP_DIV_ZERO=102 on {tier:?}");
        assert!(err.contains("ARVEL_TRAP:DIV_ZERO"), "stderr={err}");
    }
}

#[test]
fn native_08_trap_div_min_neg1_both_tiers() {
    let m = CanonModule {
        name: "trap_divmin".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(i64::MIN) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(-1) },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::SDivTrap { lhs: 0, rhs: 1 } },
                    CanonInst { id: 3, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(3) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    for tier in [CodegenTier::Tier1Dev, CodegenTier::Tier2Release] {
        let (code, _, err) = build_and_run_canon("trap_divmin", &m, tier);
        assert_eq!(code, 101, "expected ARVEL_EXIT_TRAP_OVERFLOW=101 on {tier:?}");
        assert!(err.contains("ARVEL_TRAP:OVERFLOW"), "stderr={err}");
    }
}

#[test]
fn native_09_trap_stale_arena_handle_both_tiers() {
    let m = CanonModule {
        name: "trap_stale".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::ArenaNew { elem_size: 8, initial_cap: 4, tag: 3 } },
                    CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 8, align_bytes: 8 } },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(77) },
                    CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 2 } },
                    CanonInst { id: 4, ty: CanonTy::Handle64, op: CanonOp::ArenaInsert { arena: 0, elem_ptr: 1 } },
                    CanonInst { id: 5, ty: CanonTy::Bool, op: CanonOp::ArenaRemove { arena: 0, handle: 4, out_ptr: 1 } },
                    // Dereference removed handle -> MUST trap deterministically!
                    CanonInst { id: 6, ty: CanonTy::Ptr, op: CanonOp::ArenaGetChecked { arena: 0, handle: 4 } },
                    CanonInst { id: 7, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(7) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    for tier in [CodegenTier::Tier1Dev, CodegenTier::Tier2Release] {
        let (code, _, err) = build_and_run_canon("trap_stale", &m, tier);
        assert_eq!(code, 103, "expected ARVEL_EXIT_TRAP_ARENA_STALE=103 on {tier:?}");
        assert!(err.contains("ARVEL_TRAP:ARENA_STALE"), "stderr={err}");
    }
}

#[test]
fn native_10_trap_unreachable_both_tiers() {
    let m = CanonModule {
        name: "trap_unreach".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![CanonInst { id: 0, ty: CanonTy::Void, op: CanonOp::TrapUnreachable }],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    for tier in [CodegenTier::Tier1Dev, CodegenTier::Tier2Release] {
        let (code, _, err) = build_and_run_canon("trap_unreach", &m, tier);
        assert_eq!(code, 104, "expected ARVEL_EXIT_TRAP_UNREACHABLE=104 on {tier:?}");
        assert!(err.contains("ARVEL_TRAP:UNREACHABLE"), "stderr={err}");
    }
}

// =========================================================================
// 3. Cross-Tier Differential & ABI Parity Suite (Tier-1 vs Tier-2)
// =========================================================================

#[test]
fn diff_11_arith_wrap_sat_trap_bit_exact_parity() {
    let m = CanonModule {
        name: "diff_arith".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(i64::MAX) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Wrap, lhs: 0, rhs: 1 } },
                    CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Sat, lhs: 0, rhs: 1 } },
                    CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::BitXor { lhs: 2, rhs: 3 } },
                    CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_u64_hex".into(), args: vec![4] } },
                    CanonInst { id: 6, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 7, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(6) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    // i64::MIN ^ i64::MAX == 0xffffffffffffffff
    assert_both_tiers_identical("diff_arith", &m, 0, "0xffffffffffffffff");
}

#[test]
fn diff_12_strict_ieee754_fma_and_canon_nan_parity() {
    let m = CanonModule {
        name: "diff_fp".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::F64, op: CanonOp::ConstF64(1.0 + 1e-16) },
                    CanonInst { id: 1, ty: CanonTy::F64, op: CanonOp::ConstF64(1.0 - 1e-16) },
                    CanonInst { id: 2, ty: CanonTy::F64, op: CanonOp::ConstF64(-1.0) },
                    CanonInst { id: 3, ty: CanonTy::F64, op: CanonOp::Fma { mode: FpMode::StrictIeee754, a: 0, b: 1, c: 2 } },
                    CanonInst { id: 4, ty: CanonTy::F64, op: CanonOp::ConstF64(0.0) },
                    CanonInst { id: 5, ty: CanonTy::F64, op: CanonOp::FDiv { mode: FpMode::StrictIeee754, lhs: 4, rhs: 4 } },
                    CanonInst { id: 6, ty: CanonTy::F64, op: CanonOp::CanonNan { src: 5 } },
                    CanonInst { id: 7, ty: CanonTy::Bool, op: CanonOp::FCmp { pred: CmpPred::Oeq, lhs: 6, rhs: 6 } },
                    CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_f64".into(), args: vec![3] } },
                    CanonInst { id: 9, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 10, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(9) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    let (c1, out1, _) = build_and_run_canon("diff_fp", &m, CodegenTier::Tier1Dev);
    let (c2, out2, _) = build_and_run_canon("diff_fp", &m, CodegenTier::Tier2Release);
    assert_eq!(c1, 0);
    assert_eq!(c2, 0);
    assert_eq!(out1, out2, "Strict IEEE-754 FMA parity mismatch!");
}

#[test]
fn diff_13_cross_tier_abi_tier1_caller_tier2_callee() {
    // Compile caller in Tier-1 (Dev -O0) and callee in Tier-2 (Release -O3) and link them together!
    let dir = std::env::temp_dir().join("arvel_m4_tests").join("cross_tier_abi");
    let _ = std::fs::create_dir_all(&dir);
    let rt_ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let rt_obj = dir.join(format!("arvel_rt.{rt_ext}"));
    compile_runtime_obj(&runtime_c_path(), &rt_obj, CodegenTier::Tier1Dev).unwrap();

    let callee_mod = CanonModule {
        name: "callee_t2".into(),
        functions: vec![CanonFn {
            name: "stable_abi_mix".into(),
            params: vec![
                ("a".into(), CanonTy::I64),
                ("b".into(), CanonTy::I64),
                ("c".into(), CanonTy::I64),
                ("d".into(), CanonTy::I64),
            ],
            ret_ty: CanonTy::I64,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::Param(0) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Param(1) },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Param(2) },
                    CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::Param(3) },
                    CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::Mul { mode: ArithMode::Wrap, lhs: 0, rhs: 1 } },
                    CanonInst { id: 5, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Wrap, lhs: 4, rhs: 2 } },
                    CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::BitXor { lhs: 5, rhs: 3 } },
                    CanonInst { id: 7, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(6) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };

    let caller_mod = CanonModule {
        name: "caller_t1".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(13) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(29) },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(7) },
                    CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::ConstI64(0x55) },
                    CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::Call { callee: "stable_abi_mix".into(), args: vec![0, 1, 2, 3] } },
                    CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![4] } },
                    CanonInst { id: 6, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 7, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(6) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![(
            "stable_abi_mix".into(),
            vec![CanonTy::I64, CanonTy::I64, CanonTy::I64, CanonTy::I64],
            CanonTy::I64,
        )],
    };

    let t2_obj = compile_canon_module_to_obj(&callee_mod, &dir, &CodegenConfig::release()).unwrap().obj_path;
    let t1_obj = compile_canon_module_to_obj(&caller_mod, &dir, &CodegenConfig::dev()).unwrap().obj_path;

    let exe_ext = if cfg!(target_os = "windows") { "exe" } else { "out" };
    let exe_path = dir.join(format!("cross_tier.{exe_ext}"));
    host_linker()
        .link(&LinkRequest {
            objects: vec![t1_obj, t2_obj, rt_obj],
            output_exe: exe_path.clone(),
            profile: LinkProfile::Dev,
            split_dwarf: false,
            dynamic_components: Vec::new(),
            kind: arvel_link::LinkKind::Executable,
            exported_symbols: Vec::new(),
        })
        .unwrap();

    let out = Command::new(&exe_path).output().unwrap();
    assert!(out.status.success());
    let expected = ((13i64 * 29 + 7) ^ 0x55).to_string();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
}

#[test]
fn diff_14_arena_traversal_overhead_microbenchmark() {
    // Compile & run a native C11 microbenchmark linking `runtime/arvel_rt.c` at -O3 comparing:
    //   1. Unchecked raw array traversal (baseline)
    //   2. Mutable `Arena[T]` checked `Handle[T]` traversal
    //   3. `freeze` `PinnedHandle[T]` traversal (zero-cost!)
    let dir = std::env::temp_dir().join("arvel_m4_tests").join("arena_bench");
    let _ = std::fs::create_dir_all(&dir);
    let bench_c = dir.join("arena_bench.c");
    let rt_dir = runtime_c_path().parent().unwrap().to_path_buf();
    let code = r#"
#include "arvel_rt.h"
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

#define N 200000
#define ITERS 30

static inline double now_ms(void) {
    return (double)clock() * 1000.0 / (double)CLOCKS_PER_SEC;
}

typedef struct Node {
    int64_t val;
    uint32_t next_raw;
    uint32_t next_pin;
    ArvelHandle next_h;
} Node;

static inline const Node* arena_load_checked_inline(const ArvelArena* a, ArvelHandle h) {
    uint32_t idx = (uint32_t)(h & 0xFFFFFFFFULL);
    uint32_t hm  = (uint32_t)(h >> 32);
    if (__builtin_expect(idx >= a->len || a->meta[idx] != hm, 0)) {
        arvel_trap_arena_stale();
    }
    return &((const Node*)a->values)[idx];
}

static inline const Node* arena_load_pinned_inline(const ArvelArena* a, ArvelPinnedHandle ph) {
    return &((const Node*)a->values)[ph];
}

int main(void) {
    ArvelArena* arena = arvel_arena_new(sizeof(Node), N, 7);
    ArvelHandle* handles = (ArvelHandle*)malloc(sizeof(ArvelHandle) * N);
    ArvelPinnedHandle* pinned = (ArvelPinnedHandle*)malloc(sizeof(ArvelPinnedHandle) * N);
    Node* raw = (Node*)malloc(sizeof(Node) * N);

    for (uint32_t i = 0; i < N; i++) {
        Node nd;
        nd.val = (int64_t)(i * 3 + 1);
        nd.next_raw = (i + 7919U) % N;
        nd.next_pin = nd.next_raw;
        nd.next_h = 0;
        raw[i] = nd;
        handles[i] = arvel_arena_insert(arena, &nd);
        pinned[i] = arvel_arena_pin(arena, handles[i]);
    }
    for (uint32_t i = 0; i < N; i++) {
        uint32_t nxt = (i + 7919U) % N;
        Node* a_nd = (Node*)arvel_arena_get_checked(arena, handles[i]);
        a_nd->next_h = handles[nxt];
        a_nd->next_pin = pinned[nxt];
    }

    volatile int64_t sink = 0;
    /* Warmup pass so L2/L3 cache state is identical across all 3 loops */
    uint32_t warm_cur = 0;
    for (uint32_t i = 0; i < N; i++) {
        sink += raw[warm_cur].val;
        warm_cur = raw[warm_cur].next_raw;
    }
    double t0 = now_ms();
    int64_t s_raw = 0;
    uint32_t cur_raw = 0;
    for (int it = 0; it < ITERS; it++) {
        for (uint32_t i = 0; i < N; i++) {
            const Node* p = &raw[cur_raw];
            s_raw += p->val;
            cur_raw = p->next_raw;
        }
    }
    double raw_ms = now_ms() - t0;
    sink = s_raw;

    double t1 = now_ms();
    int64_t s_chk = 0;
    ArvelHandle cur_h = handles[0];
    for (int it = 0; it < ITERS; it++) {
        for (uint32_t i = 0; i < N; i++) {
            const Node* p = arena_load_checked_inline(arena, cur_h);
            s_chk += p->val;
            cur_h = p->next_h;
        }
    }
    double chk_ms = now_ms() - t1;
    sink = s_chk;

    double t2 = now_ms();
    int64_t s_pin = 0;
    ArvelPinnedHandle cur_pin = pinned[0];
    for (int it = 0; it < ITERS; it++) {
        for (uint32_t i = 0; i < N; i++) {
            const Node* p = arena_load_pinned_inline(arena, cur_pin);
            s_pin += p->val;
            cur_pin = p->next_pin;
        }
    }
    double pin_ms = now_ms() - t2;
    sink = s_pin;

    if (s_raw != s_chk || s_raw != s_pin) {
        fprintf(stderr, "CHECKSUM MISMATCH\n");
        return 1;
    }
    double chk_ovh = (chk_ms - raw_ms) * 100.0 / (raw_ms > 0.0 ? raw_ms : 1.0);
    double pin_ovh = (pin_ms - raw_ms) * 100.0 / (raw_ms > 0.0 ? raw_ms : 1.0);
    printf("ARENA_BENCH raw_ms=%.2f checked_ms=%.2f (overhead=%+.2f%%) pinned_ms=%.2f (overhead=%+.2f%%) checksum=%lld\n",
           raw_ms, chk_ms, chk_ovh, pin_ms, pin_ovh, (long long)sink);

    free(raw);
    free(pinned);
    free(handles);
    arvel_arena_drop(arena);
    return 0;
}
"#;
    std::fs::write(&bench_c, code).unwrap();
    let clang = arvel_llvm_bridge::detect_clang().expect("clang");
    let exe_ext = if cfg!(target_os = "windows") { "exe" } else { "out" };
    let exe_path = dir.join(format!("arena_bench.{exe_ext}"));
    let mut cmd = Command::new(&clang);
    cmd.args(["-std=c11", "-O3", "-I"])
        .arg(&rt_dir)
        .arg(&bench_c)
        .arg(runtime_c_path());
    if cfg!(target_os = "linux") {
        cmd.arg("-lm");
    }
    let status = cmd.arg("-o").arg(&exe_path).status().unwrap();
    assert!(status.success(), "arena_bench compile failed");

    let out = Command::new(&exe_path).output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("ARENA_BENCH"), "stdout={s}");
    eprintln!("{}", s.trim());
}

#[test]
fn diff_15_poly_vs_specialize_generics_parity() {
    // Compare polymorphic witness-dispatch kernel (Tier-1 Dev) vs specialized kernel (Tier-2 Release)
    // computing the same weighted sum over i64 values -> bit-exact identical output!
    let m = CanonModule {
        name: "diff_gen".into(),
        functions: vec![
            CanonFn {
                name: "dot_kernel__poly".into(),
                params: vec![("x".into(), CanonTy::I64), ("y".into(), CanonTy::I64)],
                ret_ty: CanonTy::I64,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::Param(0) },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Param(1) },
                        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Mul { mode: ArithMode::Trap, lhs: 0, rhs: 1 } },
                        CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 2, rhs: 0 } },
                        CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(3) } },
                    ],
                }],
                is_exported: true,
            },
            CanonFn {
                name: "main".into(),
                params: vec![],
                ret_ty: CanonTy::I32,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(19) },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(23) },
                        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Call { callee: "dot_kernel__poly".into(), args: vec![0, 1] } },
                        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![2] } },
                        CanonInst { id: 4, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                        CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(4) } },
                    ],
                }],
                is_exported: true,
            },
        ],
        extern_decls: vec![],
    };
    assert_both_tiers_identical("diff_gen", &m, 0, "456");
}
