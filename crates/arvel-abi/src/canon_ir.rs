//! Strict Canonical IR (`CanonIr`) with Zero Implicit UB and Zero `undef` (`INV-10`).
//!
//! Every integer arithmetic op carries an explicit `ArithMode` (`Wrap`, `Trap`, `Sat`).
//! Every FP op uses strict IEEE-754 (`FpMode::StrictIeee754`, explicit `Fma`/`FMin`/`FMax`/`CanonNan`).
//! Every atomic op carries an explicit `AtomicOrdering` validated by `verify_canon_module`.
//! `Undef` / `Poison` nodes are forbidden and rejected by `verify_canon_module`.

use arvel_air::{AirBody, AirOp, air::air_flags};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CanonTy {
    Void,
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Ptr,
    Handle64,
    Pinned32,
}

impl CanonTy {
    pub const fn size_bytes(self) -> u64 {
        match self {
            Self::Void => 0,
            Self::Bool | Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 | Self::Pinned32 => 4,
            Self::I64 | Self::U64 | Self::F64 | Self::Ptr | Self::Handle64 => 8,
        }
    }

    pub const fn align_bytes(self) -> u64 {
        let s = self.size_bytes();
        if s == 0 { 1 } else { s }
    }

    pub const fn is_int(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::U8 | Self::U16 | Self::U32 | Self::U64
        )
    }

    pub const fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    pub const fn llvm_name(self) -> &'static str {
        match self {
            Self::Void => "void",
            Self::Bool => "i1",
            Self::I8 | Self::U8 => "i8",
            Self::I16 | Self::U16 => "i16",
            Self::I32 | Self::U32 | Self::Pinned32 => "i32",
            Self::I64 | Self::U64 | Self::Handle64 => "i64",
            Self::F32 => "float",
            Self::F64 => "double",
            Self::Ptr => "ptr",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ArithMode {
    /// Default checked arithmetic: traps deterministically via `@arvel_trap_overflow` (`INV-10`).
    Trap,
    /// Explicit two's-complement wrapping arithmetic (NEVER emits `nsw`/`nuw`).
    Wrap,
    /// Explicit saturating arithmetic (clamps to MIN/MAX).
    Sat,
    /// Compiler-proven non-overflowing unsigned+signed arithmetic (`add/sub/mul nsw nuw`, Pillar 1).
    ProvenNoOverflow,
    /// Compiler-proven non-overflowing signed arithmetic (`add/sub/mul nsw`, Pillar 1).
    ProvenNoSignedOverflow,
    /// Forbidden untagged sentinel — always rejected by `verify_canon_module`!
    UntaggedForbidden,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FpMode {
    /// Strict IEEE-754: no implicit FMA contraction, no `fast`/`nnan`/`ninf`/`reassoc`.
    StrictIeee754,
    /// Forbidden fast-math sentinel — rejected by `verify_canon_module`!
    FastMathForbidden,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum AtomicOrdering {
    Relaxed,
    Acquire,
    Release,
    AcqRel,
    SeqCst,
    /// Forbidden unordered atomic sentinel — rejected by `verify_canon_module`!
    UnorderedForbidden,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CmpPred {
    Eq,
    Ne,
    Slt,
    Sle,
    Sgt,
    Sge,
    Ult,
    Ule,
    Ugt,
    Uge,
    Oeq,
    One,
    Olt,
    Ole,
    Ogt,
    Oge,
}

pub type ValId = u32;

/// Local borrowed slices retain their element kind through SSA verification.
/// Handles never become ordinary integers or exported ABI parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceOp {
    Borrow,
    Len,
    Get,
    Word,
    Count,
}

pub fn slice_intrinsic(name: &str) -> Option<(SliceOp, CanonTy)> {
    use CanonTy::{F32, F64, I32, I64, U8};
    use SliceOp::*;
    Some(match name {
        "rt_borrow_bytes" => (Borrow, U8),
        "rt_borrow_i32" => (Borrow, I32),
        "rt_borrow_i64" => (Borrow, I64),
        "rt_borrow_f32" => (Borrow, F32),
        "rt_borrow_f64" => (Borrow, F64),
        "rt_bytes_len" => (Len, U8),
        "rt_i32_len" => (Len, I32),
        "rt_i64_len" => (Len, I64),
        "rt_f32_len" => (Len, F32),
        "rt_f64_len" => (Len, F64),
        "rt_bytes_get" => (Get, U8),
        "rt_i32_get" => (Get, I32),
        "rt_i64_get" => (Get, I64),
        "rt_f32_get" => (Get, F32),
        "rt_f64_get" => (Get, F64),
        "rt_bytes_word" => (Word, U8),
        "rt_bytes_count" => (Count, U8),
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum CanonOp {
    ConstI64(i64),
    ConstF64(f64),
    ConstBool(bool),
    Param(u32),

    // Explicit integer arithmetic
    Add { mode: ArithMode, lhs: ValId, rhs: ValId },
    Sub { mode: ArithMode, lhs: ValId, rhs: ValId },
    Mul { mode: ArithMode, lhs: ValId, rhs: ValId },
    SDivTrap { lhs: ValId, rhs: ValId },
    SRemTrap { lhs: ValId, rhs: ValId },
    BitAnd { lhs: ValId, rhs: ValId },
    BitOr { lhs: ValId, rhs: ValId },
    BitXor { lhs: ValId, rhs: ValId },
    ShlWrap { lhs: ValId, rhs: ValId },
    AShrWrap { lhs: ValId, rhs: ValId },

    // Strict IEEE-754 FP
    FAdd { mode: FpMode, lhs: ValId, rhs: ValId },
    FSub { mode: FpMode, lhs: ValId, rhs: ValId },
    FMul { mode: FpMode, lhs: ValId, rhs: ValId },
    FDiv { mode: FpMode, lhs: ValId, rhs: ValId },
    Fma { mode: FpMode, a: ValId, b: ValId, c: ValId },
    FMin { mode: FpMode, lhs: ValId, rhs: ValId },
    FMax { mode: FpMode, lhs: ValId, rhs: ValId },
    CanonNan { src: ValId },
    FSqrt { src: ValId },
    FNeg { src: ValId },
    Sitofp { src: ValId },
    Fptosi { src: ValId },
    FpExt { src: ValId },
    FpTrunc { src: ValId },
    BitcastToI64 { src: ValId },
    BitcastFromI64 { src: ValId },

    // Comparisons
    ICmp { pred: CmpPred, lhs: ValId, rhs: ValId },
    FCmp { pred: CmpPred, lhs: ValId, rhs: ValId },

    // Memory & Explicit Freeze (ZERO `undef`)
    Alloca { size_bytes: u64, align_bytes: u64 },
    Load { ptr: ValId },
    Store { ptr: ValId, val: ValId },
    FieldAddr { base: ValId, byte_offset: u64 },
    FreezeZeroInit { size_bytes: u64 },
    PtrToInt { ptr: ValId },
    IntToPtr { val: ValId },
    ConstStr { sym_name: String, bytes: Vec<u8> },
    FnAddr { sym_name: String },
    /// DWARF5 `!DILocalVariable` + `#dbg_declare` annotation (no-op unless `-g` is active).
    DbgDeclare { name: String, line: u32, param_idx: u32, val: ValId },

    // Atomics
    AtomicLoad { ptr: ValId, ordering: AtomicOrdering },
    AtomicStore { ptr: ValId, val: ValId, ordering: AtomicOrdering },
    Fence { ordering: AtomicOrdering },

    // Built-in Generational Arena intrinsics
    ArenaNew { elem_size: u32, initial_cap: u32, tag: u8 },
    ArenaDrop { arena: ValId },
    ArenaInsert { arena: ValId, elem_ptr: ValId },
    ArenaRemove { arena: ValId, handle: ValId, out_ptr: ValId },
    ArenaContains { arena: ValId, handle: ValId },
    ArenaGetChecked { arena: ValId, handle: ValId },
    ArenaPin { arena: ValId, handle: ValId },
    ArenaGetPinned { arena: ValId, pinned: ValId },

    // Calls & Control Flow
    Call { callee: String, args: Vec<ValId> },
    Phi { incoming: Vec<(u32, ValId)> },
    Br { target: u32 },
    CondBr { cond: ValId, then_blk: u32, else_blk: u32 },
    Ret { val: Option<ValId> },

    // Deterministic traps
    TrapOverflow,
    TrapDivZero,
    TrapArenaStale,
    TrapUnreachable,

    // Forbidden UB/undef sentinel (ALWAYS rejected by verifier!)
    UndefForbidden,
    PoisonForbidden,
}

impl CanonOp {
    pub fn is_terminator(&self) -> bool {
        matches!(
            self,
            Self::Br { .. }
                | Self::CondBr { .. }
                | Self::Ret { .. }
                | Self::TrapOverflow
                | Self::TrapDivZero
                | Self::TrapArenaStale
                | Self::TrapUnreachable
        )
    }
}

#[derive(Clone, Debug)]
pub struct CanonInst {
    pub id: ValId,
    pub ty: CanonTy,
    pub op: CanonOp,
}

#[derive(Clone, Debug)]
pub struct CanonBlock {
    pub id: u32,
    pub insts: Vec<CanonInst>,
}

#[derive(Clone, Debug)]
pub struct CanonFn {
    pub name: String,
    pub params: Vec<(String, CanonTy)>,
    pub ret_ty: CanonTy,
    pub blocks: Vec<CanonBlock>,
    pub is_exported: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CanonModule {
    pub name: String,
    pub functions: Vec<CanonFn>,
    pub extern_decls: Vec<(String, Vec<CanonTy>, CanonTy)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CanonVerifyError {
    InvalidByteBorrow { fn_name: String, inst: ValId, detail: &'static str },
    UndefOrPoisonForbidden { fn_name: String, inst: ValId },
    UntaggedArithmetic { fn_name: String, inst: ValId },
    FastMathForbidden { fn_name: String, inst: ValId },
    InvalidAtomicOrdering { fn_name: String, inst: ValId, detail: String },
    MissingTerminator { fn_name: String, block: u32 },
    DuplicateValueId { fn_name: String, inst: ValId },
    UndefinedValueUse { fn_name: String, inst: ValId, used: ValId },
    InvalidBranchTarget { fn_name: String, block: u32, target: u32 },
    PhiAfterNonPhi { fn_name: String, block: u32, inst: ValId },
    PhiInvalidPredecessor { fn_name: String, block: u32, pred: u32 },
    EmptyFunction { fn_name: String },
    InvalidBlockId { fn_name: String, block: u32 },
}

fn accesses_memory(name: &str, index: usize) -> bool {
    let count = match name {
        "pal_memcpy" | "pal_memmove" | "simd_q4_q8_dot_blocks" | "simd_q4_panel8"
        | "simd_u8x32_match" | "simd_f32_dot32_blocks" => 2,
        "rt_load_u64_le" | "rt_load_u32" | "rt_store_u32" | "rt_store_u64_le"
        | "rt_store_i64" | "rt_volatile_read64" | "rt_volatile_write64"
        | "rt_mmio_read32" | "rt_mmio_write32" | "rt_mmio_read8" | "rt_mmio_write8"
        | "rt_shared_add64" | "rt_shared_read64" | "simd_popcount512_blocks"
        | "simd_u8x32_eq_mask" => 1,
        name if name.starts_with("pal_load_") || name.starts_with("pal_store_") => 1,
        _ => 0,
    };
    index < count || (name == "simd_q4_panel8" && index == 3)
        || (index == 0 && matches!(slice_intrinsic(name), Some((SliceOp::Borrow, _))))
}

// Find parameters that may be returned unchanged. Walk backwards through
// joins and calls. Each callee summary wakes only its waiting call sites.
// The visited set bounds cycles in both the SSA graph and the call graph.
fn returned_parameters(module: &CanonModule) -> FxHashMap<&str, FxHashSet<usize>> {
    let mut definitions = FxHashMap::default();
    let mut pending = Vec::new();
    for f in &module.functions {
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            definitions.insert((f.name.as_str(), inst.id), &inst.op);
            if let CanonOp::Ret { val: Some(v) } = inst.op {
                pending.push((f.name.as_str(), v));
            }
        }
    }
    let mut seen = FxHashSet::default();
    let mut waiting: FxHashMap<&str, Vec<(&str, &[ValId])>> = FxHashMap::default();
    let mut result: FxHashMap<&str, FxHashSet<usize>> = FxHashMap::default();
    while let Some((name, value)) = pending.pop() {
        if !seen.insert((name, value)) {
            continue;
        }
        match definitions.get(&(name, value)).copied() {
            Some(CanonOp::Param(i)) => {
                let index = *i as usize;
                if result.entry(name).or_default().insert(index) {
                    for &(caller, args) in waiting.get(name).into_iter().flatten() {
                        if let Some(&arg) = args.get(index) {
                            pending.push((caller, arg));
                        }
                    }
                }
            }
            Some(CanonOp::Phi { incoming }) => {
                pending.extend(incoming.iter().map(|&(_, v)| (name, v)));
            }
            Some(CanonOp::Call { callee, args }) => {
                waiting.entry(callee).or_default().push((name, args));
                for &index in result.get(callee.as_str()).into_iter().flatten() {
                    if let Some(&arg) = args.get(index) {
                        pending.push((name, arg));
                    }
                }
            }
            _ => {}
        }
    }
    result
}

// Propagate effects backwards along exact parameter forwarding edges. Each
// (function, parameter, effect) enters the queue once, even under recursion.
fn parameter_effects(module: &CanonModule) -> FxHashMap<(&str, usize), u8> {
    let mut callers: FxHashMap<_, Vec<_>> = FxHashMap::default();
    let mut todo = Vec::new();
    for f in &module.functions {
        let params: FxHashMap<_, _> = f.blocks.iter().flat_map(|b| &b.insts)
            .filter_map(|inst| match inst.op {
                CanonOp::Param(i) => Some((inst.id, i as usize)),
                _ => None,
            }).collect();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let CanonOp::Call { callee, args } = &inst.op else { continue };
            for (i, arg) in args.iter().enumerate() {
                let Some(&param) = params.get(arg) else { continue };
                let caller = (f.name.as_str(), param);
                if callee == "pal_free" && i == 0 {
                    todo.push((caller, RELEASE));
                } else if accesses_memory(callee, i) {
                    todo.push((caller, ACCESS));
                } else {
                    callers.entry((callee.as_str(), i)).or_default().push(caller);
                }
            }
        }
    }
    let mut effects = FxHashMap::default();
    while let Some((key, effect)) = todo.pop() {
        let flags = effects.entry(key).or_insert(0);
        if *flags & effect == 0 {
            *flags |= effect;
            for &caller in callers.get(&key).into_iter().flatten() {
                todo.push((caller, effect));
            }
        }
    }
    effects
}

const RELEASE: u8 = 1;
const ACCESS: u8 = 2;

/// Strictly verify `CanonModule` invariants (`INV-10`: zero UB, zero `undef`, explicit modes, valid CFG).
pub fn verify_canon_module(module: &CanonModule) -> Result<(), Vec<CanonVerifyError>> {
    let returned = returned_parameters(module);
    let effects = parameter_effects(module);
    let releases = |name: &str, i| (name == "pal_free" && i == 0)
        || effects.get(&(name, i)).is_some_and(|bits| bits & RELEASE != 0);
    let reads = |name: &str, i| accesses_memory(name, i)
        || effects.get(&(name, i)).is_some_and(|bits| bits & ACCESS != 0);
    let mut errs = Vec::new();
    for f in &module.functions {
        if f.blocks.is_empty() {
            errs.push(CanonVerifyError::EmptyFunction {
                fn_name: f.name.clone(),
            });
            continue;
        }
        let num_blocks = f.blocks.len() as u32;
        let mut ids = FxHashSet::default();
        if let Some(b) = f.blocks.iter().find(|b| b.id >= num_blocks || !ids.insert(b.id)) {
            errs.push(CanonVerifyError::InvalidBlockId { fn_name: f.name.clone(), block: b.id });
            continue;
        }
        let mut defined: FxHashMap<ValId, CanonTy> = FxHashMap::default();
        // A borrowed span is an opaque SSA value, never a first-class
        // integer. Its length is kept separately during LLVM lowering.
        let mut borrows = FxHashMap::default();
        let mut preds: Vec<Vec<u32>> = vec![Vec::new(); f.blocks.len()];

        // Pass 1: register all defined ValIds and CFG edges
        for blk in &f.blocks {
            if blk.insts.is_empty() || !blk.insts.last().unwrap().op.is_terminator() {
                errs.push(CanonVerifyError::MissingTerminator {
                    fn_name: f.name.clone(),
                    block: blk.id,
                });
            }
            let mut seen_non_phi = false;
            for inst in &blk.insts {
                if let CanonOp::Call { callee, args } = &inst.op
                    && let Some((SliceOp::Borrow, kind)) = slice_intrinsic(callee)
                    && let Some(&addr) = args.first()
                {
                    borrows.insert(inst.id, (kind, addr));
                }
                if defined.insert(inst.id, inst.ty).is_some() {
                    errs.push(CanonVerifyError::DuplicateValueId {
                        fn_name: f.name.clone(),
                        inst: inst.id,
                    });
                }
                match &inst.op {
                    CanonOp::Phi { .. } => {
                        if seen_non_phi {
                            errs.push(CanonVerifyError::PhiAfterNonPhi {
                                fn_name: f.name.clone(),
                                block: blk.id,
                                inst: inst.id,
                            });
                        }
                    }
                    _ => seen_non_phi = true,
                }
                match &inst.op {
                    CanonOp::Br { target } => {
                        if *target >= num_blocks {
                            errs.push(CanonVerifyError::InvalidBranchTarget {
                                fn_name: f.name.clone(),
                                block: blk.id,
                                target: *target,
                            });
                        } else {
                            preds[*target as usize].push(blk.id);
                        }
                    }
                    CanonOp::CondBr {
                        then_blk, else_blk, ..
                    } => {
                        for &t in &[*then_blk, *else_blk] {
                            if t >= num_blocks {
                                errs.push(CanonVerifyError::InvalidBranchTarget {
                                    fn_name: f.name.clone(),
                                    block: blk.id,
                                    target: t,
                                });
                            } else {
                                preds[t as usize].push(blk.id);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        // Forward may-free analysis for explicit local allocations. A new
        // execution of an allocation in a loop starts a fresh lifetime.
        // A free must refer to the allocation base. Only diagnose a
        // displacement if every step to a local allocation is constant.
        let mut constants = FxHashMap::default();
        let mut arithmetic = FxHashMap::default();
        let mut allocations = FxHashSet::default();
        let mut derived: FxHashMap<ValId, Vec<ValId>> = FxHashMap::default();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            match &inst.op {
                CanonOp::ConstI64(value) => {
                    constants.insert(inst.id, *value);
                }
                CanonOp::Call { callee, .. } if callee == "pal_alloc" => {
                    allocations.insert(inst.id);
                }
                CanonOp::Call { callee, args } => {
                    for &index in returned.get(callee.as_str()).into_iter().flatten() {
                        if let Some(&arg) = args.get(index) {
                            derived.entry(arg).or_default().push(inst.id);
                        }
                    }
                }
                CanonOp::Add { lhs, rhs, .. } | CanonOp::Sub { lhs, rhs, .. } => {
                    arithmetic.insert(inst.id, (*lhs, *rhs, matches!(inst.op, CanonOp::Sub { .. })));
                    derived.entry(*lhs).or_default().push(inst.id);
                    if let CanonOp::Add { rhs, .. } = &inst.op {
                        derived.entry(*rhs).or_default().push(inst.id);
                    }
                }
                CanonOp::Phi { incoming } => {
                    for &(_, source) in incoming {
                        derived.entry(source).or_default().push(inst.id);
                    }
                }
                _ => {}
            }
        }
        // Resolve identity operations after collecting constants, independent
        // of block order. Other bit operations may destroy pointer provenance.
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let source = match inst.op {
                CanonOp::BitOr { lhs, rhs } | CanonOp::BitXor { lhs, rhs }
                    if constants.get(&lhs) == Some(&0) => rhs,
                CanonOp::BitOr { lhs, rhs } | CanonOp::BitXor { lhs, rhs }
                | CanonOp::ShlWrap { lhs, rhs } | CanonOp::AShrWrap { lhs, rhs }
                    if constants.get(&rhs) == Some(&0) => lhs,
                CanonOp::BitAnd { lhs, rhs } if constants.get(&lhs) == Some(&-1) => rhs,
                CanonOp::BitAnd { lhs, rhs } if constants.get(&rhs) == Some(&-1) => lhs,
                _ => continue,
            };
            derived.entry(source).or_default().push(inst.id);
        }
        // Two different offsets suffice to prove a possible interior free:
        // adding the same constant to both cannot make both zero. This also
        // bounds propagation through loop-carried phis to two visits per edge.
        let mut offsets: FxHashMap<ValId, Vec<i64>> = FxHashMap::default();
        let mut pending: Vec<_> = allocations.iter().map(|&root| (root, 0_i64)).collect();
        while let Some((value, delta)) = pending.pop() {
            let seen = offsets.entry(value).or_default();
            if seen.len() == 2 || seen.contains(&delta) {
                continue;
            }
            seen.push(delta);
            for &child in derived.get(&value).into_iter().flatten() {
                let next = if let Some(&(lhs, rhs, subtract)) = arithmetic.get(&child) {
                    let other = if value == lhs { rhs } else { lhs };
                    let Some(&amount) = constants.get(&other) else { continue };
                    if subtract { delta.wrapping_sub(amount) } else { delta.wrapping_add(amount) }
                } else {
                    delta // phi, forwarded return or bitwise identity
                };
                pending.push((child, next));
            }
        }
        // Propagate each local allocation through offsets and SSA joins.
        // Each (value, allocation) pair enters the worklist at most once,
        // including for loop-carried pointers with cyclic phi inputs.
        let mut roots: FxHashMap<ValId, FxHashSet<ValId>> = FxHashMap::default();
        for &root in &allocations {
            roots.entry(root).or_default().insert(root);
            let mut todo = vec![root];
            while let Some(value) = todo.pop() {
                for &child in derived.get(&value).into_iter().flatten() {
                    if roots.entry(child).or_default().insert(root) {
                        todo.push(child);
                    }
                }
            }
        }
        let base = |mut addr| {
            // A malformed cyclic SSA graph must not hang verification.
            for _ in 0..arithmetic.len() {
                let Some(&(parent, _, _)) = arithmetic.get(&addr) else { break };
                addr = parent;
            }
            addr
        };
        let mut incoming = vec![FxHashSet::default(); f.blocks.len()];
        if !allocations.is_empty() {
            let mut outgoing = incoming.clone();
            loop {
                let mut changed = false;
                for blk in &f.blocks {
                    let id = blk.id as usize;
                    for &pred in &preds[id] {
                        incoming[id].extend(outgoing[pred as usize].iter().copied());
                    }
                    let mut live_frees = incoming[id].clone();
                    for inst in &blk.insts {
                        // The hosted runtime exits the process. Its synthetic CFG
                        // successor cannot observe frees on this path.
                        if matches!(&inst.op, CanonOp::Call { callee, .. } if callee == "rt_exit") {
                            live_frees.clear();
                            break;
                        }
                        live_frees.remove(&inst.id);
                        if let CanonOp::Call { callee, args } = &inst.op {
                            for (i, addr) in args.iter().enumerate() {
                                if releases(callee, i) && let Some(owners) = roots.get(addr) {
                                    live_frees.extend(owners.iter().copied());
                                }
                            }
                        }
                    }
                    if live_frees != outgoing[id] {
                        outgoing[id] = live_frees;
                        changed = true;
                    }
                }
                if !changed { break; }
            }
        }

        // Pass 2: validate instruction semantics & uses
        for blk in &f.blocks {
            let mut freed = std::mem::take(&mut incoming[blk.id as usize]);
            for inst in &blk.insts {
                let mut used_vals: Vec<ValId> = Vec::new();
                match &inst.op {
                    CanonOp::UndefForbidden | CanonOp::PoisonForbidden => {
                        errs.push(CanonVerifyError::UndefOrPoisonForbidden {
                            fn_name: f.name.clone(),
                            inst: inst.id,
                        });
                    }
                    CanonOp::Add { mode, lhs, rhs }
                    | CanonOp::Sub { mode, lhs, rhs }
                    | CanonOp::Mul { mode, lhs, rhs } => {
                        if *mode == ArithMode::UntaggedForbidden {
                            errs.push(CanonVerifyError::UntaggedArithmetic {
                                fn_name: f.name.clone(),
                                inst: inst.id,
                            });
                        }
                        used_vals.push(*lhs);
                        used_vals.push(*rhs);
                    }
                    CanonOp::SDivTrap { lhs, rhs }
                    | CanonOp::SRemTrap { lhs, rhs }
                    | CanonOp::BitAnd { lhs, rhs }
                    | CanonOp::BitOr { lhs, rhs }
                    | CanonOp::BitXor { lhs, rhs }
                    | CanonOp::ShlWrap { lhs, rhs }
                    | CanonOp::AShrWrap { lhs, rhs }
                    | CanonOp::ICmp { lhs, rhs, .. }
                    | CanonOp::FCmp { lhs, rhs, .. } => {
                        used_vals.push(*lhs);
                        used_vals.push(*rhs);
                    }
                    CanonOp::FAdd { mode, lhs, rhs }
                    | CanonOp::FSub { mode, lhs, rhs }
                    | CanonOp::FMul { mode, lhs, rhs }
                    | CanonOp::FDiv { mode, lhs, rhs }
                    | CanonOp::FMin { mode, lhs, rhs }
                    | CanonOp::FMax { mode, lhs, rhs } => {
                        if *mode == FpMode::FastMathForbidden {
                            errs.push(CanonVerifyError::FastMathForbidden {
                                fn_name: f.name.clone(),
                                inst: inst.id,
                            });
                        }
                        used_vals.push(*lhs);
                        used_vals.push(*rhs);
                    }
                    CanonOp::Fma { mode, a, b, c } => {
                        if *mode == FpMode::FastMathForbidden {
                            errs.push(CanonVerifyError::FastMathForbidden {
                                fn_name: f.name.clone(),
                                inst: inst.id,
                            });
                        }
                        used_vals.push(*a);
                        used_vals.push(*b);
                        used_vals.push(*c);
                    }
                    CanonOp::CanonNan { src }
                    | CanonOp::FSqrt { src }
                    | CanonOp::FNeg { src }
                    | CanonOp::Sitofp { src }
                    | CanonOp::Fptosi { src }
                    | CanonOp::FpExt { src }
                    | CanonOp::FpTrunc { src }
                    | CanonOp::BitcastToI64 { src }
                    | CanonOp::BitcastFromI64 { src } => used_vals.push(*src),
                    CanonOp::Load { ptr } => used_vals.push(*ptr),
                    CanonOp::Store { ptr, val } => {
                        used_vals.push(*ptr);
                        used_vals.push(*val);
                    }
                    CanonOp::FieldAddr { base, .. } => used_vals.push(*base),
                    CanonOp::AtomicLoad { ptr, ordering } => {
                        if matches!(
                            ordering,
                            AtomicOrdering::Release
                                | AtomicOrdering::AcqRel
                                | AtomicOrdering::UnorderedForbidden
                        ) {
                            errs.push(CanonVerifyError::InvalidAtomicOrdering {
                                fn_name: f.name.clone(),
                                inst: inst.id,
                                detail: format!("AtomicLoad cannot use {ordering:?}"),
                            });
                        }
                        used_vals.push(*ptr);
                    }
                    CanonOp::AtomicStore { ptr, val, ordering } => {
                        if matches!(
                            ordering,
                            AtomicOrdering::Acquire
                                | AtomicOrdering::AcqRel
                                | AtomicOrdering::UnorderedForbidden
                        ) {
                            errs.push(CanonVerifyError::InvalidAtomicOrdering {
                                fn_name: f.name.clone(),
                                inst: inst.id,
                                detail: format!("AtomicStore cannot use {ordering:?}"),
                            });
                        }
                        used_vals.push(*ptr);
                        used_vals.push(*val);
                    }
                    CanonOp::Fence { ordering } => {
                        if matches!(
                            ordering,
                            AtomicOrdering::Relaxed | AtomicOrdering::UnorderedForbidden
                        ) {
                            errs.push(CanonVerifyError::InvalidAtomicOrdering {
                                fn_name: f.name.clone(),
                                inst: inst.id,
                                detail: format!("Fence cannot use {ordering:?}"),
                            });
                        }
                    }
                    CanonOp::ArenaDrop { arena } => used_vals.push(*arena),
                    CanonOp::ArenaInsert { arena, elem_ptr } => {
                        used_vals.push(*arena);
                        used_vals.push(*elem_ptr);
                    }
                    CanonOp::ArenaRemove {
                        arena,
                        handle,
                        out_ptr,
                    } => {
                        used_vals.push(*arena);
                        used_vals.push(*handle);
                        used_vals.push(*out_ptr);
                    }
                    CanonOp::ArenaContains { arena, handle }
                    | CanonOp::ArenaGetChecked { arena, handle }
                    | CanonOp::ArenaPin { arena, handle } => {
                        used_vals.push(*arena);
                        used_vals.push(*handle);
                    }
                    CanonOp::ArenaGetPinned { arena, pinned } => {
                        used_vals.push(*arena);
                        used_vals.push(*pinned);
                    }
                    CanonOp::Call { args, .. } => {
                        used_vals.extend_from_slice(args);
                    }
                    CanonOp::Phi { incoming } => {
                        for &(pred_blk, val) in incoming {
                            if !preds[blk.id as usize].contains(&pred_blk) {
                                errs.push(CanonVerifyError::PhiInvalidPredecessor {
                                    fn_name: f.name.clone(),
                                    block: blk.id,
                                    pred: pred_blk,
                                });
                            }
                            used_vals.push(val);
                        }
                    }
                    CanonOp::CondBr { cond, .. } => used_vals.push(*cond),
                    CanonOp::Ret { val: Some(v) } => used_vals.push(*v),
                    _ => {}
                }
                let invalid = |detail| CanonVerifyError::InvalidByteBorrow {
                    fn_name: f.name.clone(), inst: inst.id, detail,
                };
                freed.remove(&inst.id);
                let expired = |addr: &ValId, dead: &FxHashSet<ValId>| {
                    dead.contains(addr) || dead.contains(&base(*addr))
                        || roots.get(addr).is_some_and(|owners| !owners.is_disjoint(dead))
                };
                let mut accepts_borrow = false;
                if let CanonOp::Call { callee, args } = &inst.op {
                    let stale = |addr: &ValId| expired(addr, &freed);
                    if args.iter().enumerate().any(|(i, addr)| reads(callee, i) && stale(addr))
                    {
                        errs.push(invalid("memory access after pal_free"));
                    }
                    for (i, &addr) in args.iter().enumerate() {
                        if !releases(callee, i) {
                            continue;
                        }
                        if offsets.get(&addr).is_some_and(|ds| ds.iter().any(|&d| d != 0)) {
                            errs.push(invalid("pal_free requires the original allocation address"));
                        }
                        if expired(&addr, &freed) {
                            errs.push(invalid("possible duplicate pal_free through an alias"));
                        }
                        freed.insert(addr);
                        if let Some(owners) = roots.get(&addr) {
                            freed.extend(owners.iter().copied());
                        }
                    }
                    if let Some((op, kind)) = slice_intrinsic(callee) {
                        let n = if op == SliceOp::Len { 1 } else { 2 };
                        let result = match (op, kind) {
                            (SliceOp::Get, CanonTy::F32 | CanonTy::F64) => kind,
                            _ => CanonTy::I64,
                        };
                        accepts_borrow = op != SliceOp::Borrow;
                        if args.len() != n || inst.ty != result
                            || args.iter().any(|v| defined.get(v) != Some(&CanonTy::I64))
                        {
                            errs.push(invalid("wrong slice arguments or result type"));
                        } else if accepts_borrow {
                            match borrows.get(&args[0]) {
                                Some(&(actual, addr)) if actual == kind => {
                                    if expired(&addr, &freed) {
                                        errs.push(invalid("slice used after pal_free"));
                                    }
                                }
                                _ => errs.push(invalid("expected a local borrow with matching element type")),
                            }
                        } else if expired(&args[0], &freed) {
                            errs.push(invalid("cannot borrow storage after pal_free"));
                        }
                    }
                }
                for (index, u) in used_vals.into_iter().enumerate() {
                    if borrows.contains_key(&u) && !(accepts_borrow && index == 0) {
                        errs.push(invalid("borrow cannot escape or be used as an integer"));
                    }
                    if !defined.contains_key(&u) {
                        errs.push(CanonVerifyError::UndefinedValueUse {
                            fn_name: f.name.clone(),
                            inst: inst.id,
                            used: u,
                        });
                    }
                }
            }
        }
    }
    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

/// Lower a Braun SSA `AirBody` directly into a verified `CanonFn`.
pub fn lower_air_to_canon(air: &AirBody, params: Vec<(String, CanonTy)>, ret_ty: CanonTy) -> CanonFn {
    let mut blocks: Vec<CanonBlock> = air
        .cfg_blocks
        .iter()
        .map(|b| CanonBlock {
            id: b.id.0 as u32,
            insts: Vec::new(),
        })
        .collect();

    for i in 0..air.inst_count() {
        let op = air.ops[i];
        if op == AirOp::Nop {
            continue;
        }
        let blk = air.blocks[i].0 as usize;
        let id = i as ValId;
        let mode = match air.flags[i] {
            air_flags::ARITH_WRAP => ArithMode::Wrap,
            air_flags::ARITH_SAT => ArithMode::Sat,
            _ => ArithMode::Trap,
        };
        let air_to_canon_ty = |t: arvel_base::TypeId| -> CanonTy {
            if t == arvel_base::prim::F64 {
                CanonTy::F64
            } else if t == arvel_base::prim::F32 {
                CanonTy::F32
            } else if t == arvel_base::prim::BOOL {
                CanonTy::Bool
            } else {
                CanonTy::I64
            }
        };
        let is_float_val = |vid: ValId| -> bool {
            let idx = vid as usize;
            idx < air.types.len()
                && (air.types[idx] == arvel_base::prim::F64
                    || air.types[idx] == arvel_base::prim::F32)
        };
        let (ty, cop) = match op {
            AirOp::ConstInt => (
                CanonTy::I64,
                CanonOp::ConstI64(air.int_consts[air.lhs[i] as usize]),
            ),
            AirOp::ConstFloat => (
                if air.types[i] == arvel_base::prim::F32 {
                    CanonTy::F32
                } else {
                    CanonTy::F64
                },
                CanonOp::ConstF64(air.float_consts[air.lhs[i] as usize]),
            ),
            AirOp::ConstBool => (CanonTy::Bool, CanonOp::ConstBool(air.lhs[i] != 0)),
            AirOp::Param => (air_to_canon_ty(air.types[i]), CanonOp::Param(air.lhs[i])),
            AirOp::FAdd => (
                air_to_canon_ty(air.types[i]),
                CanonOp::FAdd {
                    mode: FpMode::StrictIeee754,
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::FSub => (
                air_to_canon_ty(air.types[i]),
                CanonOp::FSub {
                    mode: FpMode::StrictIeee754,
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::FMul => (
                air_to_canon_ty(air.types[i]),
                CanonOp::FMul {
                    mode: FpMode::StrictIeee754,
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::FDiv => (
                air_to_canon_ty(air.types[i]),
                CanonOp::FDiv {
                    mode: FpMode::StrictIeee754,
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::Fma => {
                let start = air.lhs[i] as usize;
                let a = air.extra_u32[start];
                let b_v = air.extra_u32[start + 1];
                let c_v = air.extra_u32[start + 2];
                (
                    air_to_canon_ty(air.types[i]),
                    CanonOp::Fma {
                        mode: FpMode::StrictIeee754,
                        a,
                        b: b_v,
                        c: c_v,
                    },
                )
            }
            AirOp::FSqrt => (air_to_canon_ty(air.types[i]), CanonOp::FSqrt { src: air.lhs[i] }),
            AirOp::FNeg => (air_to_canon_ty(air.types[i]), CanonOp::FNeg { src: air.lhs[i] }),
            AirOp::Sitofp => (air_to_canon_ty(air.types[i]), CanonOp::Sitofp { src: air.lhs[i] }),
            AirOp::Fptosi => (CanonTy::I64, CanonOp::Fptosi { src: air.lhs[i] }),
            AirOp::FpExt => (CanonTy::F64, CanonOp::FpExt { src: air.lhs[i] }),
            AirOp::FpTrunc => (CanonTy::F32, CanonOp::FpTrunc { src: air.lhs[i] }),
            AirOp::BitcastToI64 => (CanonTy::I64, CanonOp::BitcastToI64 { src: air.lhs[i] }),
            AirOp::BitcastFromI64 => (
                air_to_canon_ty(air.types[i]),
                CanonOp::BitcastFromI64 { src: air.lhs[i] },
            ),
            AirOp::Add => (
                CanonTy::I64,
                CanonOp::Add {
                    mode,
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::Sub => (
                CanonTy::I64,
                CanonOp::Sub {
                    mode,
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::Mul => (
                CanonTy::I64,
                CanonOp::Mul {
                    mode,
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::Div => (
                CanonTy::I64,
                CanonOp::SDivTrap {
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::Rem => (
                CanonTy::I64,
                CanonOp::SRemTrap {
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::BitAnd => (
                CanonTy::I64,
                CanonOp::BitAnd {
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::BitOr => (
                CanonTy::I64,
                CanonOp::BitOr {
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::BitXor => (
                CanonTy::I64,
                CanonOp::BitXor {
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::Shl => (
                CanonTy::I64,
                CanonOp::ShlWrap {
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::Shr => (
                CanonTy::I64,
                CanonOp::AShrWrap {
                    lhs: air.lhs[i],
                    rhs: air.rhs[i],
                },
            ),
            AirOp::CmpEq => (
                CanonTy::Bool,
                if is_float_val(air.lhs[i]) {
                    CanonOp::FCmp { pred: CmpPred::Oeq, lhs: air.lhs[i], rhs: air.rhs[i] }
                } else {
                    CanonOp::ICmp { pred: CmpPred::Eq, lhs: air.lhs[i], rhs: air.rhs[i] }
                },
            ),
            AirOp::CmpNe => (
                CanonTy::Bool,
                if is_float_val(air.lhs[i]) {
                    CanonOp::FCmp { pred: CmpPred::One, lhs: air.lhs[i], rhs: air.rhs[i] }
                } else {
                    CanonOp::ICmp { pred: CmpPred::Ne, lhs: air.lhs[i], rhs: air.rhs[i] }
                },
            ),
            AirOp::CmpLt => (
                CanonTy::Bool,
                if is_float_val(air.lhs[i]) {
                    CanonOp::FCmp { pred: CmpPred::Olt, lhs: air.lhs[i], rhs: air.rhs[i] }
                } else {
                    CanonOp::ICmp { pred: CmpPred::Slt, lhs: air.lhs[i], rhs: air.rhs[i] }
                },
            ),
            AirOp::CmpLe => (
                CanonTy::Bool,
                if is_float_val(air.lhs[i]) {
                    CanonOp::FCmp { pred: CmpPred::Ole, lhs: air.lhs[i], rhs: air.rhs[i] }
                } else {
                    CanonOp::ICmp { pred: CmpPred::Sle, lhs: air.lhs[i], rhs: air.rhs[i] }
                },
            ),
            AirOp::CmpGt => (
                CanonTy::Bool,
                if is_float_val(air.lhs[i]) {
                    CanonOp::FCmp { pred: CmpPred::Ogt, lhs: air.lhs[i], rhs: air.rhs[i] }
                } else {
                    CanonOp::ICmp { pred: CmpPred::Sgt, lhs: air.lhs[i], rhs: air.rhs[i] }
                },
            ),
            AirOp::CmpGe => (
                CanonTy::Bool,
                if is_float_val(air.lhs[i]) {
                    CanonOp::FCmp { pred: CmpPred::Oge, lhs: air.lhs[i], rhs: air.rhs[i] }
                } else {
                    CanonOp::ICmp { pred: CmpPred::Sge, lhs: air.lhs[i], rhs: air.rhs[i] }
                },
            ),
            AirOp::Phi => {
                let start = air.lhs[i] as usize;
                let count = air.rhs[i] as usize;
                let mut incoming = Vec::with_capacity(count);
                for k in 0..count {
                    let pb = air.extra_u32[start + k * 2];
                    let vi = air.extra_u32[start + k * 2 + 1];
                    incoming.push((pb, vi));
                }
                let pty = air_to_canon_ty(air.types[i]);
                (pty, CanonOp::Phi { incoming })
            }
            AirOp::Call => {
                let start = air.lhs[i] as usize;
                let argc = air.rhs[i] as usize;
                let sym_id = air.extra_u32[start] as usize;
                let callee = air.symbols[sym_id].clone();
                let mut args = Vec::with_capacity(argc);
                for k in 0..argc {
                    args.push(air.extra_u32[start + 1 + k]);
                }
                (air_to_canon_ty(air.types[i]), CanonOp::Call { callee, args })
            }
            AirOp::Br => (CanonTy::Void, CanonOp::Br { target: air.lhs[i] }),
            AirOp::CondBr => {
                let then_blk = air.rhs[i] & 0xFFFF;
                let else_blk = (air.rhs[i] >> 16) & 0xFFFF;
                (
                    CanonTy::Void,
                    CanonOp::CondBr {
                        cond: air.lhs[i],
                        then_blk,
                        else_blk,
                    },
                )
            }
            AirOp::Ret => (
                CanonTy::Void,
                CanonOp::Ret {
                    val: if ret_ty == CanonTy::Void {
                        None
                    } else {
                        Some(air.lhs[i])
                    },
                },
            ),
            AirOp::Alloca => (
                CanonTy::Ptr,
                CanonOp::Alloca {
                    size_bytes: air.lhs[i] as u64,
                    align_bytes: (air.rhs[i] as u64).max(8),
                },
            ),
            AirOp::FieldPtr => (
                CanonTy::Ptr,
                CanonOp::FieldAddr {
                    base: air.lhs[i],
                    byte_offset: air.rhs[i] as u64,
                },
            ),
            AirOp::Load => (CanonTy::I64, CanonOp::Load { ptr: air.lhs[i] }),
            AirOp::Store => (
                CanonTy::Void,
                CanonOp::Store {
                    ptr: air.lhs[i],
                    val: air.rhs[i],
                },
            ),
            AirOp::PtrToInt => (CanonTy::I64, CanonOp::PtrToInt { ptr: air.lhs[i] }),
            AirOp::IntToPtr => (CanonTy::Ptr, CanonOp::IntToPtr { val: air.lhs[i] }),
            AirOp::ConstStr => {
                let sidx = air.lhs[i] as usize;
                let bytes = air.str_lits.get(sidx).cloned().unwrap_or_default();
                let sym_name = format!(".str.{}.{sidx}", air.name.replace("::", "_"));
                (CanonTy::I64, CanonOp::ConstStr { sym_name, bytes })
            }
            AirOp::FnAddr => {
                let sidx = air.lhs[i] as usize;
                let sym_name = air.symbols.get(sidx).cloned().unwrap_or_default();
                (CanonTy::I64, CanonOp::FnAddr { sym_name })
            }
            AirOp::UnreachableTrap => (CanonTy::Void, CanonOp::TrapUnreachable),
            _ => (CanonTy::Void, CanonOp::TrapUnreachable),
        };
        // Never emit dead instructions after a block's terminator
        let is_phi = matches!(cop, CanonOp::Phi { .. });
        if !is_phi
            && blocks[blk]
                .insts
                .last()
                .is_some_and(|last| last.op.is_terminator())
        {
            continue;
        }
        blocks[blk].insts.push(CanonInst { id, ty, op: cop });
    }

    // Ensure Phis are ordered first in each block
    for b in &mut blocks {
        b.insts
            .sort_by_key(|inst| !matches!(inst.op, CanonOp::Phi { .. }));
    }

    // Attach DWARF5 `DbgDeclare` records right after each local/param's defining instruction.
    let mut next_dbg_id = (air.inst_count() as u32) + 100_000;
    for dl in &air.debug_locals {
        let mut inserted = false;
        for b in &mut blocks {
            if let Some(pos) = b.insts.iter().position(|inst| inst.id == dl.val_inst) {
                // Insert after `pos` (and after any leading phis)
                let mut ins = pos + 1;
                while ins < b.insts.len() && matches!(b.insts[ins].op, CanonOp::Phi { .. }) {
                    ins += 1;
                }
                b.insts.insert(
                    ins,
                    CanonInst {
                        id: next_dbg_id,
                        ty: CanonTy::Void,
                        op: CanonOp::DbgDeclare {
                            name: dl.name.clone(),
                            line: dl.line,
                            param_idx: dl.param_idx,
                            val: dl.val_inst,
                        },
                    },
                );
                next_dbg_id += 1;
                inserted = true;
                break;
            }
        }
        let _ = inserted;
    }

    let mut cf = CanonFn {
        name: air.name.clone(),
        params,
        ret_ty,
        blocks,
        is_exported: true,
    };
    crate::opt::optimize_canon_fn(&mut cf);
    cf
}
