//! Single-Pass Minimal Pruned SSA Construction (Braun et al., CC 2013).
//!
//! Directly lowers typed AST bodies into `AirBody` without a CFG dominance-frontier pass:
//! - `write_variable` / `read_variable` / `read_variable_recursive`
//! - Incomplete phi tracking for unsealed loop headers (`seal_block`)
//! - Trivial phi elimination (`try_remove_trivial_phi`)
//! - On-the-fly constant folding
//! - Zero `undef`: missing/unreachable definitions emit `AirOp::UnreachableTrap` (`INV-10`)

use crate::air::{AirBody, AirDebugLocal, AirOp, BlockId, LowerTypeEnv, air_flags};
use arvel_base::{AirInstId as InstId, NodeId, prim};
use arvel_syntax::{Ast, NodeTag, TokenTag};
use rustc_hash::FxHashMap;

pub type VarId = u32;

/// Compute 1-based line number from byte offset (only called for debug local/fn metadata).
fn line_of_offset(src: &str, byte_off: u32) -> u32 {
    let end = (byte_off as usize).min(src.len());
    let mut line = 1u32;
    for &b in &src.as_bytes()[..end] {
        if b == b'\n' {
            line += 1;
        }
    }
    line
}

fn unescape_string_lit(raw: &str) -> Vec<u8> {
    let inner = raw
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(raw);
    let bytes = inner.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'\\' => out.push(b'\\'),
                b'"' => out.push(b'"'),
                b'0' => out.push(0),
                other => out.push(other),
            }
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    out
}

pub struct BraunBuilder {
    pub body: AirBody,
    pub cur_block: BlockId,
    /// `current_def[var][block] = InstId`
    current_def: FxHashMap<(VarId, BlockId), InstId>,
    /// `incomplete_phis[block] = Vec<(var, phi_inst)>`
    incomplete_phis: FxHashMap<BlockId, Vec<(VarId, InstId)>>,
    /// `phi_operands[phi_inst] = Vec<(pred_block, val_inst)>`
    pub phi_operands: FxHashMap<InstId, Vec<(BlockId, InstId)>>,
    /// Replacement forwarding map when a trivial phi is eliminated.
    replaced_by: FxHashMap<InstId, InstId>,
    /// Named local variable table
    var_names: FxHashMap<String, VarId>,
    next_var: VarId,
    /// Loop context stack for `break` / `continue`: `(header_block, exit_block)`
    loop_stack: Vec<(BlockId, BlockId)>,
    /// Variable -> known struct type name (for `p.field` offset lookup)
    var_struct_ty: FxHashMap<VarId, String>,
    /// Instruction -> known struct type name
    inst_struct_ty: FxHashMap<InstId, String>,
    /// Hidden `sret` destination pointer + byte size if current fn returns a multi-word aggregate
    sret_slot: Option<(InstId, u64)>,
}

impl BraunBuilder {
    pub fn new(fn_name: impl Into<String>) -> Self {
        Self {
            body: AirBody::new(fn_name),
            cur_block: BlockId::ENTRY,
            current_def: FxHashMap::default(),
            incomplete_phis: FxHashMap::default(),
            phi_operands: FxHashMap::default(),
            replaced_by: FxHashMap::default(),
            var_names: FxHashMap::default(),
            next_var: 0,
            loop_stack: Vec::new(),
            var_struct_ty: FxHashMap::default(),
            inst_struct_ty: FxHashMap::default(),
            sret_slot: None,
        }
    }

    pub fn intern_var(&mut self, name: &str) -> VarId {
        if let Some(&v) = self.var_names.get(name) {
            return v;
        }
        let v = self.next_var;
        self.next_var += 1;
        self.var_names.insert(name.to_owned(), v);
        v
    }

    #[inline]
    pub fn resolve(&self, mut id: InstId) -> InstId {
        while let Some(&rep) = self.replaced_by.get(&id) {
            if rep == id {
                break;
            }
            id = rep;
        }
        id
    }

    pub fn write_variable(&mut self, var: VarId, block: BlockId, val: InstId) {
        let val = self.resolve(val);
        self.current_def.insert((var, block), val);
    }

    pub fn read_variable(&mut self, var: VarId, block: BlockId) -> InstId {
        if let Some(&val) = self.current_def.get(&(var, block)) {
            return self.resolve(val);
        }
        self.read_variable_recursive(var, block)
    }

    fn read_variable_recursive(&mut self, var: VarId, block: BlockId) -> InstId {
        let val = if !self.body.cfg_blocks[block.index()].sealed {
            // Incomplete CFG (e.g., loop header): insert placeholder Phi
            let phi = self
                .body
                .push_inst(AirOp::Phi, 0, prim::I64, 0, 0, block);
            self.phi_operands.insert(phi, Vec::new());
            self.incomplete_phis.entry(block).or_default().push((var, phi));
            phi
        } else {
            let preds = self.body.cfg_blocks[block.index()].preds.clone();
            if preds.is_empty() {
                // Zero `undef` in ARVEL: reading an undefined var in a root block emits `UnreachableTrap`
                self.body
                    .push_inst(AirOp::UnreachableTrap, 0, prim::I64, 0, 0, block)
            } else if preds.len() == 1 {
                // Optimize common case: single predecessor needs no Phi
                self.read_variable(var, preds[0])
            } else {
                // Break potential cycles with operandless Phi first
                let phi = self
                    .body
                    .push_inst(AirOp::Phi, 0, prim::I64, 0, 0, block);
                self.phi_operands.insert(phi, Vec::new());
                self.write_variable(var, block, phi);
                self.add_phi_operands(var, phi, block)
            }
        };
        self.write_variable(var, block, val);
        val
    }

    fn add_phi_operands(&mut self, var: VarId, phi: InstId, block: BlockId) -> InstId {
        let preds = self.body.cfg_blocks[block.index()].preds.clone();
        let mut ops = Vec::with_capacity(preds.len());
        for pred in preds {
            let v = self.read_variable(var, pred);
            ops.push((pred, v));
        }
        // Store operands in `extra_u32` as pairs `[pred_block, inst_id, ...]`
        let start = self.body.extra_u32.len() as u32;
        for &(pb, vi) in &ops {
            self.body.extra_u32.push(pb.0 as u32);
            self.body.extra_u32.push(vi.0);
        }
        self.body.lhs[phi.index()] = start;
        self.body.rhs[phi.index()] = ops.len() as u32;
        if let Some(&(_, first_v)) = ops.first() {
            let fv = self.resolve(first_v);
            if self.body.types[fv.index()] == prim::BOOL {
                self.body.types[phi.index()] = prim::BOOL;
            }
        }
        self.phi_operands.insert(phi, ops);
        self.try_remove_trivial_phi(phi)
    }

