//! Prove unit-stride slice accesses on canonical SSA, before LLVM lowering.
use arvel_abi::canon_ir::{CanonBlock, CanonInst, SliceOp, ValId, slice_intrinsic};
use arvel_abi::{ArithMode, CanonFn, CanonOp::*, CmpPred};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Plan {
    pub reads: HashSet<ValId>,
    pub increments: HashSet<ValId>,
    pub reduction: Option<Reduction>,
}

pub(super) enum Reduction {
    SignedSum(ValId, ValId),
    Mixed { x: ValId, y: ValId, n: ValId, idx: ValId },
    Ordered { x: ValId, n: ValId, idx: ValId, start: ValId },
    Bits(ValId, ValId, ValId),
    Prefix(ValId, ValId, ValId),
    Dot {
        x: ValId,
        y: ValId,
        n: ValId,
        idx: ValId,
        start: ValId,
    },
}

fn ops(b: &CanonBlock) -> Vec<&CanonInst> {
    b.insts
        .iter()
        .filter(|i| !matches!(i.op, ConstI64(_) | DbgDeclare { .. }))
        .collect()
}

fn constant(b: &CanonBlock, id: ValId, value: i64) -> bool {
    b.insts
        .iter()
        .any(|i| i.id == id && matches!(i.op, ConstI64(x) if x == value))
}

fn recurrence(phi: &CanonInst, entry: &CanonBlock, latch: &CanonBlock) -> Option<ValId> {
    let Phi { incoming } = &phi.op else {
        return None;
    };
    if incoming.len() != 2
        || !incoming
            .iter()
            .any(|&(b, v)| b == entry.id && constant(entry, v, 0))
    {
        return None;
    }
    incoming
        .iter()
        .find(|&&(b, _)| b == latch.id)
        .map(|&(_, v)| v)
}

fn call<'a>(i: &'a CanonInst, name: &str) -> Option<&'a [ValId]> {
    match &i.op {
        Call { callee, args } if callee == name => Some(args),
        _ => None,
    }
}

fn read(i: &CanonInst, entry: &CanonBlock, idx: ValId, n: ValId) -> Option<ValId> {
    let Call { callee, args } = &i.op else {
        return None;
    };
    if slice_intrinsic(callee)?.0 != SliceOp::Get || args[1] != idx {
        return None;
    }
    entry.insts.iter().find(|v| v.id == args[0] && matches!(&v.op,
        Call { callee, args } if matches!(slice_intrinsic(callee), Some((SliceOp::Borrow, _))) && args[1] == n
    )).map(|v| v.id)
}

fn returns(b: &CanonBlock, v: ValId) -> bool {
    matches!(ops(b).as_slice(), [i] if matches!(i.op, Ret { val: Some(x) } if x == v))
}

// Track the unique true edge of each single-block loop independently.
// The body still runs all original effects, in order. Only the exact index
// used by the guard can use a direct load from a span of that length.
pub(super) fn analyze(f: &CanonFn) -> Plan {
    let mut plan = Plan::default();
    if !f.blocks.iter().flat_map(|b| &b.insts).any(|i|
        matches!(&i.op, Call { callee, .. } if matches!(slice_intrinsic(callee), Some((SliceOp::Get, _))))) {
        return plan;
    }
    let mut preds = HashMap::<u32, usize>::new();
    let mut defs = HashMap::new();
    let mut blocks = HashMap::new();
    for b in &f.blocks {
        blocks.insert(b.id, b);
        for i in &b.insts {
            defs.insert(i.id, &i.op);
            match i.op {
                Br { target } => *preds.entry(target).or_default() += 1,
                CondBr {
                    then_blk, else_blk, ..
                } => {
                    *preds.entry(then_blk).or_default() += 1;
                    *preds.entry(else_blk).or_default() += 1;
                }
                _ => {}
            }
        }
    }
    for header in &f.blocks {
        let Some(CondBr { cond, then_blk, .. }) = header.insts.last().map(|i| &i.op) else {
            continue;
        };
        let Some(body) = blocks.get(then_blk) else {
            continue;
        };
        if preds.get(then_blk) != Some(&1)
            || preds.get(&header.id) != Some(&2)
            || !matches!(body.insts.last().map(|i| &i.op), Some(Br { target }) if *target == header.id)
        {
            continue;
        }
        let Some(ICmp {
            pred: CmpPred::Slt,
            lhs: idx,
            rhs: n,
        }) = defs.get(cond)
        else {
            continue;
        };
        let Some(phi) = header.insts.iter().find(|i| i.id == *idx) else {
            continue;
        };
        let Phi { incoming } = &phi.op else { continue };
        let Some(&(pre, _)) = incoming.iter().find(|&&(b, _)| b != body.id) else {
            continue;
        };
        let Some(entry) = blocks.get(&pre) else {
            continue;
        };
        let Some(next) = recurrence(phi, entry, body) else {
            continue;
        };
        // i starts at zero. On the true edge i < n <= i64::MAX, so i+1
        // cannot overflow, even when the increment uses checked addition.
        if !body.insts.iter().any(|i| {
            i.id == next
                && matches!(i.op, Add { lhs, rhs, .. } if lhs == *idx && constant(body, rhs, 1))
        }) {
            continue;
        }
        for i in &body.insts {
            let Call { callee, args } = &i.op else {
                continue;
            };
            if !matches!(slice_intrinsic(callee), Some((SliceOp::Get, _))) || args[1] != *idx {
                continue;
            }
            let Some(Call {
                callee: borrow,
                args: span,
            }) = defs.get(&args[0])
            else {
                continue;
            };
            if !matches!(slice_intrinsic(borrow), Some((SliceOp::Borrow, _))) {
                continue;
            }
            if span[1] == *n
                || matches!(defs.get(n), Some(Call { callee, args: len })
                if matches!(slice_intrinsic(callee), Some((SliceOp::Len, _))) && len[0] == args[0])
            {
                plan.reads.insert(i.id);
                plan.increments.insert(next);
            }
        }
    }
    plan.reduction = reduction(f);
    plan
}

