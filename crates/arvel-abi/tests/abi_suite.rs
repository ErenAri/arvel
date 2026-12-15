//! M3 `CanonIr` Verifier, Trap Semantics, ABI Legalization, and Pre-LLVM SIMD Suite (>= 45 tests).

use arvel_abi::{
    ArgClass, ArithMode, AtomicOrdering, CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp,
    CanonTy, CanonVerifyError, CmpPred, FpMode, LegalizedVector, SimdElement, TargetAbi,
    TargetSimdCap, legalize_fn_sig, legalize_simd_vector, legalize_struct, verify_canon_module,
};

fn single_fn_module(insts: Vec<CanonInst>) -> CanonModule {
    CanonModule {
        name: "test".into(),
        functions: vec![CanonFn {
            name: "f".into(),
            params: vec![("a".into(), CanonTy::I64), ("b".into(), CanonTy::I64)],
            ret_ty: CanonTy::I64,
            blocks: vec![CanonBlock { id: 0, insts }],
            is_exported: true,
        }],
        extern_decls: Vec::new(),
    }
}

// =========================================================================
// 1. CanonIr Verifier Positive & Negative Tests (INV-10: Zero UB / Zero Undef)
// =========================================================================

#[test]
fn canon_01_valid_add_trap() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::Param(0) },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Param(1) },
        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Trap, lhs: 0, rhs: 1 } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
    ]);
    assert!(verify_canon_module(&m).is_ok());
}

#[test]
fn canon_02_valid_add_wrap() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::Param(0) },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Param(1) },
        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Wrap, lhs: 0, rhs: 1 } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
    ]);
    assert!(verify_canon_module(&m).is_ok());
}

#[test]
fn canon_03_valid_add_sat() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::Param(0) },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Param(1) },
        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::Sat, lhs: 0, rhs: 1 } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
    ]);
    assert!(verify_canon_module(&m).is_ok());
}

#[test]
fn canon_04_reject_untagged_add() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(2) },
        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Add { mode: ArithMode::UntaggedForbidden, lhs: 0, rhs: 1 } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
    ]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::UntaggedArithmetic { .. })));
}

#[test]
fn canon_05_reject_untagged_sub() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(5) },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(2) },
        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Sub { mode: ArithMode::UntaggedForbidden, lhs: 0, rhs: 1 } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
    ]);
    assert!(verify_canon_module(&m).is_err());
}

#[test]
fn canon_06_reject_untagged_mul() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(5) },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(2) },
        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Mul { mode: ArithMode::UntaggedForbidden, lhs: 0, rhs: 1 } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
    ]);
    assert!(verify_canon_module(&m).is_err());
}

#[test]
fn canon_07_reject_undef() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::UndefForbidden },
        CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(0) } },
    ]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::UndefOrPoisonForbidden { .. })));
}

#[test]
fn canon_08_reject_poison() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::PoisonForbidden },
        CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(0) } },
    ]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::UndefOrPoisonForbidden { .. })));
}

#[test]
fn canon_09_reject_fast_math_fadd() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::F64, op: CanonOp::ConstF64(1.0) },
        CanonInst { id: 1, ty: CanonTy::F64, op: CanonOp::ConstF64(2.0) },
        CanonInst { id: 2, ty: CanonTy::F64, op: CanonOp::FAdd { mode: FpMode::FastMathForbidden, lhs: 0, rhs: 1 } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
    ]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::FastMathForbidden { .. })));
}

#[test]
fn canon_10_reject_fast_math_fma() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::F64, op: CanonOp::ConstF64(1.0) },
        CanonInst { id: 1, ty: CanonTy::F64, op: CanonOp::Fma { mode: FpMode::FastMathForbidden, a: 0, b: 0, c: 0 } },
        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(1) } },
    ]);
    assert!(verify_canon_module(&m).is_err());
}

#[test]
fn canon_11_valid_strict_ieee754_fma_and_canon_nan() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::F64, op: CanonOp::ConstF64(1.5) },
        CanonInst { id: 1, ty: CanonTy::F64, op: CanonOp::Fma { mode: FpMode::StrictIeee754, a: 0, b: 0, c: 0 } },
        CanonInst { id: 2, ty: CanonTy::F64, op: CanonOp::CanonNan { src: 1 } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
    ]);
    assert!(verify_canon_module(&m).is_ok());
}

#[test]
fn canon_12_reject_atomic_load_release() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 8, align_bytes: 8 } },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::AtomicLoad { ptr: 0, ordering: AtomicOrdering::Release } },
        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(1) } },
    ]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::InvalidAtomicOrdering { .. })));
}