    pub fn try_remove_trivial_phi(&mut self, phi: InstId) -> InstId {
        let mut same: Option<InstId> = None;
        let ops = self
            .phi_operands
            .get(&phi)
            .cloned()
            .unwrap_or_default();
        for &(_, raw_op) in &ops {
            let op = self.resolve(raw_op);
            if op == phi || same == Some(op) {
                continue; // Unique value or self-reference
            }
            if same.is_some() {
                return phi; // Phi merges at least two distinct values -> non-trivial
            }
            same = Some(op);
        }

        let replacement = same.unwrap_or_else(|| {
            // Unreachable phi -> deterministic trap (NEVER `undef`)
            let blk = self.body.blocks[phi.index()];
            self.body
                .push_inst(AirOp::UnreachableTrap, 0, prim::I64, 0, 0, blk)
        });

        // Mark phi as Nop and forward all uses to `replacement`
        self.body.ops[phi.index()] = AirOp::Nop;
        self.replaced_by.insert(phi, replacement);

        // Rewrite cached `current_def` entries pointing to `phi`
        for v in self.current_def.values_mut() {
            if *v == phi {
                *v = replacement;
            }
        }

        // Recursively check any dependent phis that used `phi`
        let dependent_phis: Vec<InstId> = self
            .phi_operands
            .iter()
            .filter(|&(&p, list)| {
                p != phi
                    && self.body.ops[p.index()] == AirOp::Phi
                    && list.iter().any(|&(_, u)| self.resolve(u) == replacement || u == phi)
            })
            .map(|(&p, _)| p)
            .collect();

        for dp in dependent_phis {
            if let Some(list) = self.phi_operands.get_mut(&dp) {
                for (_, u) in list.iter_mut() {
                    if *u == phi {
                        *u = replacement;
                    }
                }
            }
            let _ = self.try_remove_trivial_phi(dp);
        }

        replacement
    }

    pub fn seal_block(&mut self, block: BlockId) {
        if self.body.cfg_blocks[block.index()].sealed {
            return;
        }
        if let Some(list) = self.incomplete_phis.remove(&block) {
            for (var, phi) in list {
                let _ = self.add_phi_operands(var, phi, block);
            }
        }
        self.body.cfg_blocks[block.index()].sealed = true;
    }

    /// Emit binary op with on-the-fly constant folding (respecting explicit trap/wrap semantics).
    pub fn emit_binop(&mut self, op: AirOp, flags: u8, lhs: InstId, rhs: InstId) -> InstId {
        let lhs = self.resolve(lhs);
        let rhs = self.resolve(rhs);
        let blk = self.cur_block;

        // On-the-fly constant folding for integer constants!
        if self.body.ops[lhs.index()] == AirOp::ConstInt
            && self.body.ops[rhs.index()] == AirOp::ConstInt
        {
            let a = self.body.int_consts[self.body.lhs[lhs.index()] as usize];
            let b = self.body.int_consts[self.body.lhs[rhs.index()] as usize];
            let folded_int: Option<i64> = match (op, flags) {
                (AirOp::Add, air_flags::ARITH_WRAP) => Some(a.wrapping_add(b)),
                (AirOp::Add, air_flags::ARITH_SAT) => Some(a.saturating_add(b)),
                (AirOp::Add, _) => a.checked_add(b),
                (AirOp::Sub, air_flags::ARITH_WRAP) => Some(a.wrapping_sub(b)),
                (AirOp::Sub, air_flags::ARITH_SAT) => Some(a.saturating_sub(b)),
                (AirOp::Sub, _) => a.checked_sub(b),
                (AirOp::Mul, air_flags::ARITH_WRAP) => Some(a.wrapping_mul(b)),
                (AirOp::Mul, air_flags::ARITH_SAT) => Some(a.saturating_mul(b)),
                (AirOp::Mul, _) => a.checked_mul(b),
                (AirOp::Div, _) if b != 0 => a.checked_div(b),
                (AirOp::Rem, _) if b != 0 => a.checked_rem(b),
                (AirOp::BitAnd, _) => Some(a & b),
                (AirOp::BitOr, _) => Some(a | b),
                (AirOp::BitXor, _) => Some(a ^ b),
                _ => None,
            };
            if let Some(res) = folded_int {
                return self.body.push_int_const(res, self.body.types[lhs.index()], blk);
            }
            let folded_bool: Option<bool> = match op {
                AirOp::CmpEq => Some(a == b),
                AirOp::CmpNe => Some(a != b),
                AirOp::CmpLt => Some(a < b),
                AirOp::CmpLe => Some(a <= b),
                AirOp::CmpGt => Some(a > b),
                AirOp::CmpGe => Some(a >= b),
                _ => None,
            };
            if let Some(res) = folded_bool {
                return self.body.push_bool_const(res, blk);
            }
        }

        let ty = match op {
            AirOp::CmpEq
            | AirOp::CmpNe
            | AirOp::CmpLt
            | AirOp::CmpLe
            | AirOp::CmpGt
            | AirOp::CmpGe => prim::BOOL,
            _ => self.body.types[lhs.index()],
        };
        self.body.push_inst(op, flags, ty, lhs.0, rhs.0, blk)
    }

    pub fn emit_br(&mut self, target: BlockId) {
        if self.body.cfg_blocks[self.cur_block.index()].terminated {
            return;
        }
        self.body
            .push_inst(AirOp::Br, 0, prim::UNIT, target.0 as u32, 0, self.cur_block);
        self.body.cfg_blocks[self.cur_block.index()].terminated = true;
        self.body.add_pred(target, self.cur_block);
    }

    pub fn emit_cond_br(&mut self, cond: InstId, then_blk: BlockId, else_blk: BlockId) {
        if self.body.cfg_blocks[self.cur_block.index()].terminated {
            return;
        }
        let cond = self.resolve(cond);
        let packed_targets = ((else_blk.0 as u32) << 16) | (then_blk.0 as u32);
        self.body.push_inst(
            AirOp::CondBr,
            0,
            prim::UNIT,
            cond.0,
            packed_targets,
            self.cur_block,
        );
        self.body.cfg_blocks[self.cur_block.index()].terminated = true;
        self.body.add_pred(then_blk, self.cur_block);
        self.body.add_pred(else_blk, self.cur_block);
    }

