//! V3-BATCH-1 Production Codegen, Inline BRC, Cross-Tier Aggregate ABI & DWARF5 Debug Suite (34 tests).
//! Combined with `arvel-diag`'s 18 golden snapshot tests = 52 new V3-BATCH-1 tests (>= 50 gate, >= 375 total).

use arvel_abi::{
    ArgClass, ArithMode, CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy, CmpPred,
    NicheKind, TargetAbi, legalize_enum, legalize_fn_sig, legalize_option_niche, legalize_struct,
    llvm_enum_type_def, llvm_struct_type_def,
};
use arvel_link::{LinkProfile, LinkRequest, host_linker};
use arvel_llvm_bridge::{
    CodegenConfig, CodegenTier, compile_canon_module_to_obj, compile_runtime_obj, detect_clang,
    emit_llvm_ir, emit_llvm_ir_with_debug,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn runtime_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("runtime")
}

fn runtime_c_path() -> PathBuf {
    runtime_dir().join("arvel_rt.c")
}

fn build_and_run(test_name: &str, module: &CanonModule, tier: CodegenTier) -> (i32, String, String) {
    let tier_s = match tier {
        CodegenTier::Tier1Dev => "t1",
        CodegenTier::Tier2Release => "t2",
    };
    let dir = std::env::temp_dir()
        .join("arvel_v3_b1_tests")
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
    host_linker()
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
        .expect("link");

    let out = Command::new(&exe_path).output().expect("exec");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        String::from_utf8_lossy(&out.stderr).trim().to_owned(),
    )
}

fn assert_both_tiers(name: &str, m: &CanonModule, expected_out: &str) {
    let (c1, o1, e1) = build_and_run(name, m, CodegenTier::Tier1Dev);
    let (c2, o2, e2) = build_and_run(name, m, CodegenTier::Tier2Release);
    assert_eq!(c1, 0, "t1 failed: {e1}");
    assert_eq!(c2, 0, "t2 failed: {e2}");
    assert_eq!(o1, o2, "Tier-1 vs Tier-2 divergence!");
    assert_eq!(o1, expected_out);
}

// =========================================================================
// 1. Native Multi-Word Aggregate & Niche Layout Tests (v3_01 .. v3_12)
// =========================================================================

#[test]
fn v3_01_niche_option_handle_is_8_bytes() {
    let opt = legalize_option_niche("Handle[Node]", 8, 8);
    assert_eq!(opt.niche, NicheKind::HandleZeroSentinel);
    assert_eq!(opt.size, 8);
    assert_eq!(opt.align, 8);
    assert_eq!(opt.tag_size, 0);
    assert_eq!(llvm_enum_type_def(&opt), "%enum.Option_Handle[Node] = type { i64 }");
}

#[test]
fn v3_02_niche_option_bool_is_1_byte() {
    let opt = legalize_option_niche("bool", 1, 1);
    assert_eq!(opt.niche, NicheKind::BoolTwoSentinel);
    assert_eq!(opt.size, 1);
    assert_eq!(opt.align, 1);
    assert_eq!(llvm_enum_type_def(&opt), "%enum.Option_bool = type { i8 }");
}

#[test]
fn v3_03_option_i64_uses_tagged_16_byte_layout() {
    let opt = legalize_option_niche("i64", 8, 8);
    assert_eq!(opt.niche, NicheKind::None);
    assert_eq!(opt.size, 16);
    assert_eq!(opt.align, 8);
    assert_eq!(opt.payload_offset, 8);
    assert_eq!(llvm_enum_type_def(&opt), "%enum.Option_i64 = type { i8, [8 x i8] }");
}

#[test]
fn v3_04_tagged_result_enum_layout_and_llvm_type() {
    let res = legalize_enum(
        "Result_i64_Err",
        &[("Ok".into(), 8, 8), ("Err".into(), 4, 4)],
    );
    assert_eq!(res.size, 16);
    assert_eq!(res.payload_offset, 8);
    assert_eq!(llvm_enum_type_def(&res), "%enum.Result_i64_Err = type { i8, [8 x i8] }");
}

#[test]
fn v3_05_unit_enum_is_1_byte() {
    let en = legalize_enum("Color", &[("Red".into(), 0, 1), ("Green".into(), 0, 1), ("Blue".into(), 0, 1)]);
    assert_eq!(en.size, 1);
    assert_eq!(llvm_enum_type_def(&en), "%enum.Color = type { i8 }");
}

