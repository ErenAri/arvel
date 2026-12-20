//! Pillar 1 (`V5-PERF-BREAKTHROUGH`): Sound Static Range-Proof & ODeSSy-Style Guarded Loop Versioning.
//!
//! Operates strictly on verified `CanonFn` SSA IR without weakening `INV-02` or `INV-10`:
//! 1. `prove_non_overflow_arith`: computes sound closed `i64` intervals `[lo, hi]` and canonical
//!    loop induction bounds; upgrades `ArithMode::Trap` to `ProvenNoOverflow` (`nsw nuw`) or
//!    `ProvenNoSignedOverflow` (`nsw`) ONLY when overflow is mathematically impossible.
//! 2. `version_guarded_loops`: for single-latch counted loops reading/writing dense buffers
//!    (`rt_u8buf_*`, `rt_f32buf_*`, `rt_buf_*`), synthesizes a preheader bounds guard branching
//!    to a fast version (eliding proven-redundant inner bounds checks) or the untouched slow
//!    version (preserving deterministic out-of-bounds traps).

use rustc_hash::{FxHashMap, FxHashSet};

use crate::canon_ir::{ArithMode, CanonBlock, CanonFn, CanonInst, CanonOp, CanonTy, CmpPred, ValId};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Interval {
    lo: i64,
    hi: i64,
}

impl Interval {
    const TOP: Self = Self { lo: i64::MIN, hi: i64::MAX };

    const fn exact(c: i64) -> Self {
        Self { lo: c, hi: c }
    }

    const fn range(lo: i64, hi: i64) -> Self {
        if lo <= hi {
            Self { lo, hi }
        } else {
            Self::TOP
        }
    }

    fn join(self, other: Self) -> Self {
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }
}

/// Run Pillar 1 optimization passes on a lowered `CanonFn`.
pub fn optimize_canon_fn(f: &mut CanonFn) {
    prove_non_overflow_arith(f);
    version_guarded_loops(f);
    // Re-run range proof once after loop versioning so cloned fast loops also get `nsw nuw`.
    prove_non_overflow_arith(f);
}

fn known_call_interval(callee: &str) -> Option<Interval> {
    match callee {
        "pal_load_u8" | "rt_load_u8" | "rt_u8buf_get" | "rt_u8buf_get_unchecked" => {
            Some(Interval::range(0, 255))
        }
        "rt_load_u32" => Some(Interval::range(0, 4_294_967_295)),
        "rt_load_i32" => Some(Interval::range(i32::MIN as i64, i32::MAX as i64)),
        "rt_ctz64" => Some(Interval::range(0, 64)),
        "simd_u8x16_eq_mask" => Some(Interval::range(0, 65_535)),
        "rt_buf_len"
        | "rt_u8buf_len"
        | "rt_f32buf_len"
        | "rt_f64buf_len"
        | "rt_i32buf_len"
        | "rt_slice_len"
        | "pal_cpu_count"
        | "pal_open_socket_count" => Some(Interval::range(0, 1i64 << 44)),
        _ => None,
    }
}