    /// Rewrite all instruction operands through `replaced_by` after all blocks are sealed.
    pub fn finalize_replacements(&mut self) {
        if self.replaced_by.is_empty() {
            return;
        }
        for i in 0..self.body.inst_count() {
            match self.body.ops[i] {
                AirOp::Add
                | AirOp::Sub
                | AirOp::Mul
                | AirOp::Div
                | AirOp::Rem
                | AirOp::BitAnd
                | AirOp::BitOr
                | AirOp::BitXor
                | AirOp::Shl
                | AirOp::Shr
                | AirOp::CmpEq
                | AirOp::CmpNe
                | AirOp::CmpLt
                | AirOp::CmpLe
                | AirOp::CmpGt
                | AirOp::CmpGe
                | AirOp::Store => {
                    self.body.lhs[i] = self.resolve(InstId::new(self.body.lhs[i])).0;
                    self.body.rhs[i] = self.resolve(InstId::new(self.body.rhs[i])).0;
                }
                AirOp::CondBr
                | AirOp::Ret
                | AirOp::Load
                | AirOp::FieldPtr
                | AirOp::PtrToInt
                | AirOp::IntToPtr => {
                    self.body.lhs[i] = self.resolve(InstId::new(self.body.lhs[i])).0;
                }
                AirOp::Phi => {
                    let start = self.body.lhs[i] as usize;
                    let count = self.body.rhs[i] as usize;
                    for k in 0..count {
                        let vi = InstId::new(self.body.extra_u32[start + k * 2 + 1]);
                        self.body.extra_u32[start + k * 2 + 1] = self.resolve(vi).0;
                    }
                }
                AirOp::Call => {
                    let start = self.body.lhs[i] as usize;
                    let argc = self.body.rhs[i] as usize;
                    for k in 0..argc {
                        let ai = InstId::new(self.body.extra_u32[start + 1 + k]);
                        self.body.extra_u32[start + 1 + k] = self.resolve(ai).0;
                    }
                }
                _ => {}
            }
        }
        for idx in 0..self.body.debug_locals.len() {
            let v = InstId::new(self.body.debug_locals[idx].val_inst);
            self.body.debug_locals[idx].val_inst = self.resolve(v).0;
        }
    }

    pub fn emit_ret(&mut self, val: InstId) {
        if self.body.cfg_blocks[self.cur_block.index()].terminated {
            return;
        }
        let val = self.resolve(val);
        let ret_val = if let Some((sret_i64, sz)) = self.sret_slot {
            // Copy returned aggregate words into caller-allocated `sret` slot and return `sret`
            let src_ptr = self
                .body
                .push_inst(AirOp::IntToPtr, 0, prim::I64, val.0, 0, self.cur_block);
            let dst_ptr = self
                .body
                .push_inst(AirOp::IntToPtr, 0, prim::I64, sret_i64.0, 0, self.cur_block);
            let words = (sz / 8).max(1);
            for w in 0..words {
                let off = (w * 8) as u32;
                let sp = self
                    .body
                    .push_inst(AirOp::FieldPtr, 0, prim::I64, src_ptr.0, off, self.cur_block);
                let dp = self
                    .body
                    .push_inst(AirOp::FieldPtr, 0, prim::I64, dst_ptr.0, off, self.cur_block);
                let word = self
                    .body
                    .push_inst(AirOp::Load, 0, prim::I64, sp.0, 0, self.cur_block);
                self.body
                    .push_inst(AirOp::Store, 0, prim::UNIT, dp.0, word.0, self.cur_block);
            }
            sret_i64
        } else {
            val
        };
        let ty = self.body.types[ret_val.index()];
        self.body
            .push_inst(AirOp::Ret, 0, ty, ret_val.0, 0, self.cur_block);
        self.body.cfg_blocks[self.cur_block.index()].terminated = true;
    }
}

/// Lower a parsed ARVEL `FnDecl` (sig + body block) directly into a Braun SSA `AirBody`.
pub fn lower_fn_body_to_air(
    ast: &Ast,
    src: &str,
    fn_name: &str,
    sig_node: NodeId,
    body_node: NodeId,
) -> AirBody {
    let env = LowerTypeEnv::with_builtins();
    lower_fn_body_to_air_with_env(ast, src, fn_name, sig_node, body_node, &env)
}

/// Lower a parsed ARVEL `FnDecl` with full struct/enum/const/`sret` type environment (`V3-BATCH-2` Step 0).
pub fn lower_fn_body_to_air_with_env(
    ast: &Ast,
    src: &str,
    fn_name: &str,
    sig_node: NodeId,
    body_node: NodeId,
    env: &LowerTypeEnv,
) -> AirBody {
    let mut b = BraunBuilder::new(fn_name);
    if sig_node.is_valid() {
        let tok_off = ast.tokens.starts[ast.main_tokens[sig_node.index()].index()];
        b.body.debug_fn_line = line_of_offset(src, tok_off);
    }

    // If function returns a multi-word struct/enum, reserve param 0 for caller-allocated `sret` slot.
    let mut param_offset = 0u32;
    if let Some(&sret_sz) = env.sret_fns.get(fn_name) {
        let sret_inst = b
            .body
            .push_inst(AirOp::Param, 0, prim::I64, 0, 0, BlockId::ENTRY);
        b.sret_slot = Some((sret_inst, sret_sz));
        param_offset = 1;
    }

    // Bind parameters at ENTRY block
    if sig_node.is_valid() {
        let sms = ast.lhs[sig_node.index()] as usize;
        let ps = ast.extra_data[sms + 3];
        let pl = ast.extra_data[sms + 4];
        for (pidx, &praw) in ast.extra_slice(ps, pl).iter().enumerate() {
            let pn = NodeId::new(praw);
            let pname = ast.token_slice(src, ast.main_tokens[pn.index()]);
            let pline = line_of_offset(src, ast.tokens.starts[ast.main_tokens[pn.index()].index()]);
            let var = b.intern_var(pname);
            let pinst = b.body.push_inst(
                AirOp::Param,
                0,
                prim::I64,
                pidx as u32 + param_offset,
                0,
                BlockId::ENTRY,
            );
            b.write_variable(var, BlockId::ENTRY, pinst);
            // Record struct type annotation on parameter if present
            let pty_n = NodeId::new(ast.rhs[pn.index()]);
            if pty_n.is_valid() && ast.tags[pty_n.index()] == NodeTag::TypePath {
                let tname = ast.token_slice(src, ast.main_tokens[pty_n.index()]);
                if env.structs.contains_key(tname) {
                    b.var_struct_ty.insert(var, tname.to_owned());
                    b.inst_struct_ty.insert(pinst, tname.to_owned());
                }
            }
            b.body.debug_locals.push(AirDebugLocal {
                name: pname.to_owned(),
                line: pline,
                param_idx: (pidx as u32) + 1 + param_offset,
                val_inst: pinst.0,
            });
        }
    }

    if body_node.is_valid() {
        let last = lower_block(&mut b, ast, src, body_node, env);
        if !b.body.cfg_blocks[b.cur_block.index()].terminated {
            b.emit_ret(last);
        }
    }
    // Guarantee every CFG block (e.g. post-break/post-return merge blocks) has a deterministic terminator (zero undef)
    let nblocks = b.body.cfg_blocks.len();
    for bi in 0..nblocks {
        if !b.body.cfg_blocks[bi].terminated {
            b.body.push_inst(
                AirOp::UnreachableTrap,
                0,
                prim::UNIT,
                0,
                0,
                BlockId(bi as u16),
            );
            b.body.cfg_blocks[bi].terminated = true;
        }
    }
    b.finalize_replacements();
    b.body
}

fn lower_block(
    b: &mut BraunBuilder,
    ast: &Ast,
    src: &str,
    block: NodeId,
    env: &LowerTypeEnv,
) -> InstId {
    let items: Vec<u32> = ast
        .extra_slice(ast.lhs[block.index()], ast.rhs[block.index()])
        .to_vec();
    let mut last = b.body.push_int_const(0, prim::UNIT, b.cur_block);
    for raw in items {
        if b.body.cfg_blocks[b.cur_block.index()].terminated {
            break;
        }
        last = lower_stmt(b, ast, src, NodeId::new(raw), env);
    }
    last
}