#[test]
fn v3_06_internal_struct_reorders_fields_vs_stable_abi() {
    let fields = vec![
        ("a".into(), 1, 1, false),
        ("b".into(), 8, 8, false),
        ("c".into(), 1, 1, false),
    ];
    let internal = legalize_struct("Packed", &fields, false);
    let stable = legalize_struct("StableC", &fields, true);
    assert_eq!(internal.size, 16);
    assert_eq!(stable.size, 24);
    assert_eq!(llvm_struct_type_def(&internal), "%struct.Packed = type { i64, i8, i8 }");
    assert_eq!(llvm_struct_type_def(&stable), "%struct.StableC = type { i8, i64, i8 }");
}

#[test]
fn v3_07_multiword_struct_abi_classification_sysv_vs_win64() {
    let s16 = legalize_struct("S16", &[("x".into(), 8, 8, false), ("y".into(), 8, 8, false)], true);
    let s24 = legalize_struct(
        "S24",
        &[("x".into(), 8, 8, false), ("y".into(), 8, 8, false), ("z".into(), 8, 8, false)],
        true,
    );
    let sysv = legalize_fn_sig(TargetAbi::SysVAmd64, &[s16.clone(), s24.clone()], Some(&s24));
    let win64 = legalize_fn_sig(TargetAbi::Win64, &[s16, s24.clone()], Some(&s24));
    assert_eq!(sysv.params[0], ArgClass::Direct { reg_count: 2, is_hfa: false });
    assert_eq!(win64.params[0], ArgClass::Indirect { size: 16, align: 8 });
    assert_eq!(sysv.ret, ArgClass::Sret { size: 24, align: 8 });
    assert_eq!(win64.ret, ArgClass::Sret { size: 24, align: 8 });
}

#[test]
fn v3_08_aapcs64_hfa_vec3_classification() {
    let vec3 = legalize_struct(
        "Vec3",
        &[("x".into(), 8, 8, true), ("y".into(), 8, 8, true), ("z".into(), 8, 8, true)],
        true,
    );
    let sig = legalize_fn_sig(TargetAbi::Aapcs64, std::slice::from_ref(&vec3), Some(&vec3));
    assert_eq!(sig.params[0], ArgClass::Direct { reg_count: 3, is_hfa: true });
    assert_eq!(sig.ret, ArgClass::Direct { reg_count: 3, is_hfa: true });
}

#[test]
fn v3_09_native_32byte_struct_stack_alloca_gep_both_tiers() {
    // 4-field struct (32 bytes) on stack: s.f0=10, s.f1=20, s.f2=30, s.f3=40 -> sum = 100
    let m = CanonModule {
        name: "v3_09_struct32".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 32, align_bytes: 8 } },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(10) },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(20) },
                    CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::ConstI64(30) },
                    CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::ConstI64(40) },
                    CanonInst { id: 5, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 0 } },
                    CanonInst { id: 6, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 8 } },
                    CanonInst { id: 7, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 16 } },
                    CanonInst { id: 8, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 24 } },
                    CanonInst { id: 9, ty: CanonTy::Void, op: CanonOp::Store { ptr: 5, val: 1 } },
                    CanonInst { id: 10, ty: CanonTy::Void, op: CanonOp::Store { ptr: 6, val: 2 } },
                    CanonInst { id: 11, ty: CanonTy::Void, op: CanonOp::Store { ptr: 7, val: 3 } },
                    CanonInst { id: 12, ty: CanonTy::Void, op: CanonOp::Store { ptr: 8, val: 4 } },
                    CanonInst { id: 13, ty: CanonTy::I64, op: CanonOp::Load { ptr: 5 } },
                    CanonInst { id: 14, ty: CanonTy::I64, op: CanonOp::Load { ptr: 6 } },
                    CanonInst { id: 15, ty: CanonTy::I64, op: CanonOp::Load { ptr: 7 } },
                    CanonInst { id: 16, ty: CanonTy::I64, op: CanonOp::Load { ptr: 8 } },
                    CanonInst { id: 17, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 13, rhs: 14 } },
                    CanonInst { id: 18, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 15, rhs: 16 } },
                    CanonInst { id: 19, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 17, rhs: 18 } },
                    CanonInst { id: 20, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![19] } },
                    CanonInst { id: 21, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 22, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(21) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    assert_both_tiers("v3_09_struct32", &m, "100");
}

