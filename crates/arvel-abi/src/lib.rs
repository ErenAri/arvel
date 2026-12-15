//! ARVEL Strict UB-Free `CanonIr`, `CanonVerifier`, and Centralized Frontend ABI & SIMD Legalizer
//! (Spec 04 Sections 1 & 2, `INV-10`).

pub mod canon_ir;
pub mod legalize;

pub use canon_ir::{
    ArithMode, AtomicOrdering, CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy,
    CanonVerifyError, CmpPred, FpMode, lower_air_to_canon, verify_canon_module,
};
pub use legalize::{
    ArgClass, FieldLayout, LegalizedSig, LegalizedStruct, LegalizedVector, SimdElement,
    TargetAbi, TargetSimdCap, legalize_fn_sig, legalize_simd_vector, legalize_struct,
};