fn resolve_struct_type_for_expr(
    b: &BraunBuilder,
    ast: &Ast,
    src: &str,
    expr: NodeId,
    val_inst: InstId,
) -> Option<String> {
    if let Some(s) = b.inst_struct_ty.get(&val_inst) {
        return Some(s.clone());
    }
    if expr.is_valid() && ast.tags[expr.index()] == NodeTag::IdentExpr {
        let name = ast.token_slice(src, ast.main_tokens[expr.index()]);
        if let Some(&var) = b.var_names.get(name)
            && let Some(s) = b.var_struct_ty.get(&var)
        {
            return Some(s.clone());
        }
    }
    None
}

fn lower_stmt(
    b: &mut BraunBuilder,
    ast: &Ast,
    src: &str,
    stmt: NodeId,
    env: &LowerTypeEnv,
) -> InstId {
    let idx = stmt.index();
    match ast.tags[idx] {
        NodeTag::LocalDeclStmt => {
            let ms = ast.lhs[idx] as usize;
            let pat = NodeId::new(ast.extra_data[ms + 1]);
            let ty_node = NodeId::new(ast.extra_data[ms + 2]);
            let init = NodeId::new(ast.extra_data[ms + 3]);
            let val = lower_expr(b, ast, src, init, env);
            if ast.tags[pat.index()] == NodeTag::PatIdent {
                let name = ast.token_slice(src, ast.main_tokens[pat.index()]);
                let line = line_of_offset(src, ast.tokens.starts[ast.main_tokens[pat.index()].index()]);
                let var = b.intern_var(name);
                b.write_variable(var, b.cur_block, val);
                // Track struct type from explicit annotation or initializer expression
                if ty_node.is_valid() && ast.tags[ty_node.index()] == NodeTag::TypePath {
                    let tname = ast.token_slice(src, ast.main_tokens[ty_node.index()]);
                    if env.structs.contains_key(tname) {
                        b.var_struct_ty.insert(var, tname.to_owned());
                    }
                } else if let Some(st) = b.inst_struct_ty.get(&val).cloned() {
                    b.var_struct_ty.insert(var, st);
                }
                if !b.body.debug_locals.iter().any(|d| d.name == name) {
                    b.body.debug_locals.push(AirDebugLocal {
                        name: name.to_owned(),
                        line,
                        param_idx: 0,
                        val_inst: val.0,
                    });
                }
            }
            val
        }
        NodeTag::AssignStmt => {
            let lhs = NodeId::new(ast.lhs[idx]);
            let rhs = NodeId::new(ast.rhs[idx]);
            let rval = lower_expr(b, ast, src, rhs, env);
            let op_tok = ast.tokens.tags[ast.main_tokens[idx].index()];
            if ast.tags[lhs.index()] == NodeTag::IdentExpr {
                let name = ast.token_slice(src, ast.main_tokens[lhs.index()]);
                let var = b.intern_var(name);
                let final_val = match op_tok {
                    TokenTag::PlusEq => {
                        let old = b.read_variable(var, b.cur_block);
                        b.emit_binop(AirOp::Add, air_flags::ARITH_TRAP, old, rval)
                    }
                    TokenTag::MinusEq => {
                        let old = b.read_variable(var, b.cur_block);
                        b.emit_binop(AirOp::Sub, air_flags::ARITH_TRAP, old, rval)
                    }
                    TokenTag::StarEq => {
                        let old = b.read_variable(var, b.cur_block);
                        b.emit_binop(AirOp::Mul, air_flags::ARITH_TRAP, old, rval)
                    }
                    _ => rval,
                };
                b.write_variable(var, b.cur_block, final_val);
            } else if ast.tags[lhs.index()] == NodeTag::FieldExpr {
                // Native struct field store: `p.x = val;` / `p.x += val;`
                let base_node = NodeId::new(ast.lhs[lhs.index()]);
                let field_name = ast.token_slice(src, ast.main_tokens[lhs.index()]);
                let base_val = lower_expr(b, ast, src, base_node, env);
                let st_name = resolve_struct_type_for_expr(b, ast, src, base_node, base_val);
                let off = env.field_offset(st_name.as_deref(), field_name).unwrap_or(0) as u32;
                let base_ptr = b
                    .body
                    .push_inst(AirOp::IntToPtr, 0, prim::I64, base_val.0, 0, b.cur_block);
                let fp = b
                    .body
                    .push_inst(AirOp::FieldPtr, 0, prim::I64, base_ptr.0, off, b.cur_block);
                let final_val = match op_tok {
                    TokenTag::PlusEq => {
                        let old = b.body.push_inst(AirOp::Load, 0, prim::I64, fp.0, 0, b.cur_block);
                        b.emit_binop(AirOp::Add, air_flags::ARITH_TRAP, old, rval)
                    }
                    TokenTag::MinusEq => {
                        let old = b.body.push_inst(AirOp::Load, 0, prim::I64, fp.0, 0, b.cur_block);
                        b.emit_binop(AirOp::Sub, air_flags::ARITH_TRAP, old, rval)
                    }
                    TokenTag::StarEq => {
                        let old = b.body.push_inst(AirOp::Load, 0, prim::I64, fp.0, 0, b.cur_block);
                        b.emit_binop(AirOp::Mul, air_flags::ARITH_TRAP, old, rval)
                    }
                    _ => rval,
                };
                b.body
                    .push_inst(AirOp::Store, 0, prim::UNIT, fp.0, final_val.0, b.cur_block);
            }
            rval
        }
        NodeTag::ReturnStmt => {
            let val_node = NodeId::new(ast.lhs[idx]);
            let val = if val_node.is_valid() {
                lower_expr(b, ast, src, val_node, env)
            } else {
                b.body.push_int_const(0, prim::UNIT, b.cur_block)
            };
            b.emit_ret(val);
            val
        }
        NodeTag::WhileStmt => {
            let cond_node = NodeId::new(ast.lhs[idx]);
            let body_node = NodeId::new(ast.rhs[idx]);

            let header = b.body.new_block();
            let loop_body = b.body.new_block();
            let exit = b.body.new_block();

            b.emit_br(header);

            // Header is NOT sealed yet because back-edge from `loop_body` hasn't been emitted!
            b.cur_block = header;
            let cond = lower_expr(b, ast, src, cond_node, env);
            b.emit_cond_br(cond, loop_body, exit);

            b.seal_block(loop_body);
            b.cur_block = loop_body;
            b.loop_stack.push((header, exit));
            let _ = lower_block(b, ast, src, body_node, env);
            b.loop_stack.pop();
            b.emit_br(header);

            // Now all predecessors of `header` and `exit` are known -> seal both!
            b.seal_block(header);
            b.seal_block(exit);
            b.cur_block = exit;
            b.body.push_int_const(0, prim::UNIT, exit)
        }
        NodeTag::LoopStmt => {
            let body_node = NodeId::new(ast.lhs[idx]);
            let header = b.body.new_block();
            let exit = b.body.new_block();
            b.emit_br(header);
            b.cur_block = header;
            b.loop_stack.push((header, exit));
            let _ = lower_block(b, ast, src, body_node, env);
            b.loop_stack.pop();
            b.emit_br(header);
            b.seal_block(header);
            b.seal_block(exit);
            b.cur_block = exit;
            b.body.push_int_const(0, prim::UNIT, exit)
        }
        NodeTag::BreakStmt => {
            if let Some(&(_, exit)) = b.loop_stack.last() {
                b.emit_br(exit);
            }
            InstId::new(0)
        }
        NodeTag::ContinueStmt => {
            if let Some(&(header, _)) = b.loop_stack.last() {
                b.emit_br(header);
            }
            InstId::new(0)
        }
        NodeTag::BlockExprStmt | NodeTag::ExprStmt => {
            lower_expr(b, ast, src, NodeId::new(ast.lhs[idx]), env)
        }
        _ => b.body.push_int_const(0, prim::UNIT, b.cur_block),
    }
}

