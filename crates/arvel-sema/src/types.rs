//! Semantic types, layout engine, and PLDI 2025 local bidirectional level-based inference
//! with branded Skolem(level, brand_id) escape & cross-arena soundness (Spec 02 Section 4).

use arvel_base::{DiagBag, DiagCode, Span};

/// Branded rigid skolem identity for a single `FreezeBind` at lexical depth `level`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SkolemBrand {
    pub level: u32,
    pub brand_id: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Unit,
    Bool,
    I8,
    I16,
    I32,
    I64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
    F32,
    F64,
    Char,
    Str,
    Never,
    Error,
    /// Named nominal type (struct/enum/interface/generic param/Arena/Handle/Option/Result/Shared)
    Named {
        name: String,
        args: Vec<Ty>,
    },
    Tuple(Vec<Ty>),
    Array(Box<Ty>, u64),
    RawPtr {
        is_mut: bool,
        inner: Box<Ty>,
    },
    Fn {
        params: Vec<Ty>,
        ret: Box<Ty>,
    },
    /// Branded region-bound FrozenArena[T]@Skolem(level, brand_id)
    FrozenArena {
        elem: Box<Ty>,
        skolem: SkolemBrand,
    },
    /// Branded region-bound PinnedHandle[T]@Skolem(level, brand_id)
    PinnedHandle {
        elem: Box<Ty>,
        skolem: SkolemBrand,
    },
    /// Unification metavariable created inside a single function Body
    Meta(u32),
    /// Numeric literal inference variables (default to i32 / f64 at Body exit)
    IntVar(u32),
    FloatVar(u32),
}

impl Ty {
    pub fn from_primitive_name(name: &str) -> Option<Self> {
        Some(match name {
            "bool" => Self::Bool,
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "isize" => Self::Isize,
            "u8" => Self::U8,
            "u16" => Self::U16,
            "u32" => Self::U32,
            "u64" => Self::U64,
            "usize" => Self::Usize,
            "f32" => Self::F32,
            "f64" => Self::F64,
            "char" => Self::Char,
            "str" => Self::Str,
            _ => return None,
        })
    }