#[test]
fn canon_13_reject_atomic_load_acq_rel() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 8, align_bytes: 8 } },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::AtomicLoad { ptr: 0, ordering: AtomicOrdering::AcqRel } },
        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(1) } },
    ]);
    assert!(verify_canon_module(&m).is_err());
}

#[test]
fn canon_14_reject_atomic_store_acquire() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 8, align_bytes: 8 } },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(42) },
        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::AtomicStore { ptr: 0, val: 1, ordering: AtomicOrdering::Acquire } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(1) } },
    ]);
    assert!(verify_canon_module(&m).is_err());
}

#[test]
fn canon_15_reject_atomic_store_unordered() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 8, align_bytes: 8 } },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(42) },
        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::AtomicStore { ptr: 0, val: 1, ordering: AtomicOrdering::UnorderedForbidden } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(1) } },
    ]);
    assert!(verify_canon_module(&m).is_err());
}

#[test]
fn canon_16_reject_relaxed_fence() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::Void, op: CanonOp::Fence { ordering: AtomicOrdering::Relaxed } },
        CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Ret { val: None } },
    ]);
    assert!(verify_canon_module(&m).is_err());
}

#[test]
fn canon_17_valid_atomic_acquire_release_seqcst() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 8, align_bytes: 8 } },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::AtomicStore { ptr: 0, val: 1, ordering: AtomicOrdering::Release } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Fence { ordering: AtomicOrdering::SeqCst } },
        CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::AtomicLoad { ptr: 0, ordering: AtomicOrdering::Acquire } },
        CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(4) } },
    ]);
    assert!(verify_canon_module(&m).is_ok());
}

#[test]
fn canon_18_reject_missing_terminator() {
    let m = single_fn_module(vec![CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(1) }]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::MissingTerminator { .. })));
}

#[test]
fn canon_19_reject_duplicate_val_id() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(2) },
        CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(0) } },
    ]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::DuplicateValueId { .. })));
}

#[test]
fn canon_20_reject_undefined_value_use() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(99) } },
    ]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::UndefinedValueUse { .. })));
}

#[test]
fn canon_21_reject_invalid_branch_target() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::Void, op: CanonOp::Br { target: 5 } },
    ]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::InvalidBranchTarget { .. })));
}

#[test]
fn canon_22_reject_phi_after_non_phi() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Phi { incoming: vec![] } },
        CanonInst { id: 2, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(1) } },
    ]);
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::PhiAfterNonPhi { .. })));
}

#[test]
fn canon_23_reject_phi_invalid_predecessor() {
    let m = CanonModule {
        name: "t".into(),
        functions: vec![CanonFn {
            name: "f".into(),
            params: vec![],
            ret_ty: CanonTy::I64,
            blocks: vec![
                CanonBlock {
                    id: 0,
                    insts: vec![
                        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
                        CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Br { target: 1 } },
                    ],
                },
                CanonBlock {
                    id: 1,
                    insts: vec![
                        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Phi { incoming: vec![(99, 0)] } },
                        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(2) } },
                    ],
                },
            ],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    let errs = verify_canon_module(&m).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, CanonVerifyError::PhiInvalidPredecessor { .. })));
}

#[test]
fn canon_24_valid_deterministic_traps_as_terminators() {
    for trap in [
        CanonOp::TrapOverflow,
        CanonOp::TrapDivZero,
        CanonOp::TrapArenaStale,
        CanonOp::TrapUnreachable,
    ] {
        let m = single_fn_module(vec![CanonInst { id: 0, ty: CanonTy::Void, op: trap }]);
        assert!(verify_canon_module(&m).is_ok());
    }
}

#[test]
fn canon_25_valid_arena_intrinsics_and_freeze_zero_init() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::Ptr, op: CanonOp::ArenaNew { elem_size: 16, initial_cap: 8, tag: 1 } },
        CanonInst { id: 1, ty: CanonTy::Ptr, op: CanonOp::Alloca { size_bytes: 16, align_bytes: 8 } },
        CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::FreezeZeroInit { size_bytes: 8 } },
        CanonInst { id: 3, ty: CanonTy::Void, op: CanonOp::Store { ptr: 1, val: 2 } },
        CanonInst { id: 4, ty: CanonTy::Handle64, op: CanonOp::ArenaInsert { arena: 0, elem_ptr: 1 } },
        CanonInst { id: 5, ty: CanonTy::Pinned32, op: CanonOp::ArenaPin { arena: 0, handle: 4 } },
        CanonInst { id: 6, ty: CanonTy::Ptr, op: CanonOp::ArenaGetPinned { arena: 0, pinned: 5 } },
        CanonInst { id: 7, ty: CanonTy::I64, op: CanonOp::Load { ptr: 6 } },
        CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::ArenaDrop { arena: 0 } },
        CanonInst { id: 9, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(7) } },
    ]);
    assert!(verify_canon_module(&m).is_ok());
}