fn lower_enum_construct(b: &mut BraunBuilder, tag: i64, payloads: &[InstId], size_bytes: u64) -> InstId {
    let sz = size_bytes.max(((1 + payloads.len()) as u64) * 8) as u32;
    let slot = b.body.push_inst(AirOp::Alloca, 0, prim::I64, sz, 8, b.cur_block);
    let tag_c = b.body.push_int_const(tag, prim::I64, b.cur_block);
    let tag_p = b.body.push_inst(AirOp::FieldPtr, 0, prim::I64, slot.0, 0, b.cur_block);
    b.body.push_inst(AirOp::Store, 0, prim::UNIT, tag_p.0, tag_c.0, b.cur_block);
    for (k, &pv) in payloads.iter().enumerate() {
        let off = ((1 + k) * 8) as u32;
        let pp = b.body.push_inst(AirOp::FieldPtr, 0, prim::I64, slot.0, off, b.cur_block);
        b.body.push_inst(AirOp::Store, 0, prim::UNIT, pp.0, pv.0, b.cur_block);
    }
    b.body.push_inst(AirOp::PtrToInt, 0, prim::I64, slot.0, 0, b.cur_block)
}

fn extract_path_name(ast: &Ast, src: &str, node: NodeId) -> String {
    if !node.is_valid() {
        return String::new();
    }
    match ast.tags[node.index()] {
        NodeTag::IdentExpr => ast.token_slice(src, ast.main_tokens[node.index()]).to_owned(),
        NodeTag::PathSegExpr => {
            let parent = extract_path_name(ast, src, NodeId::new(ast.lhs[node.index()]));
            let seg = ast.token_slice(src, ast.main_tokens[node.index()]);
            if parent.is_empty() {
                seg.to_owned()
            } else {
                format!("{parent}::{seg}")
            }
        }
        _ => ast.token_slice(src, ast.main_tokens[node.index()]).to_owned(),
    }
}