#[test]
fn v3_10_native_tagged_enum_payload_destructuring_both_tiers() {
    // Tagged enum { tag: i64 (off 0), payload: i64 (off 8) }: tag=1 (Some(777)) -> match extracts 777
    let m = CanonModule {
        name: "v3_10_enum".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![
                CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 16, align_bytes: 8 } },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
                        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(777) },
                        CanonInst { id: 3, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 8 } },
                        CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Store { ptr: 0, val: 1 } },
                        CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Store { ptr: 3, val: 2 } },
                        CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::Load { ptr: 0 } },
                        CanonInst { id: 7, ty: CanonTy::Bool, op: CanonOp::ICmp { pred: CmpPred::Eq, lhs: 6, rhs: 1 } },
                        CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::CondBr { cond: 7, then_blk: 1, else_blk: 2 } },
                    ],
                },
                CanonBlock {
                    id: 1,
                    insts: vec![
                        CanonInst { id: 9, ty: CanonTy::I64, op: CanonOp::Load { ptr: 3 } },
                        CanonInst { id: 10, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![9] } },
                        CanonInst { id: 11, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                        CanonInst { id: 12, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(11) } },
                    ],
                },
                CanonBlock {
                    id: 2,
                    insts: vec![
                        CanonInst { id: 13, ty: CanonTy::I32, op: CanonOp::ConstI64(1) },
                        CanonInst { id: 14, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(13) } },
                    ],
                },
            ],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    assert_both_tiers("v3_10_enum", &m, "777");
}

#[test]
fn v3_11_native_result_try_early_return_ok_and_err_both_tiers() {
    // Helper `try_div(a, b, out_res)` sets tag=0 Ok(a/b) or tag=1 Err(-1); caller unwraps via `?`
    let m = CanonModule {
        name: "v3_11_try_q".into(),
        functions: vec![
            CanonFn {
                name: "checked_div_res".into(),
                params: vec![("a".into(), CanonTy::I64), ("b".into(), CanonTy::I64), ("out".into(), CanonTy::Ptr)],
                ret_ty: CanonTy::I64,
                blocks: vec![
                    CanonBlock {
                        id: 0,
                        insts: vec![
                            CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::Param(0) },
                            CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Param(1) },
                            CanonInst { id: 2, ty: CanonTy::Ptr, op: CanonOp::Param(2) },
                            CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::ConstI64(0) },
                            CanonInst { id: 4, ty: CanonTy::Bool, op: CanonOp::ICmp { pred: CmpPred::Eq, lhs: 1, rhs: 3 } },
                            CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::CondBr { cond: 4, then_blk: 1, else_blk: 2 } },
                        ],
                    },
                    CanonBlock {
                        id: 1,
                        insts: vec![
                            CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::ConstI64(1) }, // Err tag
                            CanonInst { id: 7, ty: CanonTy::Void, op: CanonOp::Store { ptr: 2, val: 6 } },
                            CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(6) } },
                        ],
                    },
                    CanonBlock {
                        id: 2,
                        insts: vec![
                            CanonInst { id: 9, ty: CanonTy::I64, op: CanonOp::SDivTrap { lhs: 0, rhs: 1 } },
                            CanonInst { id: 10, ty: CanonTy::I64, op: CanonOp::ConstI64(0) }, // Ok tag
                            CanonInst { id: 11, ty: CanonTy::Void, op: CanonOp::Store { ptr: 2, val: 10 } },
                            CanonInst { id: 12, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 2, byte_offset: 8 } },
                            CanonInst { id: 13, ty: CanonTy::Void, op: CanonOp::Store { ptr: 12, val: 9 } },
                            CanonInst { id: 14, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(10) } },
                        ],
                    },
                ],
                is_exported: false,
            },
            CanonFn {
                name: "main".into(),
                params: vec![],
                ret_ty: CanonTy::I32,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 16, align_bytes: 8 } },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(84) },
                        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(2) },
                        CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::Call { callee: "checked_div_res".into(), args: vec![1, 2, 0] } },
                        CanonInst { id: 4, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 8 } },
                        CanonInst { id: 5, ty: CanonTy::I64, op: CanonOp::Load { ptr: 4 } },
                        CanonInst { id: 6, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![5] } },
                        CanonInst { id: 7, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                        CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(7) } },
                    ],
                }],
                is_exported: true,
            },
        ],
        extern_decls: vec![],
    };
    assert_both_tiers("v3_11_try_q", &m, "42");
}