// =========================================================================
// 2. Centralized ABI Lowering & Layout Tests (SysV, Win64, AAPCS64)
// =========================================================================

#[test]
fn abi_26_stable_abi_preserves_declaration_order() {
    let st = legalize_struct(
        "CPair",
        &[("a".into(), 1, 1, false), ("b".into(), 8, 8, false), ("c".into(), 1, 1, false)],
        true,
    );
    assert_eq!(st.size, 24);
    assert_eq!(st.align, 8);
    assert_eq!(st.fields[0].offset, 0);
    assert_eq!(st.fields[1].offset, 8);
    assert_eq!(st.fields[2].offset, 16);
}

#[test]
fn abi_27_internal_struct_packs_descending_alignment() {
    let st = legalize_struct(
        "FastPair",
        &[("a".into(), 1, 1, false), ("b".into(), 8, 8, false), ("c".into(), 1, 1, false)],
        false,
    );
    assert_eq!(st.size, 16);
    assert_eq!(st.align, 8);
    assert_eq!(st.fields[0].name, "b");
    assert_eq!(st.fields[0].offset, 0);
}

#[test]
fn abi_28_sysv_16b_struct_passed_in_2_regs() {
    let st = legalize_struct("Vec2", &[("x".into(), 8, 8, true), ("y".into(), 8, 8, true)], true);
    let sig = legalize_fn_sig(TargetAbi::SysVAmd64, std::slice::from_ref(&st), Some(&st));
    assert_eq!(sig.params[0], ArgClass::Direct { reg_count: 2, is_hfa: false });
    assert_eq!(sig.ret, ArgClass::Direct { reg_count: 2, is_hfa: false });
}

#[test]
fn abi_29_win64_16b_struct_passed_indirect_and_sret() {
    let st = legalize_struct("Vec2", &[("x".into(), 8, 8, true), ("y".into(), 8, 8, true)], true);
    let sig = legalize_fn_sig(TargetAbi::Win64, std::slice::from_ref(&st), Some(&st));
    assert_eq!(sig.params[0], ArgClass::Indirect { size: 16, align: 8 });
    assert_eq!(sig.ret, ArgClass::Sret { size: 16, align: 8 });
}

#[test]
fn abi_30_win64_8b_struct_direct_in_1_reg() {
    let st = legalize_struct("Small", &[("a".into(), 4, 4, false), ("b".into(), 4, 4, false)], true);
    let sig = legalize_fn_sig(TargetAbi::Win64, std::slice::from_ref(&st), Some(&st));
    assert_eq!(sig.params[0], ArgClass::Direct { reg_count: 1, is_hfa: false });
    assert_eq!(sig.ret, ArgClass::Direct { reg_count: 1, is_hfa: false });
}

#[test]
fn abi_31_win64_3b_struct_is_indirect_not_power_of_two() {
    let st = legalize_struct("Rgb", &[("r".into(), 1, 1, false), ("g".into(), 1, 1, false), ("b".into(), 1, 1, false)], true);
    let sig = legalize_fn_sig(TargetAbi::Win64, std::slice::from_ref(&st), Some(&st));
    assert_eq!(sig.params[0], ArgClass::Indirect { size: 3, align: 1 });
    assert_eq!(sig.ret, ArgClass::Sret { size: 3, align: 1 });
}

#[test]
fn abi_32_sysv_24b_struct_indirect_and_sret() {
    let st = legalize_struct("Big", &[("a".into(), 8, 8, false), ("b".into(), 8, 8, false), ("c".into(), 8, 8, false)], true);
    let sig = legalize_fn_sig(TargetAbi::SysVAmd64, std::slice::from_ref(&st), Some(&st));
    assert_eq!(sig.params[0], ArgClass::Indirect { size: 24, align: 8 });
    assert_eq!(sig.ret, ArgClass::Sret { size: 24, align: 8 });
}

#[test]
fn abi_33_aapcs64_hfa_4xf32_in_4_v_regs() {
    let st = legalize_struct(
        "Quat",
        &[("x".into(), 4, 4, true), ("y".into(), 4, 4, true), ("z".into(), 4, 4, true), ("w".into(), 4, 4, true)],
        true,
    );
    let sig = legalize_fn_sig(TargetAbi::Aapcs64, std::slice::from_ref(&st), Some(&st));
    assert_eq!(sig.params[0], ArgClass::Direct { reg_count: 4, is_hfa: true });
    assert_eq!(sig.ret, ArgClass::Direct { reg_count: 4, is_hfa: true });
}

