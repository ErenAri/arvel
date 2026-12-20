//! ARVEL Strict UB-Free `CanonIr`, `CanonVerifier`, and Centralized Frontend ABI & SIMD Legalizer
//! (Spec 04 Sections 1 & 2, `INV-10`).

pub mod canon_ir;
pub mod legalize;
pub mod opt;

pub use canon_ir::{
    ArithMode, AtomicOrdering, CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy,
    CanonVerifyError, CmpPred, FpMode, lower_air_to_canon, verify_canon_module,
};
pub use opt::{optimize_canon_fn, prove_non_overflow_arith, version_guarded_loops};
pub use legalize::{
    ArgClass, EnumVariantLayout, FieldLayout, LegalizedEnum, LegalizedSig, LegalizedStruct,
    LegalizedVector, NicheKind, SimdElement, TargetAbi, TargetSimdCap, legalize_enum,
    legalize_fn_sig, legalize_option_niche, legalize_simd_vector, legalize_struct,
    llvm_enum_type_def, llvm_struct_type_def,
};