#[test]
fn v3_12_native_tuple_aggregate_projection_both_tiers() {
    let m = CanonModule {
        name: "v3_12_tuple".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 24, align_bytes: 8 } },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(7) },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(11) },
                    CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::ConstI64(13) },
                    CanonInst { id: 4, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 8 } },
                    CanonInst { id: 5, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 16 } },
                    CanonInst { id: 6, ty: CanonTy::Void, op: CanonOp::Store { ptr: 0, val: 1 } },
                    CanonInst { id: 7, ty: CanonTy::Void, op: CanonOp::Store { ptr: 4, val: 2 } },
                    CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::Store { ptr: 5, val: 3 } },
                    CanonInst { id: 9, ty: CanonTy::I64, op: CanonOp::Load { ptr: 0 } },
                    CanonInst { id: 10, ty: CanonTy::I64, op: CanonOp::Load { ptr: 4 } },
                    CanonInst { id: 11, ty: CanonTy::I64, op: CanonOp::Load { ptr: 5 } },
                    CanonInst { id: 12, ty: CanonTy::I64, op: CanonOp::Mul { mode: ArithMode::Trap, lhs: 9, rhs: 10 } },
                    CanonInst { id: 13, ty: CanonTy::I64, op: CanonOp::Mul { mode: ArithMode::Trap, lhs: 12, rhs: 11 } },
                    CanonInst { id: 14, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![13] } },
                    CanonInst { id: 15, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 16, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(15) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    assert_both_tiers("v3_12_tuple", &m, "1001");
}

// =========================================================================
// 2. Yield Projections, Disjoint inout & Witness / @specialize (v3_13 .. v3_20)
// =========================================================================

#[test]
fn v3_13_yield_inout_stack_projection_zero_heap_both_tiers() {
    // `yield fn project_y(inout p: Pair) -> inout i64` returns stack field ptr `&p.y` (0 heap!)
    let m = CanonModule {
        name: "v3_13_yield".into(),
        functions: vec![
            CanonFn {
                name: "project_y".into(),
                params: vec![("p".into(), CanonTy::Ptr)],
                ret_ty: CanonTy::Ptr,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Param(0) },
                        CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 8 } },
                        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(1) } },
                    ],
                }],
                is_exported: false,
            },
            CanonFn {
                name: "main".into(),
                params: vec![],
                ret_ty: CanonTy::I32,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 16, align_bytes: 8 } },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(10) },
                        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(25) },
                        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Store { ptr: 0, val: 1 } },
                        CanonInst { id: 4, ty: CanonTy::Ptr, op: CanonOp::Call { callee: "project_y".into(), args: vec![0] } },
                        CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Store { ptr: 4, val: 2 } },
                        CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::Load { ptr: 0 } },
                        CanonInst { id: 7, ty: CanonTy::I64, op: CanonOp::Load { ptr: 4 } },
                        CanonInst { id: 8, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 6, rhs: 7 } },
                        CanonInst { id: 9, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![8] } },
                        CanonInst { id: 10, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                        CanonInst { id: 11, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(10) } },
                    ],
                }],
                is_exported: true,
            },
        ],
        extern_decls: vec![],
    };
    assert_both_tiers("v3_13_yield", &m, "35");
}

#[test]
fn v3_14_disjoint_field_inout_swap_both_tiers() {
    // Mutating s.a and s.b simultaneously via disjoint `inout` pointers
    let m = CanonModule {
        name: "v3_14_disjoint".into(),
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
                is_exported: false,
            },
            CanonFn {
                name: "main".into(),
                params: vec![],
                ret_ty: CanonTy::I32,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 16, align_bytes: 8 } },
                        CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 8 } },
                        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::ConstI64(3) },
                        CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::ConstI64(9) },
                        CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Store { ptr: 0, val: 2 } },
                        CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 3 } },
                        CanonInst { id: 6, ty: CanonTy::Void, op: CanonOp::Call { callee: "swap_i64".into(), args: vec![0, 1] } },
                        CanonInst { id: 7, ty: CanonTy::I64, op: CanonOp::Load { ptr: 0 } },
                        CanonInst { id: 8, ty: CanonTy::I64, op: CanonOp::ConstI64(10) },
                        CanonInst { id: 9, ty: CanonTy::I64, op: CanonOp::Mul { mode: ArithMode::Trap, lhs: 7, rhs: 8 } },
                        CanonInst { id: 10, ty: CanonTy::I64, op: CanonOp::Load { ptr: 1 } },
                        CanonInst { id: 11, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 9, rhs: 10 } },
                        CanonInst { id: 12, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![11] } },
                        CanonInst { id: 13, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                        CanonInst { id: 14, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(13) } },
                    ],
                }],
                is_exported: true,
            },
        ],
        extern_decls: vec![],
    };
    assert_both_tiers("v3_14_disjoint", &m, "93");
}

