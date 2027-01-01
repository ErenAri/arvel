//! Single-LLVM-IR Emitter and Dual-Tier Codegen Driver (`INV-10`, `INV-11`, Spec 04).
//!
//! Emits ONE legalized LLVM IR per CGU directly from verified `CanonModule` (zero second IR per `P-12`).
//! - Linux x86-64/AArch64 ELF Tier-1: in-memory C++20 `TPDE-LLVM` bridge (`cpp/`, `ARVEL_ENABLE_TPDE`).
//! - Windows/macOS/full-`-g` Tier-1 fallback: exact same LLVM IR -> parallel LLVM `-O0` FastISel.
//! - Tier-2 Release: exact same LLVM IR -> LLVM `-O2`/`-O3` (+ ThinLTO).

pub mod codegen;
pub mod llvm_ir;

pub use codegen::{
    BackendDriverKind, CodegenConfig, CodegenResult, CodegenTier, Pgo, compile_canon_module_to_obj,
    compile_runtime_obj, compile_runtime_obj_for_cpu, detect_clang, runtime_cache_key,
    runtime_cache_key_for_cpu,
};
pub use llvm_ir::{emit_llvm_ir, emit_llvm_ir_with_debug, emit_llvm_ir_with_options};