// Replacing iterations requires a stronger proof than removing bounds
// checks. Match all edges and reject any extra operation with effects.
pub(super) fn reduction(f: &CanonFn) -> Option<Reduction> {
    let [entry, header, body, exit, rest @ ..] = f.blocks.as_slice() else {
        return None;
    };
    if !matches!(entry.insts.last()?.op, Br { target } if target == header.id) {
        return None;
    }
    let h = ops(header);
    let [phis @ .., cmp, branch] = h.as_slice() else {
        return None;
    };
    let ICmp {
        pred: CmpPred::Slt,
        lhs: idx,
        rhs: n,
    } = cmp.op
    else {
        return None;
    };
    if !matches!(branch.op, CondBr { cond, then_blk, else_blk }
        if cond == cmp.id && then_blk == body.id && else_blk == exit.id)
        || !phis.iter().all(|i| matches!(i.op, Phi { .. }))
    {
        return None;
    }
    let index = phis.iter().find(|v| v.id == idx)?;
    let latch = match rest {
        [] => body,
        [_, _, back] => back,
        _ => return None,
    };
    let next = recurrence(index, entry, latch)?;
    let back = ops(latch);
    let [_, .., jump] = back.as_slice() else {
        return None;
    };
    if !matches!(jump.op, Br { target } if target == header.id) {
        return None;
    }
    let step = back.iter().find(|i| i.id == next)?;
    if !matches!(step.op, Add { lhs, rhs, .. } if lhs == idx && constant(latch, rhs, 1)) {
        return None;
    }
    let work = ops(body);
    if rest.is_empty() {
        // The only exit must leave the function, so it cannot re-enter
        // the body with an unchecked index.
        if !matches!(exit.insts.last()?.op, Ret { .. }) {
            return None;
        }
        if let [a, b, pair, add, inc, _] = work.as_slice()
            && phis.len() == 2 && inc.id == next
            && let Some(sum) = phis.iter().find(|v| v.id != idx)
            && recurrence(sum, entry, latch) == Some(add.id)
            && call(a, "rt_i32_get").is_some() && call(b, "rt_i64_get").is_some()
            && let Some(x) = read(a, entry, idx, n)
            && let Some(y) = read(b, entry, idx, n)
            && matches!(pair.op, Add {mode: ArithMode::Wrap, lhs, rhs} if lhs == a.id && rhs == b.id)
            && matches!(add.op, Add {mode: ArithMode::Wrap, lhs, rhs} if lhs == sum.id && rhs == pair.id)
        {
            return Some(Reduction::Mixed { x, y, n, idx });
        }
        if let [a, add, inc, _] = work.as_slice()
            && phis.len() == 2 && inc.id == next
            && let Some(sum) = phis.iter().find(|v| v.id != idx)
            && let Phi { incoming } = &sum.op
            && incoming.len() == 2
            && let Some(&(_, start)) = incoming.iter().find(|&&(block, _)| block == entry.id)
            && incoming.contains(&(body.id, add.id))
            && call(a, "rt_f32_get").is_some()
            && let Some(x) = read(a, entry, idx, n)
            && matches!(add.op, FAdd {lhs, rhs, ..} if lhs == sum.id && rhs == a.id)
        {
            return Some(Reduction::Ordered { x, n, idx, start });
        }
        if let [get, count, add, inc, _] = work.as_slice()
            && phis.len() == 2
            && inc.id == next
            && let Some(sum) = phis.iter().find(|v| v.id != idx)
            && recurrence(sum, entry, latch) == Some(add.id)
            && returns(exit, sum.id)
            && call(get, "rt_bytes_get").is_some()
            && let Some(src) = read(get, entry, idx, n)
            && call(count, "rt_popcount64") == Some(&[get.id][..])
            && matches!(add.op, Add { mode: ArithMode::Wrap, lhs, rhs } if lhs == sum.id && rhs == count.id)
        {
            return Some(Reduction::Bits(src, n, idx));
        }
        if let [a, b, mul, add, inc, _] = work.as_slice()
            && phis.len() == 2
            && inc.id == next
            && let Some(sum) = phis.iter().find(|v| v.id != idx)
            && let Phi { incoming } = &sum.op
            && incoming.len() == 2
            && let Some(&(_, start)) = incoming.iter().find(|&&(block, _)| block == entry.id)
            && incoming.contains(&(body.id, add.id))
            && call(a, "rt_f32_get").is_some()
            && call(b, "rt_f32_get").is_some()
            && let Some(x) = read(a, entry, idx, n)
            && let Some(y) = read(b, entry, idx, n)
            && matches!(mul.op, FMul {lhs, rhs, ..} if lhs == a.id && rhs == b.id)
            && matches!(add.op, FAdd {lhs, rhs, ..} if lhs == sum.id && rhs == mul.id)
        {
            return Some(Reduction::Dot {
                x,
                y,
                n,
                idx,
                start,
            });
        }
    } else {
        let [early, pass, _] = rest else { return None };
        let [a, b, test, br] = work.as_slice() else {
            return None;
        };
        if phis.len() != 1
            || back.len() != 2
            || !returns(exit, idx)
            || !returns(early, idx)
            || !matches!(ops(pass).as_slice(), [j] if matches!(j.op, Br {target} if target == latch.id))
            || !matches!(test.op, ICmp {pred: CmpPred::Ne, lhs, rhs} if lhs == a.id && rhs == b.id)
            || !matches!(br.op, CondBr {cond, then_blk, else_blk}
                if cond == test.id && then_blk == early.id && else_blk == pass.id)
        {
            return None;
        }
        call(a, "rt_bytes_get")?;
        call(b, "rt_bytes_get")?;
        return Some(Reduction::Prefix(
            read(a, entry, idx, n)?,
            read(b, entry, idx, n)?,
            n,
        ));
    }
    None
}