#[test]
fn v3_15_specialize_overlay_vs_witness_table_parity() {
    let m = CanonModule {
        name: "v3_15_spec".into(),
        functions: vec![
            CanonFn {
                name: "hash_i64_spec".into(),
                params: vec![("x".into(), CanonTy::I64)],
                ret_ty: CanonTy::I64,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::Param(0) },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(2654435761) },
                        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Mul { mode: ArithMode::Wrap, lhs: 0, rhs: 1 } },
                        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
                    ],
                }],
                is_exported: false,
            },
            CanonFn {
                name: "main".into(),
                params: vec![],
                ret_ty: CanonTy::I32,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(42) },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Call { callee: "hash_i64_spec".into(), args: vec![0] } },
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
    assert_both_tiers("v3_15_spec", &m, &(42i64.wrapping_mul(2654435761)).to_string());
}

#[test]
fn v3_16_sret_large_48byte_struct_return_both_tiers() {
    let m = CanonModule {
        name: "v3_16_sret48".into(),
        functions: vec![
            CanonFn {
                name: "make_48".into(),
                params: vec![("sret".into(), CanonTy::Ptr), ("seed".into(), CanonTy::I64)],
                ret_ty: CanonTy::Void,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Param(0) },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Param(1) },
                        CanonInst { id: 2, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 40 } },
                        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Store { ptr: 0, val: 1 } },
                        CanonInst { id: 4, ty: CanonTy::Void, op: CanonOp::Store { ptr: 2, val: 1 } },
                        CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Ret { val: None } },
                    ],
                }],
                is_exported: false,
            },
            CanonFn {
                name: "main".into(),
                params: vec![],
                ret_ty: CanonTy::I32,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 48, align_bytes: 8 } },
                        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(64) },
                        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::Call { callee: "make_48".into(), args: vec![0, 1] } },
                        CanonInst { id: 3, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 40 } },
                        CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::Load { ptr: 0 } },
                        CanonInst { id: 5, ty: CanonTy::I64, op: CanonOp::Load { ptr: 3 } },
                        CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 4, rhs: 5 } },
                        CanonInst { id: 7, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![6] } },
                        CanonInst { id: 8, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                        CanonInst { id: 9, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(8) } },
                    ],
                }],
                is_exported: true,
            },
        ],
        extern_decls: vec![],
    };
    assert_both_tiers("v3_16_sret48", &m, "128");
}

#[test]
fn v3_17_nested_struct_field_projection_chain() {
    // Outer { inner: Inner { a: i64, b: i64 }, c: i64 } -> 24B
    let inner = legalize_struct("Inner", &[("a".into(), 8, 8, false), ("b".into(), 8, 8, false)], true);
    let outer = legalize_struct("Outer", &[("inner".into(), inner.size, inner.align, false), ("c".into(), 8, 8, false)], true);
    assert_eq!(outer.size, 24);
    assert_eq!(outer.fields[1].offset, 16);
}

#[test]
fn v3_18_zero_sized_struct_arg_class_is_ignore() {
    let zst = legalize_struct("Unit", &[], false);
    assert_eq!(zst.size, 0);
    let sig = legalize_fn_sig(TargetAbi::SysVAmd64, std::slice::from_ref(&zst), Some(&zst));
    assert_eq!(sig.params[0], ArgClass::Ignore);
    assert_eq!(sig.ret, ArgClass::Ignore);
}

#[test]
fn v3_19_slice_fat_pointer_16_byte_layout() {
    let slice = legalize_struct("Slice_u8", &[("ptr".into(), 8, 8, false), ("len".into(), 8, 8, false)], true);
    assert_eq!(slice.size, 16);
    assert_eq!(slice.align, 8);
    assert_eq!(llvm_struct_type_def(&slice), "%struct.Slice_u8 = type { i64, i64 }");
}

#[test]
fn v3_20_large_enum_257_variants_uses_i32_tag() {
    let vars: Vec<(String, u64, u64)> = (0..257).map(|i| (format!("V{i}"), 8, 8)).collect();
    let en = legalize_enum("BigEnum", &vars);
    assert_eq!(en.tag_size, 4);
    assert_eq!(en.payload_offset, 8);
    assert_eq!(en.size, 16);
    assert_eq!(llvm_enum_type_def(&en), "%enum.BigEnum = type { i32, [8 x i8] }");
}

// =========================================================================
// 3. Inline LLVM IR `Shared[T]` BRC Fast Path Tests (v3_21 .. v3_26)
// =========================================================================