#[test]
fn abi_34_aapcs64_5xf32_not_hfa_becomes_indirect() {
    let st = legalize_struct(
        "FiveF",
        &[
            ("a".into(), 4, 4, true), ("b".into(), 4, 4, true), ("c".into(), 4, 4, true),
            ("d".into(), 4, 4, true), ("e".into(), 4, 4, true),
        ],
        true,
    );
    let sig = legalize_fn_sig(TargetAbi::Aapcs64, std::slice::from_ref(&st), Some(&st));
    assert_eq!(sig.params[0], ArgClass::Indirect { size: 20, align: 4 });
    assert_eq!(sig.ret, ArgClass::Sret { size: 20, align: 4 });
}

#[test]
fn abi_35_zst_ignored_across_all_abis() {
    let zst = legalize_struct("Empty", &[], true);
    assert_eq!(zst.size, 0);
    for abi in [TargetAbi::SysVAmd64, TargetAbi::Win64, TargetAbi::Aapcs64] {
        let sig = legalize_fn_sig(abi, std::slice::from_ref(&zst), Some(&zst));
        assert_eq!(sig.params[0], ArgClass::Ignore);
        assert_eq!(sig.ret, ArgClass::Ignore);
    }
}

// =========================================================================
// 3. Pre-LLVM SIMD Vector Legalization Tests (TPDE Constraint Guard)
// =========================================================================

#[test]
fn simd_36_v4f32_native_on_128() {
    assert_eq!(
        legalize_simd_vector(SimdElement::F32, 4, TargetSimdCap::Vec128),
        LegalizedVector::Native { elem: SimdElement::F32, lanes: 4 }
    );
}

#[test]
fn simd_37_v2f64_native_on_128() {
    assert_eq!(
        legalize_simd_vector(SimdElement::F64, 2, TargetSimdCap::Vec128),
        LegalizedVector::Native { elem: SimdElement::F64, lanes: 2 }
    );
}

#[test]
fn simd_38_v3f32_scalarized_for_tpde() {
    assert_eq!(
        legalize_simd_vector(SimdElement::F32, 3, TargetSimdCap::Vec128),
        LegalizedVector::Scalarized { elem: SimdElement::F32, lanes: 3 }
    );
}

#[test]
fn simd_39_v8f32_split_into_2x_v4f32_on_128() {
    assert_eq!(
        legalize_simd_vector(SimdElement::F32, 8, TargetSimdCap::Vec128),
        LegalizedVector::Split { elem: SimdElement::F32, chunk_lanes: 4, chunks: 2 }
    );
}

#[test]
fn simd_40_v8f32_native_on_avx2_256() {
    assert_eq!(
        legalize_simd_vector(SimdElement::F32, 8, TargetSimdCap::Vec256),
        LegalizedVector::Native { elem: SimdElement::F32, lanes: 8 }
    );
}

#[test]
fn simd_41_v8i64_split_into_4x_v2i64_on_128() {
    assert_eq!(
        legalize_simd_vector(SimdElement::I64, 8, TargetSimdCap::Vec128),
        LegalizedVector::Split { elem: SimdElement::I64, chunk_lanes: 2, chunks: 4 }
    );
}

#[test]
fn simd_42_sub_64bit_v2i8_scalarized() {
    assert_eq!(
        legalize_simd_vector(SimdElement::I8, 2, TargetSimdCap::Vec128),
        LegalizedVector::Scalarized { elem: SimdElement::I8, lanes: 2 }
    );
}

#[test]
fn simd_43_v1i64_scalarized() {
    assert_eq!(
        legalize_simd_vector(SimdElement::I64, 1, TargetSimdCap::Vec128),
        LegalizedVector::Scalarized { elem: SimdElement::I64, lanes: 1 }
    );
}

#[test]
fn simd_44_v16i8_native_on_128() {
    assert_eq!(
        legalize_simd_vector(SimdElement::I8, 16, TargetSimdCap::Vec128),
        LegalizedVector::Native { elem: SimdElement::I8, lanes: 16 }
    );
}

#[test]
fn canon_45_icmp_and_fcmp_valid() {
    let m = single_fn_module(vec![
        CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(3) },
        CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::ConstI64(5) },
        CanonInst { id: 2, ty: CanonTy::Bool, op: CanonOp::ICmp { pred: CmpPred::Slt, lhs: 0, rhs: 1 } },
        CanonInst { id: 3, ty: CanonTy::F64, op: CanonOp::ConstF64(1.0) },
        CanonInst { id: 4, ty: CanonTy::Bool, op: CanonOp::FCmp { pred: CmpPred::Oeq, lhs: 3, rhs: 3 } },
        CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(0) } },
    ]);
    assert!(verify_canon_module(&m).is_ok());
}