// A single borrowed i32 slice, two zero-based recurrences and no effects
// in the loop other than the read. Preserve the entry borrow validation.
pub(super) fn signed_sum(f: &CanonFn) -> Option<Reduction> {
    let [entry, header, body, exit] = f.blocks.as_slice() else { return None };
    let h = ops(header);
    let work = ops(body);
    let [a, b, len, cmp, branch] = h.as_slice() else { return None };
    let [get, add, step, jump] = work.as_slice() else { return None };
    let ICmp { pred: CmpPred::Slt, lhs: idx, rhs } = cmp.op else { return None };
    let (index, sum) = if a.id == idx { (a,b) } else { (b,a) };
    let [src] = call(len, "rt_i32_len")? else { return None };
    let borrow = entry.insts.iter().find(|i| i.id == *src)?;
    let [_, n] = call(borrow, "rt_borrow_i32")? else { return None };
    if index.id == idx && rhs == len.id
        && matches!(entry.insts.last()?.op, Br { target } if target == header.id)
        && matches!(branch.op, CondBr { cond, then_blk, else_blk }
            if cond == cmp.id && then_blk == body.id && else_blk == exit.id)
        && matches!(jump.op, Br { target } if target == header.id)
        && recurrence(index, entry, body) == Some(step.id)
        && recurrence(sum, entry, body) == Some(add.id)
        && call(get, "rt_i32_get")? == [*src, idx]
        && matches!(add.op, Add { mode: ArithMode::Wrap, lhs, rhs } if lhs == sum.id && rhs == get.id)
        && matches!(step.op, Add { lhs, rhs, .. } if lhs == idx && constant(body, rhs, 1))
        && returns(exit, sum.id)
    {
        return Some(Reduction::SignedSum(*src, *n));
    }
    None
}