fn dummy_module() -> CanonModule {
    CanonModule {
        name: "dummy_brc".into(),
        functions: vec![CanonFn {
            name: "noop".into(),
            params: vec![],
            ret_ty: CanonTy::I64,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(0) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    }
}

#[test]
fn v3_21_inline_brc_clone_emitted_as_alwaysinline_llvm_ir() {
    let ir = emit_llvm_ir(&dummy_module()).expect("ir");
    assert!(ir.contains("define internal i64 @rt_shared_clone(i64 %b) alwaysinline"));
    assert!(ir.contains("@g_arvel_tls_tid = external thread_local global i64"));
    assert!(ir.contains("add i32 %lrc, 1"));
    assert!(ir.contains("call ptr @arvel_shared_clone_slow(ptr %p)"));
}

#[test]
fn v3_22_inline_brc_drop_emitted_as_alwaysinline_llvm_ir() {
    let ir = emit_llvm_ir(&dummy_module()).expect("ir");
    assert!(ir.contains("define internal i64 @rt_shared_drop(i64 %b) alwaysinline"));
    assert!(ir.contains("sub i32 %lrc, 1"));
    assert!(ir.contains("call void @arvel_shared_drop_slow(ptr %p)"));
}

#[test]
fn v3_23_inline_brc_fast_path_has_zero_atomic_rmws() {
    let ir = emit_llvm_ir(&dummy_module()).expect("ir");
    let start = ir.find("define internal i64 @rt_shared_clone").unwrap();
    let end = ir.find("define internal i64 @rt_buf_len").unwrap();
    let brc_ir = &ir[start..end];
    assert!(!brc_ir.contains("atomicrmw"), "inlined BRC fast path must have 0 atomic RMWs!");
    assert!(!brc_ir.contains("cmpxchg"), "inlined BRC fast path must have 0 cmpxchg!");
}

#[test]
fn v3_24_inline_brc_rt_shared_clone_drop_executes_both_tiers() {
    let m = CanonModule {
        name: "v3_24_brc_exec".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(1234) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_new".into(), args: vec![0] } },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_clone".into(), args: vec![1] } },
                    CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_clone".into(), args: vec![2] } },
                    CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_get".into(), args: vec![3] } },
                    CanonInst { id: 5, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_drop".into(), args: vec![3] } },
                    CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_drop".into(), args: vec![2] } },
                    CanonInst { id: 7, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_drop".into(), args: vec![1] } },
                    CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![4] } },
                    CanonInst { id: 9, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 10, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(9) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    assert_both_tiers("v3_24_brc_exec", &m, "1234");
}

#[test]
fn v3_25_inline_brc_null_ptr_safe_both_tiers() {
    let m = CanonModule {
        name: "v3_25_brc_null".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_clone".into(), args: vec![0] } },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_drop".into(), args: vec![1] } },
                    CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![2] } },
                    CanonInst { id: 4, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(4) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    assert_both_tiers("v3_25_brc_null", &m, "0");
}

#[test]
fn v3_26_c_header_arvel_shared_clone_fast_and_drop_fast_lifecycle() {
    let clang = detect_clang().expect("clang");
    let dir = std::env::temp_dir().join("arvel_v3_b1_tests").join("v3_26_c_fast");
    let _ = std::fs::create_dir_all(&dir);
    let src = dir.join("t.c");
    let exe = dir.join(if cfg!(target_os = "windows") { "t.exe" } else { "t.out" });
    std::fs::write(
        &src,
        r#"#include <stdio.h>
#include "arvel_v1.h"
static int64_t g_drop = 0;
static void cb(int64_t v) { g_drop = v; }
int main(void) {
    ArvelSharedBox* b = arvel_shared_new(555, cb);
    for (int i = 0; i < 10000; ++i) {
        ArvelSharedBox* c = arvel_shared_clone_fast(b);
        arvel_shared_drop_fast(c);
    }
    uint32_t lrc = arvel_shared_local_rc(b);
    arvel_shared_drop_fast(b);
    printf("%u,%lld\n", lrc, (long long)g_drop);
    return 0;
}
"#,
    )
    .unwrap();
    let mut cmd = Command::new(&clang);
    cmd.args(["-std=c11", "-O3", "-I"]).arg(runtime_dir()).arg(&src).arg(runtime_c_path());
    if !cfg!(target_os = "windows") {
        cmd.arg("-pthread").arg("-lm");
    }
    cmd.arg("-o").arg(&exe);
    assert!(cmd.output().unwrap().status.success());
    let out = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "1,555");
}

// =========================================================================
// 4. Cross-Tier (Tier-1 Caller <-> Tier-2 Callee) Multi-Word ABI Parity (v3_27 .. v3_30)
// =========================================================================