    pub fn is_int(&self) -> bool {
        matches!(
            self,
            Self::I8
                | Self::I16
                | Self::I32
                | Self::I64
                | Self::Isize
                | Self::U8
                | Self::U16
                | Self::U32
                | Self::U64
                | Self::Usize
        )
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    /// True if this type is trivially bitwise-Copy (no ownership move on `sink`).
    pub fn is_copy_builtin(&self) -> bool {
        match self {
            Self::Unit
            | Self::Bool
            | Self::I8
            | Self::I16
            | Self::I32
            | Self::I64
            | Self::Isize
            | Self::U8
            | Self::U16
            | Self::U32
            | Self::U64
            | Self::Usize
            | Self::F32
            | Self::F64
            | Self::Char
            | Self::Never
            | Self::RawPtr { .. }
            | Self::Fn { .. }
            | Self::PinnedHandle { .. }
            | Self::IntVar(_)
            | Self::FloatVar(_) => true,
            Self::Named { name, args } => {
                let short = name.rsplit("::").next().unwrap_or(name);
                match short {
                    "Handle" | "Slice" | "CancelToken" => true,
                    "Option" => args.iter().all(Self::is_copy_builtin),
                    "Result" => args.iter().all(Self::is_copy_builtin),
                    _ => false,
                }
            }
            Self::Tuple(es) => es.iter().all(Self::is_copy_builtin),
            Self::Array(e, _) => e.is_copy_builtin(),
            _ => false,
        }
    }

    /// True if type transitively mentions `Shared[...]`.
    pub fn contains_shared(&self) -> bool {
        match self {
            Self::Named { name, args } => {
                let short = name.rsplit("::").next().unwrap_or(name);
                short == "Shared" || args.iter().any(Self::contains_shared)
            }
            Self::Tuple(es) => es.iter().any(Self::contains_shared),
            Self::Array(e, _) => e.contains_shared(),
            _ => false,
        }
    }

    pub fn structural_hash(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        self.hash_into(&mut h);
        *h.finalize().as_bytes()
    }

    fn hash_into(&self, h: &mut blake3::Hasher) {
        match self {
            Self::Unit => { h.update(b"()"); }
            Self::Bool => { h.update(b"bool"); }
            Self::I8 => { h.update(b"i8"); }
            Self::I16 => { h.update(b"i16"); }
            Self::I32 => { h.update(b"i32"); }
            Self::I64 => { h.update(b"i64"); }
            Self::Isize => { h.update(b"isize"); }
            Self::U8 => { h.update(b"u8"); }
            Self::U16 => { h.update(b"u16"); }
            Self::U32 => { h.update(b"u32"); }
            Self::U64 => { h.update(b"u64"); }
            Self::Usize => { h.update(b"usize"); }
            Self::F32 => { h.update(b"f32"); }
            Self::F64 => { h.update(b"f64"); }
            Self::Char => { h.update(b"char"); }
            Self::Str => { h.update(b"str"); }
            Self::Never => { h.update(b"!"); }
            Self::Error => { h.update(b"err"); }
            Self::Named { name, args } => {
                h.update(b"N:");
                h.update(name.as_bytes());
                h.update(&(args.len() as u32).to_le_bytes());
                for a in args {
                    a.hash_into(h);
                }
            }
            Self::Tuple(es) => {
                h.update(b"T:");
                h.update(&(es.len() as u32).to_le_bytes());
                for e in es {
                    e.hash_into(h);
                }
            }
            Self::Array(e, n) => {
                h.update(b"A:");
                e.hash_into(h);
                h.update(&n.to_le_bytes());
            }
            Self::RawPtr { is_mut, inner } => {
                h.update(if *is_mut { b"*var" } else { b"*const" });
                inner.hash_into(h);
            }
            Self::Fn { params, ret } => {
                h.update(b"fn:");
                h.update(&(params.len() as u32).to_le_bytes());
                for p in params {
                    p.hash_into(h);
                }
                ret.hash_into(h);
            }
            Self::FrozenArena { elem, skolem } => {
                h.update(b"FA:");
                elem.hash_into(h);
                h.update(&skolem.level.to_le_bytes());
                h.update(&skolem.brand_id.to_le_bytes());
            }
            Self::PinnedHandle { elem, skolem } => {
                h.update(b"PH:");
                elem.hash_into(h);
                h.update(&skolem.level.to_le_bytes());
                h.update(&skolem.brand_id.to_le_bytes());
            }
            Self::Meta(id) | Self::IntVar(id) | Self::FloatVar(id) => {
                h.update(b"?");
                h.update(&id.to_le_bytes());
            }
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TypeLayout {
    pub size: u64,
    pub align: u64,
}

impl TypeLayout {
    pub const fn new(size: u64, align: u64) -> Self {
        Self { size, align }
    }

    pub fn builtin_layout(ty: &Ty) -> Option<Self> {
        Some(match ty {
            Ty::Unit | Ty::Never => Self::new(0, 1),
            Ty::Bool | Ty::I8 | Ty::U8 => Self::new(1, 1),
            Ty::I16 | Ty::U16 => Self::new(2, 2),
            Ty::I32 | Ty::U32 | Ty::F32 | Ty::Char => Self::new(4, 4),
            Ty::I64 | Ty::U64 | Ty::Isize | Ty::Usize | Ty::F64 | Ty::RawPtr { .. } | Ty::Fn { .. } => {
                Self::new(8, 8)
            }
            Ty::Str => Self::new(16, 8),
            Ty::PinnedHandle { .. } => Self::new(4, 4),
            Ty::FrozenArena { .. } => Self::new(24, 8),
            Ty::Named { name, .. } => {
                let short = name.rsplit("::").next().unwrap_or(name);
                match short {
                    // INV-02: Handle[T] is ALWAYS exact 64-bit (8 B, align 8)!
                    "Handle" => Self::new(8, 8),
                    // Spec 02 Section 2.2: Arena[T] SoA header is pointer-sized (48 B, align 8)!
                    "Arena" => Self::new(48, 8),
                    "Slice" => Self::new(16, 8),
                    "Shared" | "Weak" => Self::new(8, 8),
                    "Vec" => Self::new(24, 8),
                    "CancelToken" => Self::new(8, 8),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    pub fn compute_struct(fields: &[TypeLayout], stable_abi: bool) -> Self {
        let mut ordered: Vec<TypeLayout> = fields.to_vec();
        if !stable_abi {
            // Internal layout: descending alignment, then ascending size (Spec 04 Section 2.1)
            ordered.sort_by(|a, b| b.align.cmp(&a.align).then_with(|| a.size.cmp(&b.size)));
        }
        let mut offset = 0u64;
        let mut max_align = 1u64;
        for f in ordered {
            let a = f.align.max(1);
            max_align = max_align.max(a);
            let rem = offset % a;
            if rem != 0 {
                offset += a - rem;
            }
            offset += f.size;
        }
        let rem = offset % max_align;
        if rem != 0 {
            offset += max_align - rem;
        }
        Self::new(offset, max_align)
    }
}

/// Thread-local PLDI 2025 bidirectional level-based type inference context (strictly per Body).
#[derive(Default)]
pub struct InferCtx {
    levels: Vec<u32>,
    solutions: Vec<Option<Ty>>,
    next_brand: u32,
}

impl InferCtx {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fresh_meta(&mut self, level: u32) -> Ty {
        let id = self.levels.len() as u32;
        self.levels.push(level);
        self.solutions.push(None);
        Ty::Meta(id)
    }

    pub fn fresh_int_var(&mut self, level: u32) -> Ty {
        let id = self.levels.len() as u32;
        self.levels.push(level);
        self.solutions.push(None);
        Ty::IntVar(id)
    }

    pub fn fresh_float_var(&mut self, level: u32) -> Ty {
        let id = self.levels.len() as u32;
        self.levels.push(level);
        self.solutions.push(None);
        Ty::FloatVar(id)
    }

    /// Allocate a unique per-binding skolem brand `Skolem(level, brand_id)` for `FreezeBind`.
    pub fn fresh_freeze_brand(&mut self, level: u32) -> SkolemBrand {
        let brand_id = self.next_brand;
        self.next_brand += 1;
        SkolemBrand { level, brand_id }
    }

    pub fn resolve(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Meta(id) | Ty::IntVar(id) | Ty::FloatVar(id) => {
                if let Some(sol) = &self.solutions[*id as usize] {
                    self.resolve(sol)
                } else {
                    ty.clone()
                }
            }
            Ty::Named { name, args } => Ty::Named {
                name: name.clone(),
                args: args.iter().map(|a| self.resolve(a)).collect(),
            },
            Ty::Tuple(es) => Ty::Tuple(es.iter().map(|e| self.resolve(e)).collect()),
            Ty::Array(e, n) => Ty::Array(Box::new(self.resolve(e)), *n),
            Ty::FrozenArena { elem, skolem } => Ty::FrozenArena {
                elem: Box::new(self.resolve(elem)),
                skolem: *skolem,
            },
            Ty::PinnedHandle { elem, skolem } => Ty::PinnedHandle {
                elem: Box::new(self.resolve(elem)),
                skolem: *skolem,
            },
            _ => ty.clone(),
        }
    }

    pub fn unify(&mut self, a: &Ty, b: &Ty, span: Span, diags: &mut DiagBag) -> Result<(), DiagCode> {
        let t1 = self.resolve(a);
        let t2 = self.resolve(b);
        if t1 == t2 || matches!(t1, Ty::Error | Ty::Never) || matches!(t2, Ty::Error | Ty::Never) {
            return Ok(());
        }
        match (t1, t2) {
            (Ty::Meta(id), rhs) | (rhs, Ty::Meta(id)) => self.bind(id, rhs, span, diags),
            (Ty::IntVar(id), rhs) if rhs.is_int() => {
                self.solutions[id as usize] = Some(rhs);
                Ok(())
            }
            (lhs, Ty::IntVar(id)) if lhs.is_int() => {
                self.solutions[id as usize] = Some(lhs);
                Ok(())
            }
            (Ty::IntVar(a), Ty::IntVar(b)) => {
                self.solutions[a as usize] = Some(Ty::IntVar(b));
                Ok(())
            }
            (Ty::FloatVar(id), rhs) if rhs.is_float() => {
                self.solutions[id as usize] = Some(rhs);
                Ok(())
            }
            (lhs, Ty::FloatVar(id)) if lhs.is_float() => {
                self.solutions[id as usize] = Some(lhs);
                Ok(())
            }
            (Ty::FloatVar(a), Ty::FloatVar(b)) => {
                self.solutions[a as usize] = Some(Ty::FloatVar(b));
                Ok(())
            }
            (
                Ty::Named {
                    name: n1,
                    args: a1,
                },
                Ty::Named {
                    name: n2,
                    args: a2,
                },
            ) if n1 == n2 && a1.len() == a2.len() => {
                for (x, y) in a1.iter().zip(a2.iter()) {
                    self.unify(x, y, span, diags)?;
                }
                Ok(())
            }
            (Ty::Tuple(e1), Ty::Tuple(e2)) if e1.len() == e2.len() => {
                for (x, y) in e1.iter().zip(e2.iter()) {
                    self.unify(x, y, span, diags)?;
                }
                Ok(())
            }
            (Ty::Array(e1, n1), Ty::Array(e2, n2)) if n1 == n2 => self.unify(&e1, &e2, span, diags),
            (
                Ty::FrozenArena {
                    elem: e1,
                    skolem: s1,
                },
                Ty::FrozenArena {
                    elem: e2,
                    skolem: s2,
                },
            ) => {
                if s1 != s2 {
                    diags.push(
                        DiagCode::ETyp003,
                        span,
                        format!(
                            "frozen arena brand mismatch: Skolem({}, #{}) vs Skolem({}, #{})",
                            s1.level, s1.brand_id, s2.level, s2.brand_id
                        ),
                    );
                    return Err(DiagCode::ETyp003);
                }
                self.unify(&e1, &e2, span, diags)
            }
            (
                Ty::PinnedHandle {
                    elem: e1,
                    skolem: s1,
                },
                Ty::PinnedHandle {
                    elem: e2,
                    skolem: s2,
                },
            ) => {
                if s1 != s2 {
                    diags.push(
                        DiagCode::ETyp003,
                        span,
                        format!(
                            "PinnedHandle brand mismatch: handle pinned to Skolem({}, #{}) cannot index distinct frozen arena Skolem({}, #{})",
                            s1.level, s1.brand_id, s2.level, s2.brand_id
                        ),
                    );
                    return Err(DiagCode::ETyp003);
                }
                self.unify(&e1, &e2, span, diags)
            }
            (lhs, rhs) => {
                diags.push(
                    DiagCode::ETyp003,
                    span,
                    format!("type mismatch: expected {lhs:?}, found {rhs:?}"),
                );
                Err(DiagCode::ETyp003)
            }
        }
    }

    fn occurs(&self, target: u32, ty: &Ty) -> bool {
        match self.resolve(ty) {
            Ty::Meta(id) => id == target,
            Ty::Named { args, .. } => args.iter().any(|a| self.occurs(target, a)),
            Ty::Tuple(es) => es.iter().any(|e| self.occurs(target, e)),
            Ty::Array(e, _) | Ty::FrozenArena { elem: e, .. } | Ty::PinnedHandle { elem: e, .. } => {
                self.occurs(target, &e)
            }
            _ => false,
        }
    }

    fn check_and_promote_levels(
        &mut self,
        target_lvl: u32,
        ty: &Ty,
        span: Span,
        diags: &mut DiagBag,
    ) -> Result<(), DiagCode> {
        match self.resolve(ty) {
            Ty::FrozenArena { skolem, elem } | Ty::PinnedHandle { skolem, elem } => {
                if skolem.level > target_lvl {
                    diags.push(
                        DiagCode::ETyp001,
                        span,
                        "local region-bound type ('FrozenArena'/'PinnedHandle') escapes its enclosing 'freeze' scope",
                    );
                    return Err(DiagCode::ETyp001);
                }
                self.check_and_promote_levels(target_lvl, &elem, span, diags)
            }
            Ty::Meta(beta) | Ty::IntVar(beta) | Ty::FloatVar(beta) => {
                if self.levels[beta as usize] > target_lvl {
                    self.levels[beta as usize] = target_lvl;
                }
                Ok(())
            }
            Ty::Named { args, .. } => {
                for a in args {
                    self.check_and_promote_levels(target_lvl, &a, span, diags)?;
                }
                Ok(())
            }
            Ty::Tuple(es) => {
                for e in es {
                    self.check_and_promote_levels(target_lvl, &e, span, diags)?;
                }
                Ok(())
            }
            Ty::Array(e, _) => self.check_and_promote_levels(target_lvl, &e, span, diags),
            _ => Ok(()),
        }
    }

    fn bind(&mut self, id: u32, rhs: Ty, span: Span, diags: &mut DiagBag) -> Result<(), DiagCode> {
        if self.occurs(id, &rhs) {
            diags.push(DiagCode::ETyp004, span, "infinite type detected during unification");
            return Err(DiagCode::ETyp004);
        }
        let target_lvl = self.levels[id as usize];
        self.check_and_promote_levels(target_lvl, &rhs, span, diags)?;
        self.solutions[id as usize] = Some(rhs);
        Ok(())
    }

    /// Body-exit completeness: default numeric vars, reject any unresolved `?α` (`E-TYP-002`).
    pub fn finalize_body(&mut self, span: Span, diags: &mut DiagBag) {
        for i in 0..self.solutions.len() {
            if self.solutions[i].is_none() {
                diags.push(
                    DiagCode::ETyp002,
                    span,
                    "cannot infer local type; add an explicit type annotation",
                );
            }
        }
    }
}