/// Sound static interval & canonical induction variable range-proof pass.
pub fn prove_non_overflow_arith(f: &mut CanonFn) {
    let mut intervals: FxHashMap<ValId, Interval> = FxHashMap::default();
    let mut inst_by_id: FxHashMap<ValId, (u32, CanonOp)> = FxHashMap::default();
    let mut block_idx_by_id: FxHashMap<u32, usize> = FxHashMap::default();

    for (bi, b) in f.blocks.iter().enumerate() {
        block_idx_by_id.insert(b.id, bi);
        for inst in &b.insts {
            inst_by_id.insert(inst.id, (b.id, inst.op.clone()));
            match &inst.op {
                CanonOp::ConstI64(c) => {
                    intervals.insert(inst.id, Interval::exact(*c));
                }
                CanonOp::Call { callee, .. } => {
                    if let Some(iv) = known_call_interval(callee) {
                        intervals.insert(inst.id, iv);
                    }
                }
                _ => {}
            }
        }
    }

    // 1. Identify canonical induction variables in loop headers:
    //    Header H has Phi(pre -> init, latch -> next) and ends with CondBr(ICmp(Slt/Sgt, phi, limit), then_b, else_b).
    let mut proven_no_ovf: FxHashSet<ValId> = FxHashSet::default();
    for b in &f.blocks {
        let Some(last) = b.insts.last() else { continue };
        let CanonOp::CondBr { cond, .. } = &last.op else { continue };
        let Some((_, CanonOp::ICmp { pred, lhs: cmp_lhs, rhs: cmp_rhs })) = inst_by_id.get(cond) else {
            continue;
        };

        for inst in &b.insts {
            let CanonOp::Phi { incoming } = &inst.op else { continue };
            if incoming.len() != 2 {
                continue;
            }
            let phi_id = inst.id;
            // Try both orientations of (pre, latch)
            for &(init_idx, latch_idx) in &[(0usize, 1usize), (1usize, 0usize)] {
                let (_, init_v) = incoming[init_idx];
                let (_, next_v) = incoming[latch_idx];
                let Some((_, next_op)) = inst_by_id.get(&next_v) else { continue };

                // Ascending: while phi < limit { ... phi = phi + k }
                if *pred == CmpPred::Slt && *cmp_lhs == phi_id {
                    let init_iv = intervals.get(&init_v).copied().unwrap_or(Interval::TOP);
                    if init_iv.lo >= 0
                        && let CanonOp::Add { mode: ArithMode::Trap, lhs, rhs } = next_op
                    {
                        let step_opt = if *lhs == phi_id {
                            intervals.get(rhs).and_then(|iv| if iv.lo == iv.hi { Some(iv.lo) } else { None })
                        } else if *rhs == phi_id {
                            intervals.get(lhs).and_then(|iv| if iv.lo == iv.hi { Some(iv.lo) } else { None })
                        } else {
                            None
                        };
                        if let Some(k) = step_opt
                            && k > 0
                        {
                            let lim_iv = intervals.get(cmp_rhs).copied().unwrap_or(Interval::TOP);
                            // If k == 1, phi < limit <= i64::MAX => phi <= i64::MAX - 1 => phi + 1 <= i64::MAX (always safe!)
                            // For k > 1, require limit.hi <= i64::MAX - k.
                            if k == 1 || lim_iv.hi <= i64::MAX - k {
                                proven_no_ovf.insert(next_v);
                                let phi_hi = lim_iv.hi.saturating_sub(1).max(init_iv.hi);
                                intervals.insert(phi_id, Interval::range(init_iv.lo, phi_hi));
                            }
                        }
                    }
                }

                // Descending: while phi > 0 { ... phi = phi - 1 }
                if *pred == CmpPred::Sgt && *cmp_lhs == phi_id {
                    let rhs_iv = intervals.get(cmp_rhs).copied().unwrap_or(Interval::TOP);
                    if rhs_iv.lo >= 0
                        && let CanonOp::Sub { mode: ArithMode::Trap, lhs, rhs } = next_op
                        && *lhs == phi_id
                        && let Some(step_iv) = intervals.get(rhs)
                        && step_iv.lo == 1
                        && step_iv.hi == 1
                    {
                        proven_no_ovf.insert(next_v);
                        let init_iv = intervals.get(&init_v).copied().unwrap_or(Interval::TOP);
                        if init_iv.lo >= 0 {
                            intervals.insert(phi_id, Interval::range(0, init_iv.hi));
                        }
                    }
                }
            }
        }
    }

    // 2. Monotone interval propagation (3 passes over blocks)
    for _ in 0..3 {
        for b in &f.blocks {
            for inst in &b.insts {
                if intervals.contains_key(&inst.id) {
                    continue;
                }
                let derived = match &inst.op {
                    CanonOp::BitAnd { lhs, rhs } => {
                        let l = intervals.get(lhs).copied();
                        let r = intervals.get(rhs).copied();
                        if let Some(riv) = r
                            && riv.lo == riv.hi
                            && riv.lo >= 0
                        {
                            Some(Interval::range(0, riv.lo))
                        } else if let Some(liv) = l
                            && liv.lo == liv.hi
                            && liv.lo >= 0
                        {
                            Some(Interval::range(0, liv.lo))
                        } else {
                            None
                        }
                    }
                    CanonOp::AShrWrap { lhs, rhs } => {
                        if let (Some(liv), Some(riv)) = (intervals.get(lhs), intervals.get(rhs))
                            && riv.lo == riv.hi
                            && (0..63).contains(&riv.lo)
                        {
                            Some(Interval::range(liv.lo >> riv.lo, liv.hi >> riv.lo))
                        } else {
                            None
                        }
                    }
                    CanonOp::ShlWrap { lhs, rhs } => {
                        if let (Some(liv), Some(riv)) = (intervals.get(lhs), intervals.get(rhs))
                            && riv.lo == riv.hi
                            && (0..62).contains(&riv.lo)
                            && liv.lo >= 0
                            && liv.hi <= (i64::MAX >> riv.lo)
                        {
                            Some(Interval::range(liv.lo << riv.lo, liv.hi << riv.lo))
                        } else {
                            None
                        }
                    }
                    CanonOp::Add { lhs, rhs, .. } => {
                        if let (Some(a), Some(c)) = (intervals.get(lhs), intervals.get(rhs))
                            && let (Some(lo), Some(hi)) = (a.lo.checked_add(c.lo), a.hi.checked_add(c.hi))
                        {
                            Some(Interval::range(lo, hi))
                        } else {
                            None
                        }
                    }
                    CanonOp::Sub { lhs, rhs, .. } => {
                        if let (Some(a), Some(c)) = (intervals.get(lhs), intervals.get(rhs))
                            && let (Some(lo), Some(hi)) = (a.lo.checked_sub(c.hi), a.hi.checked_sub(c.lo))
                        {
                            Some(Interval::range(lo, hi))
                        } else {
                            None
                        }
                    }
                    CanonOp::Mul { lhs, rhs, .. } => {
                        if let (Some(a), Some(c)) = (intervals.get(lhs), intervals.get(rhs)) {
                            let corners = [
                                a.lo.checked_mul(c.lo),
                                a.lo.checked_mul(c.hi),
                                a.hi.checked_mul(c.lo),
                                a.hi.checked_mul(c.hi),
                            ];
                            if corners.iter().all(Option::is_some) {
                                let lo = corners.iter().flatten().copied().min().unwrap();
                                let hi = corners.iter().flatten().copied().max().unwrap();
                                Some(Interval::range(lo, hi))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                    CanonOp::Phi { incoming } => {
                        if !incoming.is_empty() && incoming.iter().all(|(_, v)| intervals.contains_key(v)) {
                            let mut acc = intervals[&incoming[0].1];
                            for &(_, v) in &incoming[1..] {
                                acc = acc.join(intervals[&v]);
                            }
                            Some(acc)
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some(iv) = derived {
                    intervals.insert(inst.id, iv);
                }
            }
        }
    }

    // 3. Upgrade proven-safe Trap arithmetic instructions to ProvenNoOverflow / ProvenNoSignedOverflow
    for b in &mut f.blocks {
        for inst in &mut b.insts {
            if proven_no_ovf.contains(&inst.id) {
                match &mut inst.op {
                    CanonOp::Add { mode, .. } | CanonOp::Sub { mode, .. } if *mode == ArithMode::Trap => {
                        *mode = ArithMode::ProvenNoOverflow;
                        continue;
                    }
                    _ => {}
                }
            }
            match &mut inst.op {
                CanonOp::Add { mode, lhs, rhs } if *mode == ArithMode::Trap => {
                    if let (Some(a), Some(c)) = (intervals.get(lhs), intervals.get(rhs))
                        && a.lo.checked_add(c.lo).is_some()
                        && a.hi.checked_add(c.hi).is_some()
                    {
                        *mode = if a.lo >= 0 && c.lo >= 0 {
                            ArithMode::ProvenNoOverflow
                        } else {
                            ArithMode::ProvenNoSignedOverflow
                        };
                    }
                }
                CanonOp::Sub { mode, lhs, rhs } if *mode == ArithMode::Trap => {
                    if let (Some(a), Some(c)) = (intervals.get(lhs), intervals.get(rhs))
                        && a.lo.checked_sub(c.hi).is_some()
                        && a.hi.checked_sub(c.lo).is_some()
                    {
                        *mode = if a.lo >= c.hi && c.lo >= 0 {
                            ArithMode::ProvenNoOverflow
                        } else {
                            ArithMode::ProvenNoSignedOverflow
                        };
                    }
                }
                CanonOp::Mul { mode, lhs, rhs } if *mode == ArithMode::Trap => {
                    if let (Some(a), Some(c)) = (intervals.get(lhs), intervals.get(rhs))
                        && a.lo.checked_mul(c.lo).is_some()
                        && a.lo.checked_mul(c.hi).is_some()
                        && a.hi.checked_mul(c.lo).is_some()
                        && a.hi.checked_mul(c.hi).is_some()
                    {
                        *mode = if a.lo >= 0 && c.lo >= 0 {
                            ArithMode::ProvenNoOverflow
                        } else {
                            ArithMode::ProvenNoSignedOverflow
                        };
                    }
                }
                _ => {}
            }
        }
    }
}

fn unchecked_buf_callee(callee: &str) -> Option<(&'static str, &'static str)> {
    match callee {
        "rt_u8buf_get" => Some(("rt_u8buf_get_unchecked", "rt_u8buf_len")),
        "rt_u8buf_set" => Some(("rt_u8buf_set_unchecked", "rt_u8buf_len")),
        "rt_f32buf_get_bits" => Some(("rt_f32buf_get_bits_unchecked", "rt_f32buf_len")),
        "rt_f32buf_set_bits" => Some(("rt_f32buf_set_bits_unchecked", "rt_f32buf_len")),
        "rt_f64buf_get_bits" => Some(("rt_f64buf_get_bits_unchecked", "rt_f64buf_len")),
        "rt_f64buf_set_bits" => Some(("rt_f64buf_set_bits_unchecked", "rt_f64buf_len")),
        "rt_i32buf_get" => Some(("rt_i32buf_get_unchecked", "rt_i32buf_len")),
        "rt_i32buf_set" => Some(("rt_i32buf_set_unchecked", "rt_i32buf_len")),
        "rt_slice_get_f64" => Some(("rt_slice_get_f64_unchecked", "rt_slice_len")),
        "rt_slice_get_f32" => Some(("rt_slice_get_f32_unchecked", "rt_slice_len")),
        "rt_slice_get_i64" => Some(("rt_slice_get_i64_unchecked", "rt_slice_len")),
        "rt_slice_get_i32" => Some(("rt_slice_get_i32_unchecked", "rt_slice_len")),
        "rt_slice_get_u8" => Some(("rt_slice_get_u8_unchecked", "rt_slice_len")),
        "rt_buf_get" => Some(("rt_buf_get_unchecked", "rt_buf_len")),
        "rt_buf_set" => Some(("rt_buf_set_unchecked", "rt_buf_len")),
        _ => None,
    }
}

fn remap_op(op: &CanonOp, vmap: &FxHashMap<ValId, ValId>, bmap: &FxHashMap<u32, u32>) -> CanonOp {
    let rv = |v: ValId| *vmap.get(&v).unwrap_or(&v);
    let rb = |b: u32| *bmap.get(&b).unwrap_or(&b);
    match op {
        CanonOp::Add { mode, lhs, rhs } => CanonOp::Add { mode: *mode, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::Sub { mode, lhs, rhs } => CanonOp::Sub { mode: *mode, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::Mul { mode, lhs, rhs } => CanonOp::Mul { mode: *mode, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::SDivTrap { lhs, rhs } => CanonOp::SDivTrap { lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::SRemTrap { lhs, rhs } => CanonOp::SRemTrap { lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::BitAnd { lhs, rhs } => CanonOp::BitAnd { lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::BitOr { lhs, rhs } => CanonOp::BitOr { lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::BitXor { lhs, rhs } => CanonOp::BitXor { lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::ShlWrap { lhs, rhs } => CanonOp::ShlWrap { lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::AShrWrap { lhs, rhs } => CanonOp::AShrWrap { lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::FAdd { mode, lhs, rhs } => CanonOp::FAdd { mode: *mode, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::FSub { mode, lhs, rhs } => CanonOp::FSub { mode: *mode, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::FMul { mode, lhs, rhs } => CanonOp::FMul { mode: *mode, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::FDiv { mode, lhs, rhs } => CanonOp::FDiv { mode: *mode, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::Fma { mode, a, b, c } => CanonOp::Fma { mode: *mode, a: rv(*a), b: rv(*b), c: rv(*c) },
        CanonOp::FMin { mode, lhs, rhs } => CanonOp::FMin { mode: *mode, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::FMax { mode, lhs, rhs } => CanonOp::FMax { mode: *mode, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::CanonNan { src } => CanonOp::CanonNan { src: rv(*src) },
        CanonOp::FSqrt { src } => CanonOp::FSqrt { src: rv(*src) },
        CanonOp::FNeg { src } => CanonOp::FNeg { src: rv(*src) },
        CanonOp::Sitofp { src } => CanonOp::Sitofp { src: rv(*src) },
        CanonOp::Fptosi { src } => CanonOp::Fptosi { src: rv(*src) },
        CanonOp::FpExt { src } => CanonOp::FpExt { src: rv(*src) },
        CanonOp::FpTrunc { src } => CanonOp::FpTrunc { src: rv(*src) },
        CanonOp::BitcastToI64 { src } => CanonOp::BitcastToI64 { src: rv(*src) },
        CanonOp::BitcastFromI64 { src } => CanonOp::BitcastFromI64 { src: rv(*src) },
        CanonOp::ICmp { pred, lhs, rhs } => CanonOp::ICmp { pred: *pred, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::FCmp { pred, lhs, rhs } => CanonOp::FCmp { pred: *pred, lhs: rv(*lhs), rhs: rv(*rhs) },
        CanonOp::Load { ptr } => CanonOp::Load { ptr: rv(*ptr) },
        CanonOp::Store { ptr, val } => CanonOp::Store { ptr: rv(*ptr), val: rv(*val) },
        CanonOp::FieldAddr { base, byte_offset } => CanonOp::FieldAddr { base: rv(*base), byte_offset: *byte_offset },
        CanonOp::PtrToInt { ptr } => CanonOp::PtrToInt { ptr: rv(*ptr) },
        CanonOp::IntToPtr { val } => CanonOp::IntToPtr { val: rv(*val) },
        CanonOp::AtomicLoad { ptr, ordering } => CanonOp::AtomicLoad { ptr: rv(*ptr), ordering: *ordering },
        CanonOp::AtomicStore { ptr, val, ordering } => CanonOp::AtomicStore { ptr: rv(*ptr), val: rv(*val), ordering: *ordering },
        CanonOp::ArenaDrop { arena } => CanonOp::ArenaDrop { arena: rv(*arena) },
        CanonOp::ArenaInsert { arena, elem_ptr } => CanonOp::ArenaInsert { arena: rv(*arena), elem_ptr: rv(*elem_ptr) },
        CanonOp::ArenaRemove { arena, handle, out_ptr } => CanonOp::ArenaRemove { arena: rv(*arena), handle: rv(*handle), out_ptr: rv(*out_ptr) },
        CanonOp::ArenaContains { arena, handle } => CanonOp::ArenaContains { arena: rv(*arena), handle: rv(*handle) },
        CanonOp::ArenaGetChecked { arena, handle } => CanonOp::ArenaGetChecked { arena: rv(*arena), handle: rv(*handle) },
        CanonOp::ArenaPin { arena, handle } => CanonOp::ArenaPin { arena: rv(*arena), handle: rv(*handle) },
        CanonOp::ArenaGetPinned { arena, pinned } => CanonOp::ArenaGetPinned { arena: rv(*arena), pinned: rv(*pinned) },
        CanonOp::Call { callee, args } => CanonOp::Call {
            callee: callee.clone(),
            args: args.iter().map(|&a| rv(a)).collect(),
        },
        CanonOp::Br { target } => CanonOp::Br { target: rb(*target) },
        CanonOp::CondBr { cond, then_blk, else_blk } => CanonOp::CondBr {
            cond: rv(*cond),
            then_blk: rb(*then_blk),
            else_blk: rb(*else_blk),
        },
        CanonOp::Phi { incoming } => CanonOp::Phi {
            incoming: incoming.iter().map(|&(b, v)| (rb(b), rv(v))).collect(),
        },
        CanonOp::Ret { val } => CanonOp::Ret { val: val.map(rv) },
        CanonOp::DbgDeclare { name, line, param_idx, val } => CanonOp::DbgDeclare {
            name: name.clone(),
            line: *line,
            param_idx: *param_idx,
            val: rv(*val),
        },
        other => other.clone(),
    }
}

/// ODeSSy-style preheader guard synthesis for simple 2-block counted loops over dense buffers.
pub fn version_guarded_loops(f: &mut CanonFn) {
    let mut max_val: ValId = 0;
    let mut max_blk: u32 = 0;
    for b in &f.blocks {
        max_blk = max_blk.max(b.id);
        for inst in &b.insts {
            max_val = max_val.max(inst.id);
        }
    }
    let mut next_val = max_val + 1;
    let mut next_blk = max_blk + 1;

    // Map block_id -> index & find simple 2-block loops (header, body)
    let mut candidates = Vec::new();
    let blk_map: FxHashMap<u32, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();

    for (hi, hblk) in f.blocks.iter().enumerate() {
        let Some(CanonOp::CondBr { cond, then_blk, else_blk }) = hblk.insts.last().map(|i| &i.op) else {
            continue;
        };
        let Some(&bi) = blk_map.get(then_blk) else { continue };
        if bi == hi {
            continue;
        }
        let bblk = &f.blocks[bi];
        // Require body block to unconditionally jump back to header (single-latch simple loop)
        if !matches!(bblk.insts.last().map(|i| &i.op), Some(CanonOp::Br { target }) if *target == hblk.id) {
            continue;
        }
        // Require cond to be `ICmp { Slt, lhs: phi_i, rhs: limit }` in hblk
        let Some(CanonOp::ICmp { pred: CmpPred::Slt, lhs: phi_i, rhs: limit }) =
            hblk.insts.iter().find(|i| i.id == *cond).map(|i| &i.op)
        else {
            continue;
        };
        // Find preheader block (must be unique non-body predecessor of hblk ending in Br(hblk.id))
        let mut pre_blks = Vec::new();
        for pb in &f.blocks {
            if pb.id == bblk.id {
                continue;
            }
            if matches!(pb.insts.last().map(|i| &i.op), Some(CanonOp::Br { target }) if *target == hblk.id) {
                pre_blks.push(pb.id);
            }
        }
        if pre_blks.len() != 1 {
            continue;
        }
        let pre_id = pre_blks[0];

        // Collect all ValIds defined inside {hblk, bblk} so we know what is loop-invariant
        let mut loop_defs: FxHashSet<ValId> = FxHashSet::default();
        for inst in hblk.insts.iter().chain(bblk.insts.iter()) {
            loop_defs.insert(inst.id);
        }
        if loop_defs.contains(limit) {
            continue;
        }

        // Verify phi_i is a 2-incoming Phi(pre_id -> init_i, bblk.id -> next_i)
        let Some(CanonOp::Phi { incoming }) = hblk.insts.iter().find(|i| i.id == *phi_i).map(|i| &i.op) else {
            continue;
        };
        if incoming.len() != 2 {
            continue;
        }
        let Some(&(_, init_i)) = incoming.iter().find(|&&(b, _)| b == pre_id) else {
            continue;
        };
        if loop_defs.contains(&init_i) {
            continue;
        }

        // Find dense buffer accesses in bblk of the form `rt_*buf_{get,set}(buf, phi_i, ...)` with loop-invariant `buf`
        let mut guarded_bufs: Vec<(ValId, &'static str)> = Vec::new();
        let mut seen_bufs: FxHashSet<(ValId, &'static str)> = FxHashSet::default();
        for inst in &bblk.insts {
            if let CanonOp::Call { callee, args } = &inst.op
                && let Some((_, len_fn)) = unchecked_buf_callee(callee)
                && args.len() >= 2
                && args[1] == *phi_i
                && !loop_defs.contains(&args[0])
                && seen_bufs.insert((args[0], len_fn))
            {
                guarded_bufs.push((args[0], len_fn));
            }
        }
        if guarded_bufs.is_empty() {
            continue;
        }

        // Ensure no value defined inside bblk is used outside {hblk, bblk}.
        // Also check whether exit_blk has hblk as its sole predecessor (so exit_blk can cleanly host merge Phis for any hblk values used after the loop).
        let mut bblk_defs: FxHashSet<ValId> = FxHashSet::default();
        for inst in &bblk.insts {
            bblk_defs.insert(inst.id);
        }
        let mut hblk_defs: FxHashSet<ValId> = FxHashSet::default();
        for inst in &hblk.insts {
            hblk_defs.insert(inst.id);
        }
        let mut bblk_escapes = false;
        let mut hblk_escaped_vals: Vec<ValId> = Vec::new();
        let mut hblk_escaped_set: FxHashSet<ValId> = FxHashSet::default();
        let mut exit_preds = 0usize;
        for ob in &f.blocks {
            if let Some(last) = ob.insts.last() {
                match last.op {
                    CanonOp::Br { target } if target == *else_blk => exit_preds += 1,
                    CanonOp::CondBr { then_blk: t, else_blk: e, .. } if t == *else_blk || e == *else_blk => exit_preds += 1,
                    _ => {}
                }
            }
            if ob.id == hblk.id || ob.id == bblk.id {
                continue;
            }
            for inst in &ob.insts {
                let mut uses = Vec::new();
                collect_uses(&inst.op, &mut uses);
                if uses.iter().any(|u| bblk_defs.contains(u)) {
                    bblk_escapes = true;
                    break;
                }
                for u in uses {
                    if hblk_defs.contains(&u) && hblk_escaped_set.insert(u) {
                        hblk_escaped_vals.push(u);
                    }
                }
            }
        }
        if bblk_escapes || (!hblk_escaped_vals.is_empty() && exit_preds != 1) {
            continue;
        }

        candidates.push((pre_id, hblk.id, bblk.id, *else_blk, *phi_i, init_i, *limit, guarded_bufs, hblk_escaped_vals));
    }

    for (pre_id, h_id, b_id, exit_id, phi_i, init_i, limit, guarded_bufs, hblk_escaped_vals) in candidates {
        // Clone hblk and bblk into fast_h and fast_b
        let fast_h_id = next_blk;
        next_blk += 1;
        let fast_b_id = next_blk;
        next_blk += 1;

        let hblk = f.blocks.iter().find(|b| b.id == h_id).unwrap().clone();
        let bblk = f.blocks.iter().find(|b| b.id == b_id).unwrap().clone();

        let mut vmap: FxHashMap<ValId, ValId> = FxHashMap::default();
        for inst in hblk.insts.iter().chain(bblk.insts.iter()) {
            vmap.insert(inst.id, next_val);
            next_val += 1;
        }

        // Synthesize chain of guard blocks:
        //   guard_0: check init_i >= 0 -> guard_1 else h_id
        //   guard_k: len = len_fn(buf); limit <= len -> guard_{k+1} (or fast_h_id) else h_id
        let mut guard_blocks: Vec<CanonBlock> = Vec::new();
        let first_guard_id = next_blk;
        next_blk += 1;
        let mut cur_guard_id = first_guard_id;

        // Guard 0: init_i >= 0
        let z_id = next_val; next_val += 1;
        let g0_cmp = next_val; next_val += 1;
        let next_g_id = next_blk; next_blk += 1;
        guard_blocks.push(CanonBlock {
            id: cur_guard_id,
            insts: vec![
                CanonInst { id: z_id, ty: CanonTy::I64, op: CanonOp::ConstI64(0) },
                CanonInst { id: g0_cmp, ty: CanonTy::Bool, op: CanonOp::ICmp { pred: CmpPred::Sge, lhs: init_i, rhs: z_id } },
                CanonInst { id: next_val, ty: CanonTy::Void, op: CanonOp::CondBr { cond: g0_cmp, then_blk: next_g_id, else_blk: h_id } },
            ],
        });
        next_val += 1;
        cur_guard_id = next_g_id;

        let mut last_guard_id = cur_guard_id;
        for (gi, &(buf_v, len_fn)) in guarded_bufs.iter().enumerate() {
            let is_last = gi + 1 == guarded_bufs.len();
            let pass_target = if is_last {
                last_guard_id = cur_guard_id;
                fast_h_id
            } else {
                let ng = next_blk;
                next_blk += 1;
                ng
            };
            let len_v = next_val; next_val += 1;
            let cmp_v = next_val; next_val += 1;
            let br_v = next_val; next_val += 1;
            guard_blocks.push(CanonBlock {
                id: cur_guard_id,
                insts: vec![
                    CanonInst { id: len_v, ty: CanonTy::I64, op: CanonOp::Call { callee: len_fn.to_owned(), args: vec![buf_v] } },
                    CanonInst { id: cmp_v, ty: CanonTy::Bool, op: CanonOp::ICmp { pred: CmpPred::Sle, lhs: limit, rhs: len_v } },
                    CanonInst { id: br_v, ty: CanonTy::Void, op: CanonOp::CondBr { cond: cmp_v, then_blk: pass_target, else_blk: h_id } },
                ],
            });
            if !is_last {
                cur_guard_id = pass_target;
            }
        }

        // Redirect pre_id -> first_guard_id
        if let Some(pb) = f.blocks.iter_mut().find(|b| b.id == pre_id)
            && let Some(last) = pb.insts.last_mut()
        {
            last.op = CanonOp::Br { target: first_guard_id };
        }

        // Update slow hblk phis: pre_id is replaced by ALL guard_blocks that jump to h_id!
        let slow_preds: Vec<u32> = guard_blocks.iter().map(|g| g.id).collect();
        if let Some(sh) = f.blocks.iter_mut().find(|b| b.id == h_id) {
            for inst in &mut sh.insts {
                if let CanonOp::Phi { incoming } = &mut inst.op {
                    let mut new_inc = Vec::new();
                    for &(b, v) in incoming.iter() {
                        if b == pre_id {
                            for &gp in &slow_preds {
                                new_inc.push((gp, v));
                            }
                        } else {
                            new_inc.push((b, v));
                        }
                    }
                    *incoming = new_inc;
                }
            }
        }

        // Build fast_h and fast_b
        let mut bmap: FxHashMap<u32, u32> = FxHashMap::default();
        bmap.insert(h_id, fast_h_id);
        bmap.insert(b_id, fast_b_id);
        bmap.insert(pre_id, last_guard_id);

        let fast_h_insts: Vec<CanonInst> = hblk
            .insts
            .iter()
            .map(|inst| CanonInst {
                id: vmap[&inst.id],
                ty: inst.ty,
                op: remap_op(&inst.op, &vmap, &bmap),
            })
            .collect();

        let guarded_buf_set: FxHashSet<ValId> = guarded_bufs.iter().map(|&(b, _)| b).collect();
        let fast_phi_i = vmap[&phi_i];
        let fast_b_insts: Vec<CanonInst> = bblk
            .insts
            .iter()
            .map(|inst| {
                let mut op = remap_op(&inst.op, &vmap, &bmap);
                if let CanonOp::Call { callee, args } = &mut op
                    && let Some((unchk, _)) = unchecked_buf_callee(callee)
                    && args.len() >= 2
                    && args[1] == fast_phi_i
                    && guarded_buf_set.contains(&args[0])
                {
                    *callee = unchk.to_owned();
                }
                CanonInst {
                    id: vmap[&inst.id],
                    ty: inst.ty,
                    op,
                }
            })
            .collect();

        // Update exit_blk phis and insert merge Phis for any h_id values used after the loop
        if let Some(eb) = f.blocks.iter_mut().find(|b| b.id == exit_id) {
            for inst in &mut eb.insts {
                if let CanonOp::Phi { incoming } = &mut inst.op
                    && let Some(&(_, v)) = incoming.iter().find(|&&(b, _)| b == h_id)
                {
                    let fv = *vmap.get(&v).unwrap_or(&v);
                    incoming.push((fast_h_id, fv));
                }
            }
        }
        if !hblk_escaped_vals.is_empty() {
            let mut merge_map: FxHashMap<ValId, ValId> = FxHashMap::default();
            let mut merge_phis: Vec<CanonInst> = Vec::new();
            for hv in hblk_escaped_vals {
                let hty = hblk.insts.iter().find(|i| i.id == hv).map(|i| i.ty).unwrap_or(CanonTy::I64);
                let mv = next_val;
                next_val += 1;
                merge_map.insert(hv, mv);
                merge_phis.push(CanonInst {
                    id: mv,
                    ty: hty,
                    op: CanonOp::Phi {
                        incoming: vec![(h_id, hv), (fast_h_id, vmap[&hv])],
                    },
                });
            }
            let empty_bmap: FxHashMap<u32, u32> = FxHashMap::default();
            for ob in &mut f.blocks {
                if ob.id == h_id || ob.id == b_id {
                    continue;
                }
                for inst in &mut ob.insts {
                    if ob.id == exit_id && matches!(inst.op, CanonOp::Phi { .. }) {
                        continue;
                    }
                    inst.op = remap_op(&inst.op, &merge_map, &empty_bmap);
                }
            }
            if let Some(eb) = f.blocks.iter_mut().find(|b| b.id == exit_id) {
                for (k, phi) in merge_phis.into_iter().enumerate() {
                    eb.insts.insert(k, phi);
                }
            }
        }

        f.blocks.extend(guard_blocks);
        f.blocks.push(CanonBlock { id: fast_h_id, insts: fast_h_insts });
        f.blocks.push(CanonBlock { id: fast_b_id, insts: fast_b_insts });
    }
}

fn collect_uses(op: &CanonOp, out: &mut Vec<ValId>) {
    match op {
        CanonOp::Add { lhs, rhs, .. }
        | CanonOp::Sub { lhs, rhs, .. }
        | CanonOp::Mul { lhs, rhs, .. }
        | CanonOp::SDivTrap { lhs, rhs }
        | CanonOp::SRemTrap { lhs, rhs }
        | CanonOp::BitAnd { lhs, rhs }
        | CanonOp::BitOr { lhs, rhs }
        | CanonOp::BitXor { lhs, rhs }
        | CanonOp::ShlWrap { lhs, rhs }
        | CanonOp::AShrWrap { lhs, rhs }
        | CanonOp::FAdd { lhs, rhs, .. }
        | CanonOp::FSub { lhs, rhs, .. }
        | CanonOp::FMul { lhs, rhs, .. }
        | CanonOp::FDiv { lhs, rhs, .. }
        | CanonOp::FMin { lhs, rhs, .. }
        | CanonOp::FMax { lhs, rhs, .. }
        | CanonOp::ICmp { lhs, rhs, .. }
        | CanonOp::FCmp { lhs, rhs, .. } => {
            out.push(*lhs);
            out.push(*rhs);
        }
        CanonOp::Fma { a, b, c, .. } => {
            out.push(*a);
            out.push(*b);
            out.push(*c);
        }
        CanonOp::CanonNan { src }
        | CanonOp::FSqrt { src }
        | CanonOp::FNeg { src }
        | CanonOp::Sitofp { src }
        | CanonOp::Fptosi { src }
        | CanonOp::FpExt { src }
        | CanonOp::FpTrunc { src }
        | CanonOp::BitcastToI64 { src }
        | CanonOp::BitcastFromI64 { src } => out.push(*src),
        CanonOp::Load { ptr } | CanonOp::PtrToInt { ptr } | CanonOp::AtomicLoad { ptr, .. } => out.push(*ptr),
        CanonOp::IntToPtr { val } => out.push(*val),
        CanonOp::Store { ptr, val } | CanonOp::AtomicStore { ptr, val, .. } => {
            out.push(*ptr);
            out.push(*val);
        }
        CanonOp::FieldAddr { base, .. } => out.push(*base),
        CanonOp::ArenaDrop { arena } => out.push(*arena),
        CanonOp::ArenaInsert { arena, elem_ptr } => {
            out.push(*arena);
            out.push(*elem_ptr);
        }
        CanonOp::ArenaRemove { arena, handle, out_ptr } => {
            out.push(*arena);
            out.push(*handle);
            out.push(*out_ptr);
        }
        CanonOp::ArenaContains { arena, handle }
        | CanonOp::ArenaGetChecked { arena, handle }
        | CanonOp::ArenaPin { arena, handle } => {
            out.push(*arena);
            out.push(*handle);
        }
        CanonOp::ArenaGetPinned { arena, pinned } => {
            out.push(*arena);
            out.push(*pinned);
        }
        CanonOp::Call { args, .. } => out.extend(args.iter().copied()),
        CanonOp::CondBr { cond, .. } => out.push(*cond),
        CanonOp::Phi { incoming } => out.extend(incoming.iter().map(|&(_, v)| v)),
        CanonOp::Ret { val: Some(v) } => out.push(*v),
        CanonOp::DbgDeclare { val, .. } => out.push(*val),
        _ => {}
    }
}