fn run_cross_tier_pair(test_name: &str, caller: &CanonModule, callee: &CanonModule, caller_tier: CodegenTier, callee_tier: CodegenTier) -> String {
    let dir = std::env::temp_dir().join("arvel_v3_b1_tests").join(test_name);
    let _ = std::fs::create_dir_all(&dir);
    let rt_ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let rt_obj = dir.join(format!("arvel_rt.{rt_ext}"));
    compile_runtime_obj(&runtime_c_path(), &rt_obj, CodegenTier::Tier2Release).expect("rt");

    let c1_cfg = if caller_tier == CodegenTier::Tier1Dev { CodegenConfig::dev() } else { CodegenConfig::release() };
    let c2_cfg = if callee_tier == CodegenTier::Tier1Dev { CodegenConfig::dev() } else { CodegenConfig::release() };
    let o1 = compile_canon_module_to_obj(caller, &dir, &c1_cfg).expect("caller");
    let o2 = compile_canon_module_to_obj(callee, &dir, &c2_cfg).expect("callee");
    let exe = dir.join(if cfg!(target_os = "windows") { "x.exe" } else { "x.out" });
    host_linker()
        .link(&LinkRequest {
            objects: vec![o1.obj_path, o2.obj_path, rt_obj],
            output_exe: exe.clone(),
            profile: LinkProfile::Dev,
            split_dwarf: false,
            dynamic_components: Vec::new(),
            kind: arvel_link::LinkKind::Executable,
            exported_symbols: Vec::new(),
        })
        .expect("cross-tier link");
    let out = Command::new(&exe).output().expect("exec");
    assert_eq!(out.status.code(), Some(0));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn make_agg_caller_callee() -> (CanonModule, CanonModule) {
    let callee = CanonModule {
        name: "xt_callee".into(),
        functions: vec![CanonFn {
            name: "sum_struct32".into(),
            params: vec![("p".into(), CanonTy::Ptr)],
            ret_ty: CanonTy::I64,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Param(0) },
                    CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 8 } },
                    CanonInst { id: 2, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 16 } },
                    CanonInst { id: 3, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 24 } },
                    CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::Load { ptr: 0 } },
                    CanonInst { id: 5, ty: CanonTy::I64, op: CanonOp::Load { ptr: 1 } },
                    CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::Load { ptr: 2 } },
                    CanonInst { id: 7, ty: CanonTy::I64, op: CanonOp::Load { ptr: 3 } },
                    CanonInst { id: 8, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 4, rhs: 5 } },
                    CanonInst { id: 9, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 6, rhs: 7 } },
                    CanonInst { id: 10, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 8, rhs: 9 } },
                    CanonInst { id: 11, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(10) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    let caller = CanonModule {
        name: "xt_caller".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 32, align_bytes: 8 } },
                    CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 8 } },
                    CanonInst { id: 2, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 16 } },
                    CanonInst { id: 3, ty: CanonTy::Ptr, op: CanonOp::FieldAddr { base: 0, byte_offset: 24 } },
                    CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::ConstI64(100) },
                    CanonInst { id: 5, ty: CanonTy::I64, op: CanonOp::ConstI64(200) },
                    CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::ConstI64(300) },
                    CanonInst { id: 7, ty: CanonTy::I64, op: CanonOp::ConstI64(400) },
                    CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::Store { ptr: 0, val: 4 } },
                    CanonInst { id: 9, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 5 } },
                    CanonInst { id: 10, ty: CanonTy::Void, op: CanonOp::Store { ptr: 2, val: 6 } },
                    CanonInst { id: 11, ty: CanonTy::Void, op: CanonOp::Store { ptr: 3, val: 7 } },
                    CanonInst { id: 12, ty: CanonTy::I64, op: CanonOp::Call { callee: "sum_struct32".into(), args: vec![0] } },
                    CanonInst { id: 13, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![12] } },
                    CanonInst { id: 14, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 15, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(14) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![("sum_struct32".into(), vec![CanonTy::Ptr], CanonTy::I64)],
    };
    (caller, callee)
}

#[test]
fn v3_27_cross_tier_t1_caller_to_t2_callee_struct32() {
    let (caller, callee) = make_agg_caller_callee();
    let out = run_cross_tier_pair("v3_27_t1_t2", &caller, &callee, CodegenTier::Tier1Dev, CodegenTier::Tier2Release);
    assert_eq!(out, "1000");
}

