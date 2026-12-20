//! Function-local MVS Exclusivity, Place State Lattice, yield Non-Escape,
//! Branded Freeze, and Local Bidirectional Type Inference Checker (Spec 02).
//!
//! 100% function-local (zero callee-body inspection, zero whole-program alias analysis).

use crate::types::{InferCtx, SkolemBrand, Ty};
use arvel_base::{DiagBag, DiagCode, NodeId, Span};
use arvel_syntax::{Ast, NodeTag, flags};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PathSeg {
    Field(String),
    Tuple(u32),
    IndexAny,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AccessPath {
    pub root: String,
    pub segs: Vec<PathSeg>,
}

impl AccessPath {
    pub fn root_only(root: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            segs: Vec::new(),
        }
    }

    /// Formal Access-Path Overlap Algebra (Spec 02 Section 1.3).
    pub fn overlaps(&self, other: &Self) -> bool {
        if self.root != other.root {
            return false;
        }
        for (s1, s2) in self.segs.iter().zip(other.segs.iter()) {
            match (s1, s2) {
                (PathSeg::Field(f1), PathSeg::Field(f2)) if f1 != f2 => return false,
                (PathSeg::Tuple(k1), PathSeg::Tuple(k2)) if k1 != k2 => return false,
                (PathSeg::IndexAny, _) | (_, PathSeg::IndexAny) => return true,
                _ => {}
            }
        }
        true
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AccessMode {
    Read,
    Write,
    Frozen,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PlaceState {
    Uninit,
    Owned { is_var: bool },
}

#[derive(Clone, Debug)]
struct LocalBinding {
    ty: Ty,
    level: u32,
    state: PlaceState,
    is_param: bool,
    is_inout_param: bool,
    is_projection: bool,
    moved_at: Option<Span>,
}

#[derive(Clone, Debug)]
struct ActiveLock {
    path: AccessPath,
    mode: AccessMode,
    span: Span,
}

/// Concrete struct field layout & type summary from `.arvel.api`.
#[derive(Clone, Debug)]
pub struct StructFieldInfo {
    pub name: String,
    pub ty: Ty,
    pub offset: u64,
}

#[derive(Clone, Debug)]
pub struct StructSummary {
    pub fields: Vec<StructFieldInfo>,
    pub size: u64,
    pub align: u64,
    pub stable_abi: bool,
}

impl StructSummary {
    pub fn field(&self, name: &str) -> Option<&StructFieldInfo> {
        self.fields.iter().find(|f| f.name == name)
    }
}

/// Function signature summary from `.arvel.api` (NEVER from callee Body).
#[derive(Clone, Debug)]
pub struct FnSigSummary {
    pub is_yield: bool,
    pub ret_is_inout: bool,
    pub params: Vec<(u32, Ty)>, // (mode flags, param Ty)
    pub ret_ty: Ty,
}

pub struct BodyChecker<'a> {
    pub ast: &'a Ast,
    pub src: &'a str,
    pub fn_sigs: &'a FxHashMap<String, FnSigSummary>,
    pub structs: &'a FxHashMap<String, StructSummary>,
    pub copy_types: &'a FxHashSet<String>,
    pub no_rc: bool,
    pub is_yield_fn: bool,
    pub diags: DiagBag,

    infer: InferCtx,
    scopes: Vec<FxHashMap<String, LocalBinding>>,
    locks: Vec<ActiveLock>,
    depth: u32,
    spawn_span: Option<Span>,
}

impl<'a> BodyChecker<'a> {
    pub fn new(
        ast: &'a Ast,
        src: &'a str,
        fn_sigs: &'a FxHashMap<String, FnSigSummary>,
        structs: &'a FxHashMap<String, StructSummary>,
        copy_types: &'a FxHashSet<String>,
        no_rc: bool,
        is_yield_fn: bool,
    ) -> Self {
        Self {
            ast,
            src,
            fn_sigs,
            structs,
            copy_types,
            no_rc,
            is_yield_fn,
            diags: DiagBag::new(),
            infer: InferCtx::new(),
            scopes: vec![FxHashMap::default()], // level 0: params
            locks: Vec::new(),
            depth: 0,
            spawn_span: None,
        }
    }

    pub fn add_param(&mut self, name: String, mode: u32, ty: Ty, span: Span) {
        if self.no_rc && ty.contains_shared() {
            self.diags.push(
                DiagCode::EMem009,
                span,
                format!("Shared[T] forbidden inside @no_rc function/module (param '{name}')"),
            );
        }
        let is_inout = (mode & flags::MODE_INOUT) != 0;
        let is_var = is_inout || (mode & flags::MODE_SINK) != 0;
        self.scopes[0].insert(
            name,
            LocalBinding {
                ty,
                level: 0,
                state: PlaceState::Owned { is_var },
                is_param: true,
                is_inout_param: is_inout,
                is_projection: false,
                moved_at: None,
            },
        );
    }

    fn span_of(&self, node: NodeId) -> Span {
        if !node.is_valid() {
            return Span::new(self.ast.file, 0, 0);
        }
        let idx = node.index();
        let tok = self.ast.main_tokens[idx];
        let (mut s, mut e) = self.ast.tokens.byte_range(self.src, tok);
        match self.ast.tags[idx] {
            NodeTag::FieldExpr => {
                let lhs = NodeId::new(self.ast.lhs[idx]);
                if lhs.is_valid() {
                    let ls = self.span_of(lhs);
                    s = s.min(ls.start);
                    e = e.max(ls.end);
                }
            }
            NodeTag::CallArg => {
                let aexpr = NodeId::new(self.ast.rhs[idx]);
                if aexpr.is_valid() {
                    let es = self.span_of(aexpr);
                    s = s.min(es.start);
                    e = e.max(es.end);
                }
            }
            NodeTag::CallExpr => {
                let cms = self.ast.lhs[idx] as usize;
                if cms < self.ast.extra_data.len() {
                    let callee = NodeId::new(self.ast.extra_data[cms]);
                    if callee.is_valid() {
                        let cs = self.span_of(callee);
                        s = s.min(cs.start);
                        e = e.max(cs.end);
                    }
                }
            }
            _ => {}
        }
        Span::new(self.ast.file, s, e.max(s + 1))
    }

    fn is_copy_ty(&self, ty: &Ty) -> bool {
        let resolved = self.infer.resolve(ty);
        if resolved.is_copy_builtin() {
            return true;
        }
        if let Ty::Named { name, .. } = &resolved {
            let short = name.rsplit("::").next().unwrap_or(name);
            return self.copy_types.contains(short) || self.copy_types.contains(name);
        }
        false
    }

    fn lookup(&self, name: &str) -> Option<&LocalBinding> {
        for s in self.scopes.iter().rev() {
            if let Some(b) = s.get(name) {
                return Some(b);
            }
        }
        None
    }

    fn lookup_mut(&mut self, name: &str) -> Option<&mut LocalBinding> {
        for s in self.scopes.iter_mut().rev() {
            if let Some(b) = s.get_mut(name) {
                return Some(b);
            }
        }
        None
    }

    fn extract_path(&self, expr: NodeId) -> Option<AccessPath> {
        if !expr.is_valid() {
            return None;
        }
        let idx = expr.index();
        match self.ast.tags[idx] {
            NodeTag::IdentExpr | NodeTag::SelfExpr => {
                let name = self.ast.token_slice(self.src, self.ast.main_tokens[idx]);
                Some(AccessPath::root_only(name))
            }
            NodeTag::FieldExpr => {
                let mut p = self.extract_path(NodeId::new(self.ast.lhs[idx]))?;
                let field = self.ast.token_slice(self.src, self.ast.main_tokens[idx]);
                p.segs.push(PathSeg::Field(field.to_owned()));
                Some(p)
            }
            NodeTag::TupleFieldExpr => {
                let mut p = self.extract_path(NodeId::new(self.ast.lhs[idx]))?;
                let k = self
                    .ast
                    .token_slice(self.src, self.ast.main_tokens[idx])
                    .parse::<u32>()
                    .unwrap_or(0);
                p.segs.push(PathSeg::Tuple(k));
                Some(p)
            }
            NodeTag::IndexExpr => {
                let mut p = self.extract_path(NodeId::new(self.ast.lhs[idx]))?;
                p.segs.push(PathSeg::IndexAny);
                Some(p)
            }
            NodeTag::ParenExpr => self.extract_path(NodeId::new(self.ast.lhs[idx])),
            _ => None,
        }
    }

    /// Check Law of Exclusivity against all active locks + sibling call args.
    fn check_access(&mut self, path: &AccessPath, mode: AccessMode, span: Span) {
        // Check concurrent task.scope capture rule (E-MEM-006)
        if let Some(spawn_sp) = self.spawn_span
            && mode == AccessMode::Write
            && let Some(b) = self.lookup(&path.root)
            && b.level < self.depth
        {
            self.diags.push_with_related(
                DiagCode::EMem006,
                span,
                format!(
                    "cannot capture 'inout' place '{}' across concurrent 'task.scope' spawn boundary",
                    path.root
                ),
                spawn_sp,
                "concurrent 'task.scope' spawn boundary starts here",
            );
            return;
        }

        // Check active region locks (freeze + live yield projections)
        for lock in &self.locks {
            if lock.path.overlaps(path) {
                if lock.mode == AccessMode::Frozen && mode == AccessMode::Write {
                    self.diags.push_with_related(
                        DiagCode::EMem008,
                        span,
                        format!(
                            "cannot mutably borrow '{}' as 'inout' while frozen in enclosing 'freeze' region",
                            path.root
                        ),
                        lock.span,
                        format!("'{}' is frozen read-only here", lock.path.root),
                    );
                    return;
                }
                if lock.mode == AccessMode::Write || mode == AccessMode::Write {
                    self.diags.push_with_related(
                        DiagCode::EMem003,
                        span,
                        format!(
                            "exclusivity violation: '{}' overlaps active mutable borrow",
                            path.root
                        ),
                        lock.span,
                        format!("active mutable borrow of '{}' begins here", lock.path.root),
                    );
                    return;
                }
            }
        }

        // Check definite initialization (use-after-sink: E-MEM-001)
        if let Some(b) = self.lookup(&path.root)
            && b.state == PlaceState::Uninit
        {
            let msg = format!("use of moved value '{}' after 'sink' transfer", path.root);
            if let Some(moved_sp) = b.moved_at {
                self.diags.push_with_related(
                    DiagCode::EMem001,
                    span,
                    msg,
                    moved_sp,
                    format!("value '{}' moved by 'sink' here", path.root),
                );
            } else {
                self.diags.push(DiagCode::EMem001, span, msg);
            }
        }
    }

    pub fn check_body(&mut self, body_block: NodeId) {
        if !body_block.is_valid() {
            return;
        }
        self.check_block(body_block);

        // Spec 02 Section 1.2: every `inout` parameter MUST be `Owned` on normal exit (E-MEM-002)
        let exit_span = self.span_of(body_block);
        let uninit_inouts: Vec<String> = self.scopes[0]
            .iter()
            .filter(|(_, b)| b.is_inout_param && b.state == PlaceState::Uninit)
            .map(|(n, _)| n.clone())
            .collect();
        for name in uninit_inouts {
            self.diags.push(
                DiagCode::EMem002,
                exit_span,
                format!("'inout' parameter '{name}' was moved out via 'sink' and not reinitialized before return"),
            );
        }
    }

    fn check_block(&mut self, block: NodeId) -> Ty {
        self.depth += 1;
        let cur_depth = self.depth;
        self.scopes.push(FxHashMap::default());
        let lock_mark = self.locks.len();

        let idx = block.index();
        let items_s = self.ast.lhs[idx];
        let items_l = self.ast.rhs[idx];
        let items: Vec<u32> = self.ast.extra_slice(items_s, items_l).to_vec();

        let mut last_ty = Ty::Unit;
        for &raw in &items {
            last_ty = self.check_block_item(NodeId::new(raw));
        }

        self.locks.truncate(lock_mark);
        self.scopes.pop();
        debug_assert_eq!(self.depth, cur_depth);
        self.depth -= 1;
        last_ty
    }

    fn check_block_item(&mut self, item: NodeId) -> Ty {
        let idx = item.index();
        let span = self.span_of(item);
        match self.ast.tags[idx] {
            NodeTag::LocalDeclStmt => {
                let ms = self.ast.lhs[idx] as usize;
                let is_var = self.ast.extra_data[ms] != 0;
                let pat = NodeId::new(self.ast.extra_data[ms + 1]);
                let ty_node = NodeId::new(self.ast.extra_data[ms + 2]);
                let init = NodeId::new(self.ast.extra_data[ms + 3]);

                let init_ty = self.synth_expr(init);
                let decl_ty = if ty_node.is_valid() {
                    let ann = self.lower_type_node(ty_node);
                    let _ = self.infer.unify(&ann, &init_ty, span, &mut self.diags);
                    ann
                } else if matches!(init_ty, Ty::Unit) || matches!(init_ty, Ty::Error) {
                    self.infer.fresh_meta(self.depth)
                } else {
                    init_ty
                };

                if self.no_rc && decl_ty.contains_shared() {
                    self.diags.push(
                        DiagCode::EMem009,
                        span,
                        "Shared[T] forbidden inside @no_rc function/module",
                    );
                }

                // Check if RHS is a `yield fn` call -> attach lexical projection lock
                let mut is_projection = false;
                if self.ast.tags[init.index()] == NodeTag::CallExpr {
                    let cms = self.ast.lhs[init.index()] as usize;
                    let callee = NodeId::new(self.ast.extra_data[cms]);
                    let cname = self.ast.token_slice(self.src, self.ast.main_tokens[callee.index()]);
                    if let Some(sig) = self.fn_sigs.get(cname)
                        && sig.is_yield
                    {
                        is_projection = true;
                        let args_s = self.ast.extra_data[cms + 1];
                        let args_l = self.ast.extra_data[cms + 2];
                        let arg_nodes: Vec<u32> = self.ast.extra_slice(args_s, args_l).to_vec();
                        for araw in arg_nodes {
                            let an = NodeId::new(araw);
                            let amode = self.ast.lhs[an.index()];
                            let aexpr = NodeId::new(self.ast.rhs[an.index()]);
                            if let Some(path) = self.extract_path(aexpr) {
                                let lock_mode = if sig.ret_is_inout && (amode & flags::MODE_INOUT) != 0 {
                                    AccessMode::Write
                                } else {
                                    AccessMode::Read
                                };
                                let lock_span = self.span_of(an);
                                self.locks.push(ActiveLock {
                                    path,
                                    mode: lock_mode,
                                    span: lock_span,
                                });
                            }
                        }
                    }
                }

                if self.ast.tags[pat.index()] == NodeTag::PatIdent {
                    let name = self
                        .ast
                        .token_slice(self.src, self.ast.main_tokens[pat.index()])
                        .to_owned();
                    let lvl = self.depth;
                    if let Some(cur) = self.scopes.last_mut() {
                        cur.insert(
                            name,
                            LocalBinding {
                                ty: decl_ty,
                                level: lvl,
                                state: PlaceState::Owned { is_var },
                                is_param: false,
                                is_inout_param: false,
                                is_projection,
                                moved_at: None,
                            },
                        );
                    }
                }
                Ty::Unit
            }
            NodeTag::AssignStmt => {
                let lhs = NodeId::new(self.ast.lhs[idx]);
                let rhs = NodeId::new(self.ast.rhs[idx]);
                let rhs_ty = self.synth_expr(rhs);
                if let Some(path) = self.extract_path(lhs) {
                    // Check if rebinding a projection to an outer variable (E-MEM-007)
                    if let Some(rpath) = self.extract_path(rhs)
                        && let Some(rb) = self.lookup(&rpath.root)
                        && rb.is_projection
                        && let Some(lb) = self.lookup(&path.root)
                        && lb.level < rb.level
                    {
                        self.diags.push(
                            DiagCode::EMem007,
                            span,
                            format!("cannot rebind projection '{}' to outer-scope variable '{}'", rpath.root, path.root),
                        );
                    }
                    // Allow reinitializing an Uninit `inout` / `var` root on plain '='
                    if path.segs.is_empty()
                        && let Some(b) = self.lookup_mut(&path.root)
                        && b.state == PlaceState::Uninit
                    {
                        b.state = PlaceState::Owned { is_var: true };
                        b.moved_at = None;
                    } else {
                        self.check_access(&path, AccessMode::Write, span);
                    }
                    if path.segs.is_empty() {
                        if let Some(b) = self.lookup(&path.root) {
                            let lhs_ty = b.ty.clone();
                            let _ = self.infer.unify(&lhs_ty, &rhs_ty, span, &mut self.diags);
                        }
                    } else if self.ast.tags[lhs.index()] == NodeTag::FieldExpr {
                        let lhs_ty = self.resolve_field_expr_type(lhs, span);
                        if !matches!(lhs_ty, Ty::Error) {
                            let _ = self.infer.unify(&lhs_ty, &rhs_ty, span, &mut self.diags);
                        }
                    }
                }
                Ty::Unit
            }
            NodeTag::YieldStmt => {
                let expr = NodeId::new(self.ast.rhs[idx]);
                if let Some(path) = self.extract_path(expr)
                    && let Some(b) = self.lookup(&path.root)
                    && !b.is_param
                {
                    self.diags.push(
                        DiagCode::EMem005,
                        span,
                        format!(
                            "cannot 'yield' projection derived from local variable '{}'; 'yield' expressions must root in a function parameter",
                            path.root
                        ),
                    );
                }
                self.synth_expr(expr)
            }
            NodeTag::ReturnStmt => {
                let val = NodeId::new(self.ast.lhs[idx]);
                if val.is_valid() {
                    let _ = self.synth_expr(val);
                }
                Ty::Never
            }
            NodeTag::WhileStmt => {
                let cond = NodeId::new(self.ast.lhs[idx]);
                let body = NodeId::new(self.ast.rhs[idx]);
                let _ = self.synth_expr(cond);
                let _ = self.check_block(body);
                Ty::Unit
            }
            NodeTag::ForStmt => {
                let ms = self.ast.lhs[idx] as usize;
                let pat = NodeId::new(self.ast.extra_data[ms]);
                let iter = NodeId::new(self.ast.extra_data[ms + 1]);
                let body = NodeId::new(self.ast.extra_data[ms + 2]);
                let _ = self.synth_expr(iter);
                self.depth += 1;
                self.scopes.push(FxHashMap::default());
                if self.ast.tags[pat.index()] == NodeTag::PatIdent {
                    let name = self
                        .ast
                        .token_slice(self.src, self.ast.main_tokens[pat.index()])
                        .to_owned();
                    let ty = self.infer.fresh_meta(self.depth);
                    let lvl = self.depth;
                    self.scopes.last_mut().unwrap().insert(
                        name,
                        LocalBinding {
                            ty,
                            level: lvl,
                            state: PlaceState::Owned { is_var: false },
                            is_param: false,
                            is_inout_param: false,
                            is_projection: false,
                            moved_at: None,
                        },
                    );
                }
                let _ = self.check_block(body);
                self.scopes.pop();
                self.depth -= 1;
                Ty::Unit
            }
            NodeTag::LoopStmt => {
                let _ = self.check_block(NodeId::new(self.ast.lhs[idx]));
                Ty::Unit
            }
            NodeTag::BlockExprStmt | NodeTag::ExprStmt => {
                let expr = NodeId::new(self.ast.lhs[idx]);
                let had_semi = self.ast.rhs[idx] != 0;
                let ty = self.synth_expr(expr);
                if had_semi { Ty::Unit } else { ty }
            }
            _ => Ty::Unit,
        }
    }

    fn synth_expr(&mut self, expr: NodeId) -> Ty {
        if !expr.is_valid() {
            return Ty::Error;
        }
        let idx = expr.index();
        let span = self.span_of(expr);
        match self.ast.tags[idx] {
            NodeTag::LitInt => self.infer.fresh_int_var(self.depth),
            NodeTag::LitFloat => self.infer.fresh_float_var(self.depth),
            NodeTag::LitBool => Ty::Bool,
            NodeTag::LitChar => Ty::Char,
            NodeTag::LitString => Ty::Str,
            NodeTag::IdentExpr | NodeTag::SelfExpr => {
                let name = self.ast.token_slice(self.src, self.ast.main_tokens[idx]);
                let path = AccessPath::root_only(name);
                self.check_access(&path, AccessMode::Read, span);
                if let Some(b) = self.lookup(name) {
                    b.ty.clone()
                } else {
                    self.infer.fresh_meta(self.depth)
                }
            }
            NodeTag::ParenExpr => self.synth_expr(NodeId::new(self.ast.lhs[idx])),
            NodeTag::TupleExpr => {
                let elems: Vec<u32> = self
                    .ast
                    .extra_slice(self.ast.lhs[idx], self.ast.rhs[idx])
                    .to_vec();
                if elems.is_empty() {
                    Ty::Unit
                } else {
                    Ty::Tuple(elems.into_iter().map(|e| self.synth_expr(NodeId::new(e))).collect())
                }
            }
            NodeTag::UnaryExpr => self.synth_expr(NodeId::new(self.ast.lhs[idx])),
            NodeTag::BinaryExpr => {
                let l = self.synth_expr(NodeId::new(self.ast.lhs[idx]));
                let r = self.synth_expr(NodeId::new(self.ast.rhs[idx]));
                let op = self.ast.tokens.tags[self.ast.main_tokens[idx].index()];
                if op.is_cmp_op() || matches!(op, arvel_syntax::TokenTag::AmpAmp | arvel_syntax::TokenTag::PipePipe) {
                    Ty::Bool
                } else {
                    let _ = self.infer.unify(&l, &r, span, &mut self.diags);
                    l
                }
            }
            NodeTag::CastExpr => {
                let _ = self.synth_expr(NodeId::new(self.ast.lhs[idx]));
                self.lower_type_node(NodeId::new(self.ast.rhs[idx]))
            }
            NodeTag::FieldExpr => self.resolve_field_expr_type(expr, span),
            NodeTag::IndexExpr => {
                let base = NodeId::new(self.ast.lhs[idx]);
                let index = NodeId::new(self.ast.rhs[idx]);
                let base_raw = self.synth_expr(base);
                let base_ty = self.infer.resolve(&base_raw);
                let idx_raw = self.synth_expr(index);
                let idx_ty = self.infer.resolve(&idx_raw);

                // Spec 02 Patch 1 (R-11): Branded FrozenArena[T] indexed by PinnedHandle[T]!
                if let (
                    Ty::FrozenArena {
                        elem: a_elem,
                        skolem: a_skolem,
                    },
                    Ty::PinnedHandle {
                        elem: p_elem,
                        skolem: p_skolem,
                    },
                ) = (&base_ty, &idx_ty)
                {
                    if a_skolem != p_skolem {
                        self.diags.push(
                            DiagCode::ETyp003,
                            span,
                            format!(
                                "PinnedHandle brand mismatch: handle pinned to Skolem({}, #{}) cannot index distinct frozen arena Skolem({}, #{})",
                                p_skolem.level, p_skolem.brand_id, a_skolem.level, a_skolem.brand_id
                            ),
                        );
                        return Ty::Error;
                    }
                    let _ = self.infer.unify(a_elem, p_elem, span, &mut self.diags);
                    return (**a_elem).clone();
                }

                if let Ty::FrozenArena { elem, .. } = base_ty {
                    return (*elem).clone();
                }
                self.infer.fresh_meta(self.depth)
            }
            NodeTag::TryExpr => {
                let inner_raw = self.synth_expr(NodeId::new(self.ast.lhs[idx]));
                let inner = self.infer.resolve(&inner_raw);
                if let Ty::Named { name, args } = inner {
                    let short = name.rsplit("::").next().unwrap_or(&name);
                    if (short == "Option" || short == "Result") && !args.is_empty() {
                        return args[0].clone();
                    }
                }
                self.infer.fresh_meta(self.depth)
            }
            NodeTag::CallExpr => self.check_call_expr(expr),
            NodeTag::Block => self.check_block(expr),
            NodeTag::IfExpr => {
                let ms = self.ast.lhs[idx] as usize;
                let cond = NodeId::new(self.ast.extra_data[ms]);
                let then_b = NodeId::new(self.ast.extra_data[ms + 1]);
                let else_n = NodeId::new(self.ast.extra_data[ms + 2]);
                let _ = self.synth_expr(cond);
                let t_ty = self.check_block(then_b);
                if else_n.is_valid() {
                    let e_ty = self.synth_expr(else_n);
                    let _ = self.infer.unify(&t_ty, &e_ty, span, &mut self.diags);
                }
                t_ty
            }
            NodeTag::MatchExpr => {
                let ms = self.ast.lhs[idx] as usize;
                let scrut = NodeId::new(self.ast.extra_data[ms]);
                let arms_s = self.ast.extra_data[ms + 1];
                let arms_l = self.ast.extra_data[ms + 2];
                let _ = self.synth_expr(scrut);
                let arms: Vec<u32> = self.ast.extra_slice(arms_s, arms_l).to_vec();
                let mut res_ty = self.infer.fresh_meta(self.depth);
                for araw in arms {
                    let an = NodeId::new(araw);
                    let ams = self.ast.lhs[an.index()] as usize;
                    let guard = NodeId::new(self.ast.extra_data[ams + 1]);
                    let body = NodeId::new(self.ast.extra_data[ams + 2]);
                    self.depth += 1;
                    self.scopes.push(FxHashMap::default());
                    if guard.is_valid() {
                        let _ = self.synth_expr(guard);
                    }
                    let bty = self.synth_expr(body);
                    let _ = self.infer.unify(&res_ty, &bty, span, &mut self.diags);
                    res_ty = self.infer.resolve(&res_ty);
                    self.scopes.pop();
                    self.depth -= 1;
                }
                res_ty
            }
            NodeTag::FreezeExpr => self.check_freeze_expr(expr),
            NodeTag::UnsafeExpr => self.check_block(NodeId::new(self.ast.lhs[idx])),
            NodeTag::TaskScopeExpr => {
                let handle = self
                    .ast
                    .token_slice(self.src, arvel_base::TokenId::new(self.ast.lhs[idx]))
                    .to_owned();
                let body = NodeId::new(self.ast.rhs[idx]);
                self.depth += 1;
                self.scopes.push(FxHashMap::default());
                let lvl = self.depth;
                self.scopes.last_mut().unwrap().insert(
                    handle,
                    LocalBinding {
                        ty: Ty::Named {
                            name: "TaskScope".into(),
                            args: Vec::new(),
                        },
                        level: lvl,
                        state: PlaceState::Owned { is_var: false },
                        is_param: false,
                        is_inout_param: false,
                        is_projection: false,
                        moved_at: None,
                    },
                );
                let ty = self.check_block(body);
                self.scopes.pop();
                self.depth -= 1;
                ty
            }
            NodeTag::ClosureExpr => {
                let ms = self.ast.lhs[idx] as usize;
                let ps = self.ast.extra_data[ms];
                let pl = self.ast.extra_data[ms + 1];
                let body = NodeId::new(self.ast.extra_data[ms + 3]);
                let params: Vec<u32> = self.ast.extra_slice(ps, pl).to_vec();
                self.depth += 1;
                self.scopes.push(FxHashMap::default());
                let lvl = self.depth;
                for praw in params {
                    let pn = NodeId::new(praw);
                    let pname = self
                        .ast
                        .token_slice(self.src, self.ast.main_tokens[pn.index()])
                        .to_owned();
                    let pmode = self.ast.lhs[pn.index()];
                    let pty_node = NodeId::new(self.ast.rhs[pn.index()]);
                    let pty = if pty_node.is_valid() {
                        self.lower_type_node(pty_node)
                    } else {
                        self.infer.fresh_meta(lvl)
                    };
                    self.scopes.last_mut().unwrap().insert(
                        pname,
                        LocalBinding {
                            ty: pty,
                            level: lvl,
                            state: PlaceState::Owned {
                                is_var: (pmode & flags::MODE_INOUT) != 0,
                            },
                            is_param: false,
                            is_inout_param: false,
                            is_projection: false,
                            moved_at: None,
                        },
                    );
                }
                let ret = self.check_block(body);
                self.scopes.pop();
                self.depth -= 1;
                Ty::Fn {
                    params: Vec::new(),
                    ret: Box::new(ret),
                }
            }
            NodeTag::PathSegExpr => {
                let seg = self.ast.token_slice(self.src, self.ast.main_tokens[idx]);
                if seg == "None" {
                    let m = self.infer.fresh_meta(self.depth);
                    return Ty::Named {
                        name: "Option".into(),
                        args: vec![m],
                    };
                }
                self.infer.fresh_meta(self.depth)
            }
            _ => self.infer.fresh_meta(self.depth),
        }
    }

    fn check_freeze_expr(&mut self, expr: NodeId) -> Ty {
        let idx = expr.index();
        let ms = self.ast.lhs[idx] as usize;
        let binds_s = self.ast.extra_data[ms];
        let binds_l = self.ast.extra_data[ms + 1];
        let body = NodeId::new(self.ast.extra_data[ms + 2]);
        let binds: Vec<u32> = self.ast.extra_slice(binds_s, binds_l).to_vec();

        self.depth += 1;
        let freeze_lvl = self.depth;
        self.scopes.push(FxHashMap::default());
        let lock_mark = self.locks.len();

        for braw in binds {
            let bn = NodeId::new(braw);
            let place_node = NodeId::new(self.ast.lhs[bn.index()]);
            let alias_tok = arvel_base::TokenId::new(self.ast.rhs[bn.index()]);

            let ps = self.ast.lhs[place_node.index()];
            let pl = self.ast.rhs[place_node.index()];
            let seg_toks: Vec<u32> = self.ast.extra_slice(ps, pl).to_vec();
            if seg_toks.is_empty() {
                continue;
            }
            let root = self
                .ast
                .token_slice(self.src, arvel_base::TokenId::new(seg_toks[0]))
                .to_owned();
            let segs: Vec<PathSeg> = seg_toks[1..]
                .iter()
                .map(|&t| PathSeg::Field(self.ast.token_slice(self.src, arvel_base::TokenId::new(t)).to_owned()))
                .collect();
            let path = AccessPath {
                root: root.clone(),
                segs,
            };

            // Verify no active Write borrow on path, then lock as Frozen!
            let freeze_bind_span = {
                let first_tok = arvel_base::TokenId::new(seg_toks[0]);
                let last_tok = arvel_base::TokenId::new(*seg_toks.last().unwrap());
                let (fs, _) = self.ast.tokens.byte_range(self.src, first_tok);
                let (_, fe) = self.ast.tokens.byte_range(self.src, last_tok);
                Span::new(self.ast.file, fs, fe.max(fs + 1))
            };
            self.check_access(&path, AccessMode::Frozen, freeze_bind_span);
            self.locks.push(ActiveLock {
                path: path.clone(),
                mode: AccessMode::Frozen,
                span: freeze_bind_span,
            });

            // Allocate unique per-binding Skolem(freeze_lvl, brand_id) (Spec 02 Patch 1!)
            let skolem: SkolemBrand = self.infer.fresh_freeze_brand(freeze_lvl);
            let elem_ty = self
                .lookup(&root)
                .and_then(|b| match self.infer.resolve(&b.ty) {
                    Ty::Named { name, args } if name.ends_with("Arena") && !args.is_empty() => {
                        Some(args[0].clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| self.infer.fresh_meta(freeze_lvl));

            let alias = if alias_tok.is_valid() {
                self.ast.token_slice(self.src, alias_tok).to_owned()
            } else {
                root
            };

            self.scopes.last_mut().unwrap().insert(
                alias,
                LocalBinding {
                    ty: Ty::FrozenArena {
                        elem: Box::new(elem_ty),
                        skolem,
                    },
                    level: freeze_lvl,
                    state: PlaceState::Owned { is_var: false },
                    is_param: false,
                    is_inout_param: false,
                    is_projection: true,
                    moved_at: None,
                },
            );
        }

        let res_ty = self.check_block(body);
        self.locks.truncate(lock_mark);
        self.scopes.pop();
        self.depth -= 1;
        if let Some(sk) = self.find_escaping_skolem(&res_ty, self.depth) {
            self.diags.push(
                DiagCode::EMem008,
                self.span_of(body),
                format!(
                    "branded freeze handle/slice (Skolem({}, #{})) cannot escape its 'freeze' block",
                    sk.level, sk.brand_id
                ),
            );
            return Ty::Error;
        }
        res_ty
    }

    fn find_escaping_skolem(&self, ty: &Ty, max_level: u32) -> Option<SkolemBrand> {
        match self.infer.resolve(ty) {
            Ty::PinnedHandle { skolem, .. } | Ty::FrozenArena { skolem, .. } => {
                if skolem.level > max_level {
                    Some(skolem)
                } else {
                    None
                }
            }
            Ty::Named { args, .. } => args
                .iter()
                .find_map(|a| self.find_escaping_skolem(a, max_level)),
            Ty::Tuple(elems) => elems
                .iter()
                .find_map(|e| self.find_escaping_skolem(e, max_level)),
            _ => None,
        }
    }

    fn check_call_expr(&mut self, expr: NodeId) -> Ty {
        let idx = expr.index();
        let span = self.span_of(expr);
        let ms = self.ast.lhs[idx] as usize;
        let callee = NodeId::new(self.ast.extra_data[ms]);
        let args_s = self.ast.extra_data[ms + 1];
        let args_l = self.ast.extra_data[ms + 2];
        let arg_nodes: Vec<u32> = self.ast.extra_slice(args_s, args_l).to_vec();

        // Check method calls (e.g., `arena.insert(sink n)`, `ro.pin(let h)`, `s.spawn(fn() { ... })`)
        let mut method_receiver_path: Option<AccessPath> = None;
        let mut method_name: Option<String> = None;
        let mut receiver_ty: Option<Ty> = None;
        if self.ast.tags[callee.index()] == NodeTag::FieldExpr {
            let recv = NodeId::new(self.ast.lhs[callee.index()]);
            method_receiver_path = self.extract_path(recv);
            let recv_raw = self.synth_expr(recv);
            receiver_ty = Some(self.infer.resolve(&recv_raw));
            method_name = Some(
                self.ast
                    .token_slice(self.src, self.ast.main_tokens[callee.index()])
                    .to_owned(),
            );
        }

        // Handle mutating Arena methods (`insert`, `remove`, `with_mut`, `with2_mut`) against `freeze`!
        if let (Some(rpath), Some(mname)) = (&method_receiver_path, &method_name)
            && matches!(mname.as_str(), "insert" | "remove" | "with_mut" | "with2_mut" | "clear" | "drop")
        {
            self.check_access(rpath, AccessMode::Write, span);
        }

        let is_spawn = method_name.as_deref() == Some("spawn");
        let prev_spawn = self.spawn_span;
        if is_spawn {
            self.spawn_span = Some(span);
        }

        // Collect all call-site (mode, path) accesses and verify pairwise Law of Exclusivity!
        let mut call_accesses: Vec<(AccessMode, AccessPath, Span)> = Vec::new();
        let mut arg_tys: Vec<Ty> = Vec::new();

        for araw in &arg_nodes {
            let an = NodeId::new(*araw);
            let aspan = self.span_of(an);
            let mode_flags = self.ast.lhs[an.index()];
            let aexpr = NodeId::new(self.ast.rhs[an.index()]);
            let mode = if (mode_flags & (flags::MODE_INOUT | flags::MODE_SINK)) != 0 {
                AccessMode::Write
            } else {
                AccessMode::Read
            };

            if let Some(path) = self.extract_path(aexpr) {
                self.check_access(&path, mode, aspan);
                for (prev_mode, prev_path, prev_span) in &call_accesses {
                    if prev_path.overlaps(&path)
                        && (*prev_mode == AccessMode::Write || mode == AccessMode::Write)
                    {
                        self.diags.push_with_related(
                            DiagCode::EMem003,
                            aspan,
                            format!(
                                "exclusivity violation: overlapping access to '{}' in same call",
                                path.root
                            ),
                            *prev_span,
                            format!("first borrow of '{}' occurs here", prev_path.root),
                        );
                    }
                }
                call_accesses.push((mode, path.clone(), aspan));
            }

            let aty = self.synth_expr(aexpr);
            arg_tys.push(aty.clone());

            // Apply `sink` move transition if non-Copy!
            if (mode_flags & flags::MODE_SINK) != 0
                && let Some(path) = self.extract_path(aexpr)
                && path.segs.is_empty()
                && !self.is_copy_ty(&aty)
                && let Some(b) = self.lookup_mut(&path.root)
            {
                b.state = PlaceState::Uninit;
                b.moved_at = Some(aspan);
            }
        }

        self.spawn_span = prev_spawn;

        // Special return-type synthesis for `ro_arena.pin(let h)` -> `Option[PinnedHandle[T]@Skolem]`
        if method_name.as_deref() == Some("pin")
            && let Some(Ty::FrozenArena { elem, skolem }) = receiver_ty
        {
            return Ty::Named {
                name: "Option".into(),
                args: vec![Ty::PinnedHandle { elem, skolem }],
            };
        }

        // Special return-type synthesis for `ro_soa.col_<field>()` -> Skolem-branded `Slice` (cannot escape `freeze`!)
        if let Some(ref m) = method_name
            && m.starts_with("col_")
            && let Some(Ty::FrozenArena { elem, skolem }) = receiver_ty
        {
            return Ty::Named {
                name: "Slice".into(),
                args: vec![Ty::PinnedHandle { elem, skolem }],
            };
        }

        // Special return-type synthesis for `Option::Some(x)`
        if self.ast.tags[callee.index()] == NodeTag::PathSegExpr {
            let seg = self.ast.token_slice(self.src, self.ast.main_tokens[callee.index()]);
            if seg == "Some" && arg_tys.len() == 1 {
                return Ty::Named {
                    name: "Option".into(),
                    args: vec![arg_tys[0].clone()],
                };
            }
        }

        // Standard `.arvel.api` signature lookup
        let cname = self.ast.token_slice(self.src, self.ast.main_tokens[callee.index()]);
        if let Some(sig) = self.fn_sigs.get(cname) {
            return sig.ret_ty.clone();
        }
        self.infer.fresh_meta(self.depth)
    }

    fn resolve_field_expr_type(&mut self, expr: NodeId, span: Span) -> Ty {
        let idx = expr.index();
        let base = NodeId::new(self.ast.lhs[idx]);
        let field_name = self.ast.token_slice(self.src, self.ast.main_tokens[idx]);
        let base_raw = self.synth_expr(base);
        let base_ty = self.infer.resolve(&base_raw);
        match &base_ty {
            Ty::Named { name, .. } => {
                let short = name.rsplit("::").next().unwrap_or(name);
                if let Some(sinfo) = self.structs.get(short).or_else(|| self.structs.get(name)) {
                    if let Some(f) = sinfo.field(field_name) {
                        f.ty.clone()
                    } else {
                        self.diags.push(
                            DiagCode::ETyp003,
                            span,
                            format!("unknown field '{field_name}' on struct '{short}'"),
                        );
                        Ty::Error
                    }
                } else {
                    self.infer.fresh_meta(self.depth)
                }
            }
            Ty::I8
            | Ty::I16
            | Ty::I32
            | Ty::I64
            | Ty::Isize
            | Ty::U8
            | Ty::U16
            | Ty::U32
            | Ty::U64
            | Ty::Usize
            | Ty::F32
            | Ty::F64
            | Ty::Bool
            | Ty::Char
            | Ty::Unit => {
                self.diags.push(
                    DiagCode::ETyp003,
                    span,
                    format!("cannot access field '{field_name}' on primitive type '{base_ty:?}'"),
                );
                Ty::Error
            }
            _ => self.infer.fresh_meta(self.depth),
        }
    }

    pub fn lower_type_node(&self, node: NodeId) -> Ty {
        if !node.is_valid() {
            return Ty::Error;
        }
        let idx = node.index();
        match self.ast.tags[idx] {
            NodeTag::TypePath => {
                let ms = self.ast.lhs[idx] as usize;
                let ss = self.ast.extra_data[ms];
                let sl = self.ast.extra_data[ms + 1];
                let as_ = self.ast.extra_data[ms + 2];
                let al = self.ast.extra_data[ms + 3];
                let segs: Vec<&str> = self
                    .ast
                    .extra_slice(ss, sl)
                    .iter()
                    .map(|&t| self.ast.token_slice(self.src, arvel_base::TokenId::new(t)))
                    .collect();
                let full = segs.join("::");
                if al == 0
                    && let Some(prim) = Ty::from_primitive_name(&full)
                {
                    return prim;
                }
                let args = self
                    .ast
                    .extra_slice(as_, al)
                    .iter()
                    .map(|&a| self.lower_type_node(NodeId::new(a)))
                    .collect();
                Ty::Named { name: full, args }
            }
            NodeTag::TypeTuple => {
                let elems = self.ast.extra_slice(self.ast.lhs[idx], self.ast.rhs[idx]);
                if elems.is_empty() {
                    Ty::Unit
                } else {
                    Ty::Tuple(elems.iter().map(|&e| self.lower_type_node(NodeId::new(e))).collect())
                }
            }
            NodeTag::TypeArray => {
                let elem = self.lower_type_node(NodeId::new(self.ast.lhs[idx]));
                Ty::Array(Box::new(elem), 0)
            }
            NodeTag::TypeRawPtr => Ty::RawPtr {
                is_mut: self.ast.lhs[idx] != 0,
                inner: Box::new(self.lower_type_node(NodeId::new(self.ast.rhs[idx]))),
            },
            NodeTag::TypeFn => Ty::Fn {
                params: Vec::new(),
                ret: Box::new(Ty::Unit),
            },
            _ => Ty::Error,
        }
    }
}