fn lower_expr(
    b: &mut BraunBuilder,
    ast: &Ast,
    src: &str,
    expr: NodeId,
    env: &LowerTypeEnv,
) -> InstId {
    if !expr.is_valid() {
        return b.body.push_int_const(0, prim::UNIT, b.cur_block);
    }
    let idx = expr.index();
    match ast.tags[idx] {
        NodeTag::LitInt => {
            let txt = ast.token_slice(src, ast.main_tokens[idx]).replace('_', "");
            let v = if let Some(hex) = txt.strip_prefix("0x") {
                i64::from_str_radix(hex, 16).unwrap_or(0)
            } else {
                txt.parse::<i64>().unwrap_or(0)
            };
            b.body.push_int_const(v, prim::I64, b.cur_block)
        }
        NodeTag::LitFloat => {
            let txt = ast.token_slice(src, ast.main_tokens[idx]).replace('_', "");
            let v = txt.parse::<f64>().unwrap_or(0.0);
            b.body.push_float_const(v, prim::F64, b.cur_block)
        }
        NodeTag::LitBool => {
            let v = ast.token_slice(src, ast.main_tokens[idx]) == "true";
            b.body.push_bool_const(v, b.cur_block)
        }
        NodeTag::LitString => {
            let raw = ast.token_slice(src, ast.main_tokens[idx]);
            let bytes = unescape_string_lit(raw);
            b.body.push_str_lit(bytes, b.cur_block)
        }
        NodeTag::IdentExpr | NodeTag::SelfExpr => {
            let name = ast.token_slice(src, ast.main_tokens[idx]);
            if !b.var_names.contains_key(name) {
                if let Some(&cv) = env.consts.get(name) {
                    return b.body.push_int_const(cv, prim::I64, b.cur_block);
                }
                if let Some((ename, tag, 0)) = env.variant_tags.get(name) {
                    let sz = env.enums.get(ename).map_or(16, |e| e.size_bytes);
                    return lower_enum_construct(b, *tag, &[], sz);
                }
                if env.fn_names.contains(name) {
                    return b.body.push_fn_addr(name.to_owned(), b.cur_block);
                }
            }
            let var = b.intern_var(name);
            let inst = b.read_variable(var, b.cur_block);
            if let Some(st) = b.var_struct_ty.get(&var).cloned() {
                b.inst_struct_ty.insert(inst, st);
            }
            inst
        }
        NodeTag::PathSegExpr => {
            let full = extract_path_name(ast, src, expr);
            let seg = ast.token_slice(src, ast.main_tokens[idx]);
            if let Some((ename, tag, _)) = env.variant_tags.get(&full).or_else(|| env.variant_tags.get(seg)) {
                let sz = env.enums.get(ename).map_or(16, |e| e.size_bytes);
                return lower_enum_construct(b, *tag, &[], sz);
            }
            if let Some(&cv) = env.consts.get(seg) {
                return b.body.push_int_const(cv, prim::I64, b.cur_block);
            }
            b.body.push_int_const(0, prim::I64, b.cur_block)
        }
        NodeTag::StructLit => {
            let ms = ast.lhs[idx] as usize;
            let ty_expr = NodeId::new(ast.extra_data[ms]);
            let sname = ast.token_slice(src, ast.main_tokens[ty_expr.index()]).to_owned();
            let fields_raw: Vec<u32> = ast
                .extra_slice(ast.extra_data[ms + 1], ast.extra_data[ms + 2])
                .to_vec();
            let sz = env
                .structs
                .get(&sname)
                .map_or(((fields_raw.len().max(1)) * 8) as u64, |s| s.size_bytes)
                as u32;
            let slot = b.body.push_inst(AirOp::Alloca, 0, prim::I64, sz, 8, b.cur_block);
            for (fi, fraw) in fields_raw.iter().enumerate() {
                let fnid = NodeId::new(*fraw);
                let fname = ast.token_slice(src, ast.main_tokens[fnid.index()]);
                let fval = lower_expr(b, ast, src, NodeId::new(ast.lhs[fnid.index()]), env);
                let off = env
                    .field_offset(Some(&sname), fname)
                    .unwrap_or((fi * 8) as u64) as u32;
                let fp = b
                    .body
                    .push_inst(AirOp::FieldPtr, 0, prim::I64, slot.0, off, b.cur_block);
                b.body
                    .push_inst(AirOp::Store, 0, prim::UNIT, fp.0, fval.0, b.cur_block);
            }
            let res = b
                .body
                .push_inst(AirOp::PtrToInt, 0, prim::I64, slot.0, 0, b.cur_block);
            b.inst_struct_ty.insert(res, sname);
            res
        }
        NodeTag::FieldExpr => {
            let base_node = NodeId::new(ast.lhs[idx]);
            let field_name = ast.token_slice(src, ast.main_tokens[idx]);
            let base_val = lower_expr(b, ast, src, base_node, env);
            let st_name = resolve_struct_type_for_expr(b, ast, src, base_node, base_val);
            let off = env.field_offset(st_name.as_deref(), field_name).unwrap_or(0) as u32;
            let base_ptr = b
                .body
                .push_inst(AirOp::IntToPtr, 0, prim::I64, base_val.0, 0, b.cur_block);
            let fp = b
                .body
                .push_inst(AirOp::FieldPtr, 0, prim::I64, base_ptr.0, off, b.cur_block);
            b.body.push_inst(AirOp::Load, 0, prim::I64, fp.0, 0, b.cur_block)
        }
        NodeTag::TryExpr => {
            // Postfix `?`: checks Result tag (0 = Ok, non-zero = Err); early-returns Err or extracts Ok payload
            let inner = lower_expr(b, ast, src, NodeId::new(ast.lhs[idx]), env);
            let ptr = b
                .body
                .push_inst(AirOp::IntToPtr, 0, prim::I64, inner.0, 0, b.cur_block);
            let tag_p = b
                .body
                .push_inst(AirOp::FieldPtr, 0, prim::I64, ptr.0, 0, b.cur_block);
            let tag = b.body.push_inst(AirOp::Load, 0, prim::I64, tag_p.0, 0, b.cur_block);
            let zero = b.body.push_int_const(0, prim::I64, b.cur_block);
            let is_ok = b.emit_binop(AirOp::CmpEq, 0, tag, zero);
            let ok_blk = b.body.new_block();
            let err_blk = b.body.new_block();
            b.emit_cond_br(is_ok, ok_blk, err_blk);
            b.seal_block(err_blk);
            b.cur_block = err_blk;
            b.emit_ret(inner);
            b.seal_block(ok_blk);
            b.cur_block = ok_blk;
            let pay_p = b
                .body
                .push_inst(AirOp::FieldPtr, 0, prim::I64, ptr.0, 8, b.cur_block);
            b.body.push_inst(AirOp::Load, 0, prim::I64, pay_p.0, 0, b.cur_block)
        }
        NodeTag::ParenExpr => lower_expr(b, ast, src, NodeId::new(ast.lhs[idx]), env),
        NodeTag::UnaryExpr => {
            let inner = lower_expr(b, ast, src, NodeId::new(ast.lhs[idx]), env);
            let tok = ast.tokens.tags[ast.main_tokens[idx].index()];
            if tok == TokenTag::Minus {
                let zero = b.body.push_int_const(0, prim::I64, b.cur_block);
                b.emit_binop(AirOp::Sub, air_flags::ARITH_TRAP, zero, inner)
            } else if tok == TokenTag::Bang {
                let f = b.body.push_bool_const(false, b.cur_block);
                b.emit_binop(AirOp::CmpEq, 0, inner, f)
            } else {
                inner
            }
        }
        NodeTag::BinaryExpr => {
            let tok = ast.tokens.tags[ast.main_tokens[idx].index()];
            if tok == TokenTag::AmpAmp || tok == TokenTag::PipePipe {
                // Short-circuit logical && / ||
                let l = lower_expr(b, ast, src, NodeId::new(ast.lhs[idx]), env);
                let rhs_blk = b.body.new_block();
                let merge_blk = b.body.new_block();
                let res_var = b.intern_var("__log_res");
                b.write_variable(res_var, b.cur_block, l);
                if tok == TokenTag::AmpAmp {
                    b.emit_cond_br(l, rhs_blk, merge_blk);
                } else {
                    b.emit_cond_br(l, merge_blk, rhs_blk);
                }
                b.seal_block(rhs_blk);
                b.cur_block = rhs_blk;
                let r = lower_expr(b, ast, src, NodeId::new(ast.rhs[idx]), env);
                b.write_variable(res_var, b.cur_block, r);
                b.emit_br(merge_blk);
                b.seal_block(merge_blk);
                b.cur_block = merge_blk;
                return b.read_variable(res_var, merge_blk);
            }
            let l = lower_expr(b, ast, src, NodeId::new(ast.lhs[idx]), env);
            let r = lower_expr(b, ast, src, NodeId::new(ast.rhs[idx]), env);
            let (op, fl) = match tok {
                TokenTag::Plus => (AirOp::Add, air_flags::ARITH_TRAP),
                TokenTag::Minus => (AirOp::Sub, air_flags::ARITH_TRAP),
                TokenTag::Star => (AirOp::Mul, air_flags::ARITH_TRAP),
                TokenTag::PlusPct => (AirOp::Add, air_flags::ARITH_WRAP),
                TokenTag::MinusPct => (AirOp::Sub, air_flags::ARITH_WRAP),
                TokenTag::StarPct => (AirOp::Mul, air_flags::ARITH_WRAP),
                TokenTag::PlusPipe => (AirOp::Add, air_flags::ARITH_SAT),
                TokenTag::MinusPipe => (AirOp::Sub, air_flags::ARITH_SAT),
                TokenTag::StarPipe => (AirOp::Mul, air_flags::ARITH_SAT),
                TokenTag::Slash => (AirOp::Div, air_flags::ARITH_TRAP),
                TokenTag::Percent => (AirOp::Rem, air_flags::ARITH_TRAP),
                TokenTag::Amp => (AirOp::BitAnd, 0),
                TokenTag::Pipe => (AirOp::BitOr, 0),
                TokenTag::Caret => (AirOp::BitXor, 0),
                TokenTag::Shl => (AirOp::Shl, 0),
                TokenTag::Shr => (AirOp::Shr, 0),
                TokenTag::EqEq => (AirOp::CmpEq, 0),
                TokenTag::BangEq => (AirOp::CmpNe, 0),
                TokenTag::Lt => (AirOp::CmpLt, 0),
                TokenTag::LtEq => (AirOp::CmpLe, 0),
                TokenTag::Gt => (AirOp::CmpGt, 0),
                TokenTag::GtEq => (AirOp::CmpGe, 0),
                _ => (AirOp::Add, air_flags::ARITH_TRAP),
            };
            b.emit_binop(op, fl, l, r)
        }
        NodeTag::CastExpr => lower_expr(b, ast, src, NodeId::new(ast.lhs[idx]), env),
        NodeTag::FreezeExpr => {
            let ms = ast.lhs[idx] as usize;
            let binds: Vec<u32> = ast
                .extra_slice(ast.extra_data[ms], ast.extra_data[ms + 1])
                .to_vec();
            let body_n = NodeId::new(ast.extra_data[ms + 2]);
            for braw in binds {
                let bn = NodeId::new(braw);
                let place_node = NodeId::new(ast.lhs[bn.index()]);
                let alias_tok = arvel_base::TokenId::new(ast.rhs[bn.index()]);
                let seg_toks = ast.extra_slice(ast.lhs[place_node.index()], ast.rhs[place_node.index()]);
                if !seg_toks.is_empty() {
                    let root_name = ast.token_slice(src, arvel_base::TokenId::new(seg_toks[0]));
                    let root_var = b.intern_var(root_name);
                    let root_val = b.read_variable(root_var, b.cur_block);
                    let alias_name = if alias_tok.is_valid() {
                        ast.token_slice(src, alias_tok)
                    } else {
                        root_name
                    };
                    let alias_var = b.intern_var(alias_name);
                    b.write_variable(alias_var, b.cur_block, root_val);
                }
            }
            lower_block(b, ast, src, body_n, env)
        }
        NodeTag::MatchExpr => {
            let ms = ast.lhs[idx] as usize;
            let scrut = lower_expr(b, ast, src, NodeId::new(ast.extra_data[ms]), env);
            let arms: Vec<u32> = ast
                .extra_slice(ast.extra_data[ms + 1], ast.extra_data[ms + 2])
                .to_vec();
            if arms.is_empty() {
                return b.body.push_int_const(0, prim::I64, b.cur_block);
            }
            let merge_blk = b.body.new_block();
            let res_var = b.intern_var("__match_res");
            for (ai, araw) in arms.iter().enumerate() {
                let an = NodeId::new(*araw);
                let ams = ast.lhs[an.index()] as usize;
                let pat = NodeId::new(ast.extra_data[ams]);
                let arm_body = NodeId::new(ast.extra_data[ams + 2]);
                let is_last = ai + 1 == arms.len();
                let pat_tag = ast.tags[pat.index()];
                if pat_tag == NodeTag::PatVariant || pat_tag == NodeTag::PatStruct {
                    let pms = ast.lhs[pat.index()] as usize;
                    let segs = ast.extra_slice(ast.extra_data[pms], ast.extra_data[pms + 1]);
                    let sub_pats: Vec<u32> = ast
                        .extra_slice(ast.extra_data[pms + 2], ast.extra_data[pms + 3])
                        .to_vec();
                    let path_str = segs
                        .iter()
                        .map(|&t| ast.token_slice(src, arvel_base::TokenId::new(t)))
                        .collect::<Vec<_>>()
                        .join("::");
                    let last_seg = segs
                        .last()
                        .map(|&t| ast.token_slice(src, arvel_base::TokenId::new(t)))
                        .unwrap_or("");
                    let expected_tag = env
                        .variant_tags
                        .get(&path_str)
                        .or_else(|| env.variant_tags.get(last_seg))
                        .map_or(0, |v| v.1);

                    let scrut_ptr = b
                        .body
                        .push_inst(AirOp::IntToPtr, 0, prim::I64, scrut.0, 0, b.cur_block);
                    let tag_p = b
                        .body
                        .push_inst(AirOp::FieldPtr, 0, prim::I64, scrut_ptr.0, 0, b.cur_block);
                    let actual_tag =
                        b.body
                            .push_inst(AirOp::Load, 0, prim::I64, tag_p.0, 0, b.cur_block);
                    let exp_c = b.body.push_int_const(expected_tag, prim::I64, b.cur_block);
                    let cmp = b.emit_binop(AirOp::CmpEq, 0, actual_tag, exp_c);
                    let hit_blk = b.body.new_block();
                    let next_blk = b.body.new_block();
                    b.emit_cond_br(cmp, hit_blk, next_blk);
                    b.seal_block(hit_blk);
                    b.cur_block = hit_blk;
                    // Destructure payload bindings `Variant(a, b)` or `Variant.{ a, b }` from offsets 8, 16, ...
                    for (k, &spraw) in sub_pats.iter().enumerate() {
                        let spn = NodeId::new(spraw);
                        if matches!(ast.tags[spn.index()], NodeTag::PatIdent | NodeTag::PatField) {
                            let bname = ast.token_slice(src, ast.main_tokens[spn.index()]);
                            let bv = b.intern_var(bname);
                            let off = ((1 + k) * 8) as u32;
                            let pp = b.body.push_inst(
                                AirOp::FieldPtr,
                                0,
                                prim::I64,
                                scrut_ptr.0,
                                off,
                                b.cur_block,
                            );
                            let pv = b.body.push_inst(AirOp::Load, 0, prim::I64, pp.0, 0, b.cur_block);
                            b.write_variable(bv, b.cur_block, pv);
                        }
                    }
                    let v = lower_expr(b, ast, src, arm_body, env);
                    b.write_variable(res_var, b.cur_block, v);
                    b.emit_br(merge_blk);
                    b.seal_block(next_blk);
                    b.cur_block = next_blk;
                    if is_last {
                        let zero = b.body.push_int_const(0, prim::I64, b.cur_block);
                        b.write_variable(res_var, b.cur_block, zero);
                        b.emit_br(merge_blk);
                    }
                } else if pat_tag == NodeTag::PatWildcard
                    || (pat_tag == NodeTag::PatIdent
                        && !env
                            .variant_tags
                            .contains_key(ast.token_slice(src, ast.main_tokens[pat.index()])))
                    || is_last
                {
                    if pat_tag == NodeTag::PatIdent {
                        let pname = ast.token_slice(src, ast.main_tokens[pat.index()]);
                        let pv = b.intern_var(pname);
                        b.write_variable(pv, b.cur_block, scrut);
                    }
                    let v = lower_expr(b, ast, src, arm_body, env);
                    b.write_variable(res_var, b.cur_block, v);
                    b.emit_br(merge_blk);
                    break;
                } else if pat_tag == NodeTag::PatIdent {
                    // Unit variant pattern like `None => ...`
                    let pname = ast.token_slice(src, ast.main_tokens[pat.index()]);
                    let expected_tag = env.variant_tags.get(pname).map_or(0, |v| v.1);
                    let scrut_ptr = b
                        .body
                        .push_inst(AirOp::IntToPtr, 0, prim::I64, scrut.0, 0, b.cur_block);
                    let tag_p = b
                        .body
                        .push_inst(AirOp::FieldPtr, 0, prim::I64, scrut_ptr.0, 0, b.cur_block);
                    let actual_tag =
                        b.body
                            .push_inst(AirOp::Load, 0, prim::I64, tag_p.0, 0, b.cur_block);
                    let exp_c = b.body.push_int_const(expected_tag, prim::I64, b.cur_block);
                    let cmp = b.emit_binop(AirOp::CmpEq, 0, actual_tag, exp_c);
                    let hit_blk = b.body.new_block();
                    let next_blk = b.body.new_block();
                    b.emit_cond_br(cmp, hit_blk, next_blk);
                    b.seal_block(hit_blk);
                    b.cur_block = hit_blk;
                    let v = lower_expr(b, ast, src, arm_body, env);
                    b.write_variable(res_var, b.cur_block, v);
                    b.emit_br(merge_blk);
                    b.seal_block(next_blk);
                    b.cur_block = next_blk;
                } else if pat_tag == NodeTag::PatLit {
                    let txt = ast.token_slice(src, ast.main_tokens[pat.index()]).replace('_', "");
                    let pv_int = txt.parse::<i64>().unwrap_or(0);
                    let c = b.body.push_int_const(pv_int, prim::I64, b.cur_block);
                    let cmp = b.emit_binop(AirOp::CmpEq, 0, scrut, c);
                    let hit_blk = b.body.new_block();
                    let next_blk = b.body.new_block();
                    b.emit_cond_br(cmp, hit_blk, next_blk);
                    b.seal_block(hit_blk);
                    b.cur_block = hit_blk;
                    let v = lower_expr(b, ast, src, arm_body, env);
                    b.write_variable(res_var, b.cur_block, v);
                    b.emit_br(merge_blk);
                    b.seal_block(next_blk);
                    b.cur_block = next_blk;
                } else {
                    let v = lower_expr(b, ast, src, arm_body, env);
                    b.write_variable(res_var, b.cur_block, v);
                    b.emit_br(merge_blk);
                    break;
                }
            }
            b.seal_block(merge_blk);
            b.cur_block = merge_blk;
            b.read_variable(res_var, merge_blk)
        }
        NodeTag::IfExpr => {
            let ms = ast.lhs[idx] as usize;
            let cond_n = NodeId::new(ast.extra_data[ms]);
            let then_n = NodeId::new(ast.extra_data[ms + 1]);
            let else_n = NodeId::new(ast.extra_data[ms + 2]);

            let cond = lower_expr(b, ast, src, cond_n, env);
            let then_blk = b.body.new_block();
            let else_blk = b.body.new_block();
            let merge_blk = b.body.new_block();
            let res_var = b.intern_var("__if_res");

            b.emit_cond_br(cond, then_blk, else_blk);

            b.seal_block(then_blk);
            b.cur_block = then_blk;
            let tv = lower_block(b, ast, src, then_n, env);
            b.write_variable(res_var, b.cur_block, tv);
            b.emit_br(merge_blk);

            b.seal_block(else_blk);
            b.cur_block = else_blk;
            let ev = if else_n.is_valid() {
                lower_expr(b, ast, src, else_n, env)
            } else {
                b.body.push_int_const(0, prim::UNIT, else_blk)
            };
            b.write_variable(res_var, b.cur_block, ev);
            b.emit_br(merge_blk);

            b.seal_block(merge_blk);
            b.cur_block = merge_blk;
            b.read_variable(res_var, merge_blk)
        }
        NodeTag::CallExpr => {
            let cms = ast.lhs[idx] as usize;
            let callee = NodeId::new(ast.extra_data[cms]);
            let args_raw: Vec<u32> = ast
                .extra_slice(ast.extra_data[cms + 1], ast.extra_data[cms + 2])
                .to_vec();
            let mut arg_ids = Vec::with_capacity(args_raw.len() + 1);
            for araw in args_raw {
                let an = NodeId::new(araw);
                let arg_mode = ast.lhs[an.index()];
                let aexpr = NodeId::new(ast.rhs[an.index()]);
                // Disjoint `inout p.field` passes the field's address pointer directly!
                if arg_mode == arvel_syntax::flags::MODE_INOUT
                    && ast.tags[aexpr.index()] == NodeTag::FieldExpr
                {
                    let base_node = NodeId::new(ast.lhs[aexpr.index()]);
                    let field_name = ast.token_slice(src, ast.main_tokens[aexpr.index()]);
                    let base_val = lower_expr(b, ast, src, base_node, env);
                    let st_name = resolve_struct_type_for_expr(b, ast, src, base_node, base_val);
                    let off = env.field_offset(st_name.as_deref(), field_name).unwrap_or(0) as u32;
                    let base_ptr = b.body.push_inst(
                        AirOp::IntToPtr,
                        0,
                        prim::I64,
                        base_val.0,
                        0,
                        b.cur_block,
                    );
                    let fp = b
                        .body
                        .push_inst(AirOp::FieldPtr, 0, prim::I64, base_ptr.0, off, b.cur_block);
                    arg_ids.push(
                        b.body
                            .push_inst(AirOp::PtrToInt, 0, prim::I64, fp.0, 0, b.cur_block),
                    );
                } else {
                    arg_ids.push(lower_expr(b, ast, src, aexpr, env));
                }
            }
            // Method-call syntax (`recv.method(...)`) without concrete vtable resolution evaluates receiver & args
            if ast.tags[callee.index()] == NodeTag::FieldExpr {
                let recv = lower_expr(b, ast, src, NodeId::new(ast.lhs[callee.index()]), env);
                return arg_ids.first().copied().unwrap_or(recv);
            }
            let full_callee = extract_path_name(ast, src, callee);
            let cname = ast.token_slice(src, ast.main_tokens[callee.index()]);
            // Tagged enum / Option / Result constructors (`Some(v)`, `Ok(v)`, `Err(e)`, `MyEnum::Var(a, b)`)
            if let Some((ename, tag, _)) = env
                .variant_tags
                .get(&full_callee)
                .or_else(|| env.variant_tags.get(cname))
            {
                let sz = env.enums.get(ename).map_or(16, |e| e.size_bytes);
                return lower_enum_construct(b, *tag, &arg_ids, sz);
            }
            // If callee returns a multi-word aggregate (`sret`), prepend caller-allocated stack slot
            if let Some(&sret_sz) = env.sret_fns.get(cname) {
                let slot = b.body.push_inst(
                    AirOp::Alloca,
                    0,
                    prim::I64,
                    sret_sz as u32,
                    8,
                    b.cur_block,
                );
                let slot_i64 = b
                    .body
                    .push_inst(AirOp::PtrToInt, 0, prim::I64, slot.0, 0, b.cur_block);
                arg_ids.insert(0, slot_i64);
            }
            let sym_id = b.body.push_symbol(cname);
            let extra_start = b.body.extra_u32.len() as u32;
            b.body.extra_u32.push(sym_id);
            for a in &arg_ids {
                b.body.extra_u32.push(a.0);
            }
            b.body.push_inst(
                AirOp::Call,
                0,
                prim::I64,
                extra_start,
                arg_ids.len() as u32,
                b.cur_block,
            )
        }
        NodeTag::Block => lower_block(b, ast, src, expr, env),
        _ => b.body.push_int_const(0, prim::I64, b.cur_block),
    }
}