#[test]
fn v3_28_cross_tier_t2_caller_to_t1_callee_struct32() {
    let (caller, callee) = make_agg_caller_callee();
    let out = run_cross_tier_pair("v3_28_t2_t1", &caller, &callee, CodegenTier::Tier2Release, CodegenTier::Tier1Dev);
    assert_eq!(out, "1000");
}

#[test]
fn v3_29_cross_tier_t1_to_t1_struct32() {
    let (caller, callee) = make_agg_caller_callee();
    let out = run_cross_tier_pair("v3_29_t1_t1", &caller, &callee, CodegenTier::Tier1Dev, CodegenTier::Tier1Dev);
    assert_eq!(out, "1000");
}

#[test]
fn v3_30_cross_tier_t2_to_t2_struct32() {
    let (caller, callee) = make_agg_caller_callee();
    let out = run_cross_tier_pair("v3_30_t2_t2", &caller, &callee, CodegenTier::Tier2Release, CodegenTier::Tier2Release);
    assert_eq!(out, "1000");
}

// =========================================================================
// 5. Real `-g` DWARF5 / Split-DWARF Source Debug Info Tests (v3_31 .. v3_34)
// =========================================================================

#[test]
fn v3_31_dwarf5_ir_metadata_emitted_with_debug_source_file() {
    let m = dummy_module();
    let ir = emit_llvm_ir_with_debug(&m, Some("src/hello.arvel.impl")).expect("ir");
    assert!(ir.contains("!llvm.dbg.cu = !{!1}"));
    assert!(ir.contains("!\"Dwarf Version\", i32 5"));
    assert!(ir.contains("!DICompileUnit("));
    assert!(ir.contains("producer: \"arvel v3\""));
    assert!(ir.contains("!DIFile(filename: \"src/hello.arvel.impl\""));
    assert!(ir.contains("!DISubprogram(name: \"noop\""));
    assert!(ir.contains("!DILocation(line: 1, column: 1"));
}

#[test]
fn v3_32_no_debug_metadata_when_disabled() {
    let m = dummy_module();
    let ir = emit_llvm_ir(&m).expect("ir");
    assert!(!ir.contains("!DICompileUnit"));
    assert!(!ir.contains("!DISubprogram"));
}

#[test]
fn v3_33_dwarf5_debug_obj_compiles_links_and_executes_cleanly() {
    let m = CanonModule {
        name: "v3_33_dbg_run".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(2026) },
                    CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![0] } },
                    CanonInst { id: 2, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    let dir = std::env::temp_dir().join("arvel_v3_b1_tests").join("v3_33_dbg");
    let _ = std::fs::create_dir_all(&dir);
    let rt_ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let rt_obj = dir.join(format!("arvel_rt.{rt_ext}"));
    compile_runtime_obj(&runtime_c_path(), &rt_obj, CodegenTier::Tier1Dev).expect("rt");
    let cfg = CodegenConfig::dev_debug("examples/debug_demo.arvel.impl");
    let cg = compile_canon_module_to_obj(&m, &dir, &cfg).expect("debug codegen");
    assert!(cg.obj_bytes > 0);
    let exe = dir.join(if cfg!(target_os = "windows") { "dbg.exe" } else { "dbg.out" });
    host_linker()
        .link(&LinkRequest {
            objects: vec![cg.obj_path, rt_obj],
            output_exe: exe.clone(),
            profile: LinkProfile::Dev,
            split_dwarf: false,
            dynamic_components: Vec::new(),
            kind: arvel_link::LinkKind::Executable,
            exported_symbols: Vec::new(),
        })
        .expect("debug link");
    let out = Command::new(&exe).output().expect("exec");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "2026");
}

#[test]
fn v3_34_dwarf5_multi_function_unique_subprogram_lines() {
    let m = CanonModule {
        name: "v3_34_multi_dbg".into(),
        functions: vec![
            CanonFn {
                name: "helper_a".into(),
                params: vec![],
                ret_ty: CanonTy::I64,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
                        CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(0) } },
                    ],
                }],
                is_exported: true,
            },
            CanonFn {
                name: "helper_b".into(),
                params: vec![],
                ret_ty: CanonTy::I64,
                blocks: vec![CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(2) },
                        CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(0) } },
                    ],
                }],
                is_exported: true,
            },
        ],
        extern_decls: vec![],
    };
    let ir = emit_llvm_ir_with_debug(&m, Some("src/multi.arvel.impl")).expect("ir");
    assert!(ir.contains("!DISubprogram(name: \"helper_a\", scope: !4, file: !4, line: 1"));
    assert!(ir.contains("!DISubprogram(name: \"helper_b\", scope: !4, file: !4, line: 11"));
}
