//! Pointer-free 16 B/inst Structure-of-Arrays (SoA) `AirBody` (Spec 03 Section 1.4).
//! Zero `undef` values: unreachable/uninitialized paths emit `AirOp::UnreachableTrap` (`INV-10`).

use arvel_base::{AirInstId as InstId, TypeId, prim};

/// Exact per-instruction byte budget in `AirBody` SoA arrays:
/// `ops (1) + flags (1) + types (4) + lhs (4) + rhs (4) + blocks (2) = 16 B`.
pub const AIR_INST_BYTES: usize = 16;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct BlockId(pub u16);

impl BlockId {
    pub const ENTRY: Self = Self(0);
    pub const NONE: Self = Self(u16::MAX);

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Explicit arithmetic / FP / atomic mode flags packed into 1 byte per instruction.
pub mod air_flags {
    pub const ARITH_TRAP: u8 = 0; // Default checked arithmetic (INV-10)
    pub const ARITH_WRAP: u8 = 1; // Explicit wrapping arithmetic
    pub const ARITH_SAT: u8 = 2;  // Explicit saturating arithmetic
    pub const FP_STRICT: u8 = 0;  // Strict IEEE-754 (no implicit contraction)
    pub const ATOMIC_RELAXED: u8 = 1;
    pub const ATOMIC_ACQUIRE: u8 = 2;
    pub const ATOMIC_RELEASE: u8 = 3;
    pub const ATOMIC_ACQ_REL: u8 = 4;
    pub const ATOMIC_SEQ_CST: u8 = 5;
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct AirFlags(pub u8);

impl AirFlags {
    pub const DEFAULT_TRAP: Self = Self(air_flags::ARITH_TRAP);
    pub const WRAP: Self = Self(air_flags::ARITH_WRAP);
    pub const SAT: Self = Self(air_flags::ARITH_SAT);
    pub const FP_STRICT: Self = Self(air_flags::FP_STRICT);
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AirOp {
    Nop = 0,
    ConstInt = 1,
    ConstFloat = 2,
    ConstBool = 3,
    Param = 4,

    // Explicit integer arithmetic (mode in `flags`: trap/wrap/sat)
    Add = 10,
    Sub = 11,
    Mul = 12,
    Div = 13,
    Rem = 14,
    BitAnd = 15,
    BitOr = 16,
    BitXor = 17,
    Shl = 18,
    Shr = 19,
    Neg = 20,

    // Strict IEEE-754 floating-point
    FAdd = 25,
    FSub = 26,
    FMul = 27,
    FDiv = 28,
    Fma = 29,
    FMin = 30,
    FMax = 31,
    CanonNan = 32,
    FSqrt = 33,
    FNeg = 34,
    Sitofp = 35,
    Fptosi = 36,
    FpExt = 37,
    FpTrunc = 38,
    BitcastToI64 = 39,
    BitcastFromI64 = 46,

    // Comparisons
    CmpEq = 40,
    CmpNe = 41,
    CmpLt = 42,
    CmpLe = 43,
    CmpGt = 44,
    CmpGe = 45,

    // Memory & Projections (MVS)
    Alloca = 50,
    Load = 51,
    Store = 52,
    FieldPtr = 53,
    FreezeUninit = 54,
    PtrToInt = 55,
    IntToPtr = 56,
    ConstStr = 57,
    FnAddr = 58,

    // Built-in 64-bit Generational Arena
    ArenaNew = 60,
    ArenaInsert = 61,
    ArenaRemove = 62,
    ArenaGetChecked = 63,
    ArenaPin = 64,
    ArenaGetPinned = 65,

    // Calls & Control Flow
    Call = 70,
    CallWitness = 71,
    Phi = 72,
    Br = 73,
    CondBr = 74,
    Ret = 75,

    // Deterministic traps (ZERO `undef` in AIR)
    UnreachableTrap = 80,
}

#[derive(Clone, Debug)]
pub struct BasicBlock {
    pub id: BlockId,
    pub preds: Vec<BlockId>,
    pub sealed: bool,
    pub terminated: bool,
}

impl BasicBlock {
    pub fn new(id: BlockId) -> Self {
        Self {
            id,
            preds: Vec::new(),
            sealed: false,
            terminated: false,
        }
    }
}

/// Debug-info local variable / parameter record (side pool — zero bloat on 16B/inst SoA).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AirDebugLocal {
    pub name: String,
    pub line: u32,
    /// `0` for local variable, `1..=N` for 1-based function parameter index.
    pub param_idx: u32,
    /// SSA `InstId` producing the initial/assigned value.
    pub val_inst: u32,
}

/// Extracted struct layout for source-level multi-word aggregate lowering (`V3-BATCH-2` Step 0a).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructLayoutInfo {
    pub name: String,
    /// `(field_name, byte_offset)`
    pub fields: Vec<(String, u64)>,
    /// `(field_name, field_type_name)` for `@soa struct` column typing & native float field access
    pub field_types: Vec<(String, String)>,
    pub is_soa: bool,
    pub size_bytes: u64,
    pub align_bytes: u64,
}

/// Extracted tagged enum layout (`[tag: i64 @ 0, p0: i64 @ 8, ...]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumLayoutInfo {
    pub name: String,
    /// `(variant_name, tag_i64, payload_field_count)`
    pub variants: Vec<(String, i64, usize)>,
    pub size_bytes: u64,
}

/// Lightweight type environment extracted from `.arvel.api` + `.arvel.impl` ASTs for lowering.
#[derive(Clone, Debug, Default)]
pub struct LowerTypeEnv {
    pub structs: rustc_hash::FxHashMap<String, StructLayoutInfo>,
    pub enums: rustc_hash::FxHashMap<String, EnumLayoutInfo>,
    /// Variant name -> `(enum_name, tag_i64, payload_count)` for unqualified/qualified lookup.
    pub variant_tags: rustc_hash::FxHashMap<String, (String, i64, usize)>,
    /// Top-level `const` integer values.
    pub consts: rustc_hash::FxHashMap<String, i64>,
    /// Functions returning multi-word structs/enums -> `sret` byte size.
    pub sret_fns: rustc_hash::FxHashMap<String, u64>,
    /// Known top-level function names (for first-class function-address lowering `FnAddr`).
    pub fn_names: rustc_hash::FxHashSet<String>,
    /// Known top-level function return scalar types (`f64`, `f32`, `bool`, `i64`).
    pub fn_ret_types: rustc_hash::FxHashMap<String, TypeId>,
}

impl LowerTypeEnv {
    pub fn with_builtins() -> Self {
        let mut env = Self::default();
        // Built-in `Option` (`None = 0`, `Some(v) = 1`) and `Result` (`Ok(v) = 0`, `Err(e) = 1`)
        env.enums.insert(
            "Option".into(),
            EnumLayoutInfo {
                name: "Option".into(),
                variants: vec![("None".into(), 0, 0), ("Some".into(), 1, 1)],
                size_bytes: 16,
            },
        );
        env.variant_tags.insert("None".into(), ("Option".into(), 0, 0));
        env.variant_tags.insert("Some".into(), ("Option".into(), 1, 1));
        env.variant_tags.insert("Option::None".into(), ("Option".into(), 0, 0));
        env.variant_tags.insert("Option::Some".into(), ("Option".into(), 1, 1));

        env.enums.insert(
            "Result".into(),
            EnumLayoutInfo {
                name: "Result".into(),
                variants: vec![("Ok".into(), 0, 1), ("Err".into(), 1, 1)],
                size_bytes: 16,
            },
        );
        env.variant_tags.insert("Ok".into(), ("Result".into(), 0, 1));
        env.variant_tags.insert("Err".into(), ("Result".into(), 1, 1));
        env.variant_tags.insert("Result::Ok".into(), ("Result".into(), 0, 1));
        env.variant_tags.insert("Result::Err".into(), ("Result".into(), 1, 1));

        // Built-in `Slice` (`{ ptr: i64 @ 0, len: i64 @ 8 }`)
        env.structs.insert(
            "Slice".into(),
            StructLayoutInfo {
                name: "Slice".into(),
                fields: vec![("ptr".into(), 0), ("len".into(), 8)],
                field_types: vec![("ptr".into(), "i64".into()), ("len".into(), "i64".into())],
                is_soa: false,
                size_bytes: 16,
                align_bytes: 8,
            },
        );
        env
    }

    pub fn field_offset(&self, struct_name: Option<&str>, field_name: &str) -> Option<u64> {
        if let Some(sn) = struct_name
            && let Some(st) = self.structs.get(sn)
            && let Some((_, off)) = st.fields.iter().find(|(f, _)| f == field_name)
        {
            return Some(*off);
        }
        // Fallback: unique field name match across known structs
        let mut found: Option<u64> = None;
        for st in self.structs.values() {
            if let Some((_, off)) = st.fields.iter().find(|(f, _)| f == field_name) {
                if found.is_some() && found != Some(*off) {
                    return found;
                }
                found = Some(*off);
            }
        }
        found
    }

    pub fn aggregate_size(&self, type_name: &str) -> Option<u64> {
        if let Some(st) = self.structs.get(type_name) {
            return Some(st.size_bytes);
        }
        if let Some(en) = self.enums.get(type_name) {
            return Some(en.size_bytes);
        }
        None
    }

    /// Extract struct layouts, enum layouts, const values, and `sret` return sizes from a parsed AST.
    pub fn ingest_ast(&mut self, ast: &arvel_syntax::Ast, src: &str) {
        self.ingest_types(ast, src);
        self.ingest_fn_srets(ast, src);
    }

    /// Pass 1: Extract struct layouts, enum layouts, and const integer values.
    pub fn ingest_types(&mut self, ast: &arvel_syntax::Ast, src: &str) {
        use arvel_base::NodeId;
        use arvel_syntax::NodeTag;

        if !ast.root.is_valid() {
            return;
        }
        let meta_s = ast.lhs[ast.root.index()] as usize;
        if meta_s + 5 > ast.extra_data.len() {
            return;
        }
        let items: Vec<u32> = ast
            .extra_slice(ast.extra_data[meta_s + 3], ast.extra_data[meta_s + 4])
            .to_vec();

        for raw in &items {
            let nid = NodeId::new(*raw);
            let idx = nid.index();
            match ast.tags[idx] {
                NodeTag::StructDecl => {
                    let sname = ast.token_slice(src, ast.main_tokens[idx]).to_owned();
                    let ms = ast.lhs[idx] as usize;
                    let item_flags = ast.extra_data[ms];
                    let packed = item_flags & arvel_syntax::flags::HAS_PACKED != 0;
                    let is_soa = (item_flags & arvel_syntax::flags::HAS_SOA) != 0;
                    let fslice = ast.extra_slice(ast.extra_data[ms + 5], ast.extra_data[ms + 6]);
                    let mut fields = Vec::with_capacity(fslice.len());
                    let mut field_types = Vec::with_capacity(fslice.len());
                    let mut offset = 0u64;
                    for &fraw in fslice {
                        let fnid = NodeId::new(fraw);
                        let fname = ast.token_slice(src, ast.main_tokens[fnid.index()]).to_owned();
                        let fty_node = NodeId::new(ast.rhs[fnid.index()]);
                        let fty_name = if fty_node.is_valid()
                            && ast.tags[fty_node.index()] == NodeTag::TypePath
                        {
                            ast.token_slice(src, ast.main_tokens[fty_node.index()]).to_owned()
                        } else {
                            "i64".to_owned()
                        };
                        fields.push((fname.clone(), offset));
                        field_types.push((fname, fty_name));
                        offset += if packed {
                            match field_types.last().unwrap().1.as_str() {
                                "u8" | "i8" => 1,
                                "u16" | "i16" => 2,
                                "u32" | "i32" => 4,
                                _ => 8,
                            }
                        } else { 8 };
                    }
                    // Round up private temporaries for the word-based sret copy.
                    let size_bytes = offset.max(8).next_multiple_of(8);
                    self.structs.insert(
                        sname.clone(),
                        StructLayoutInfo {
                            name: sname,
                            fields,
                            field_types,
                            is_soa,
                            size_bytes,
                            align_bytes: if packed { 1 } else { 8 },
                        },
                    );
                }
                NodeTag::EnumDecl => {
                    let ename = ast.token_slice(src, ast.main_tokens[idx]).to_owned();
                    let ms = ast.lhs[idx] as usize;
                    let vslice = ast.extra_slice(ast.extra_data[ms + 5], ast.extra_data[ms + 6]);
                    let mut variants = Vec::with_capacity(vslice.len());
                    let mut max_payload = 0usize;
                    for (vi, &vraw) in vslice.iter().enumerate() {
                        let vnid = NodeId::new(vraw);
                        let vname = ast.token_slice(src, ast.main_tokens[vnid.index()]).to_owned();
                        let pcount = ast.rhs[vnid.index()] as usize;
                        max_payload = max_payload.max(pcount);
                        let tag = vi as i64;
                        self.variant_tags
                            .insert(vname.clone(), (ename.clone(), tag, pcount));
                        self.variant_tags
                            .insert(format!("{ename}::{vname}"), (ename.clone(), tag, pcount));
                        variants.push((vname, tag, pcount));
                    }
                    let size_bytes = ((1 + max_payload) as u64) * 8;
                    self.enums.insert(
                        ename.clone(),
                        EnumLayoutInfo {
                            name: ename,
                            variants,
                            size_bytes,
                        },
                    );
                }
                NodeTag::ConstDecl => {
                    let cname = ast.token_slice(src, ast.main_tokens[idx]).to_owned();
                    let ms = ast.lhs[idx] as usize;
                    let expr_n = NodeId::new(ast.extra_data[ms + 2]);
                    if expr_n.is_valid() && ast.tags[expr_n.index()] == NodeTag::LitInt {
                        let txt = ast.token_slice(src, ast.main_tokens[expr_n.index()]).replace('_', "");
                        let val = if let Some(hex) = txt.strip_prefix("0x") {
                            i64::from_str_radix(hex, 16).unwrap_or(0)
                        } else {
                            txt.parse::<i64>().unwrap_or(0)
                        };
                        self.consts.insert(cname, val);
                    }
                }
                _ => {}
            }
        }
    }

    /// Pass 2: Register `sret` return sizes for all functions returning structs/enums/Option/Result/Slice.
    pub fn ingest_fn_srets(&mut self, ast: &arvel_syntax::Ast, src: &str) {
        use arvel_base::NodeId;
        use arvel_syntax::NodeTag;

        if !ast.root.is_valid() {
            return;
        }
        let meta_s = ast.lhs[ast.root.index()] as usize;
        if meta_s + 5 > ast.extra_data.len() {
            return;
        }
        let items: Vec<u32> = ast
            .extra_slice(ast.extra_data[meta_s + 3], ast.extra_data[meta_s + 4])
            .to_vec();

        for raw in &items {
            let nid = NodeId::new(*raw);
            let idx = nid.index();
            if ast.tags[idx] == NodeTag::FnDecl {
                let fname = ast.token_slice(src, ast.main_tokens[idx]).to_owned();
                self.fn_names.insert(fname.clone());
                let ms = ast.lhs[idx] as usize;
                let sig_node = NodeId::new(ast.extra_data[ms + 3]);
                if sig_node.is_valid() {
                    let sms = ast.lhs[sig_node.index()] as usize;
                    let ret_node = NodeId::new(ast.extra_data[sms + 5]);
                    if ret_node.is_valid() && ast.tags[ret_node.index()] == NodeTag::TypePath {
                        let rname = ast.token_slice(src, ast.main_tokens[ret_node.index()]);
                        if rname == "f64" {
                            self.fn_ret_types.insert(fname.clone(), prim::F64);
                        } else if rname == "f32" {
                            self.fn_ret_types.insert(fname.clone(), prim::F32);
                        } else if rname == "bool" {
                            self.fn_ret_types.insert(fname.clone(), prim::BOOL);
                        }
                        if let Some(sz) = self.aggregate_size(rname) {
                            self.sret_fns.insert(fname, sz);
                        }
                    }
                }
            }
        }
    }
}

/// Structure-of-Arrays (SoA) SSA Function Body (16 B/inst).
#[derive(Clone, Debug)]
pub struct AirBody {
    pub name: String,
    pub is_generic: bool,
    pub is_specialize: bool,

    // 16 B/inst parallel SoA arrays:
    pub ops: Vec<AirOp>,      // 1 B
    pub flags: Vec<u8>,       // 1 B
    pub types: Vec<TypeId>,   // 4 B
    pub lhs: Vec<u32>,        // 4 B
    pub rhs: Vec<u32>,        // 4 B
    pub blocks: Vec<BlockId>, // 2 B

    // Side pools for 64-bit constants, extra operands (Phi/Call args), string literals, and debug locals
    pub int_consts: Vec<i64>,
    pub float_consts: Vec<f64>,
    pub extra_u32: Vec<u32>,
    pub symbols: Vec<String>,
    pub str_lits: Vec<Vec<u8>>,
    pub cfg_blocks: Vec<BasicBlock>,
    pub debug_fn_line: u32,
    pub debug_locals: Vec<AirDebugLocal>,
}

impl AirBody {
    pub fn new(name: impl Into<String>) -> Self {
        let mut cfg_blocks = Vec::new();
        let mut entry = BasicBlock::new(BlockId::ENTRY);
        entry.sealed = true;
        cfg_blocks.push(entry);
        Self {
            name: name.into(),
            is_generic: false,
            is_specialize: false,
            ops: Vec::new(),
            flags: Vec::new(),
            types: Vec::new(),
            lhs: Vec::new(),
            rhs: Vec::new(),
            blocks: Vec::new(),
            int_consts: Vec::new(),
            float_consts: Vec::new(),
            extra_u32: Vec::new(),
            symbols: Vec::new(),
            str_lits: Vec::new(),
            cfg_blocks,
            debug_fn_line: 1,
            debug_locals: Vec::new(),
        }
    }

    pub fn push_str_lit(&mut self, bytes: Vec<u8>, block: BlockId) -> InstId {
        let idx = self.str_lits.len() as u32;
        self.str_lits.push(bytes);
        self.push_inst(AirOp::ConstStr, 0, prim::I64, idx, 0, block)
    }

    pub fn push_fn_addr(&mut self, name: String, block: BlockId) -> InstId {
        let idx = self.symbols.len() as u32;
        self.symbols.push(name);
        self.push_inst(AirOp::FnAddr, 0, prim::I64, idx, 0, block)
    }

    #[inline]
    pub fn inst_count(&self) -> usize {
        self.ops.len()
    }

    #[inline]
    pub fn soa_bytes_per_inst() -> usize {
        std::mem::size_of::<AirOp>()
            + std::mem::size_of::<u8>()
            + std::mem::size_of::<TypeId>()
            + std::mem::size_of::<u32>()
            + std::mem::size_of::<u32>()
            + std::mem::size_of::<BlockId>()
    }

    pub fn push_inst(
        &mut self,
        op: AirOp,
        flags: u8,
        ty: TypeId,
        lhs: u32,
        rhs: u32,
        block: BlockId,
    ) -> InstId {
        let id = InstId::new(self.ops.len() as u32);
        self.ops.push(op);
        self.flags.push(flags);
        self.types.push(ty);
        self.lhs.push(lhs);
        self.rhs.push(rhs);
        self.blocks.push(block);
        id
    }

    pub fn push_int_const(&mut self, v: i64, ty: TypeId, block: BlockId) -> InstId {
        let idx = self.int_consts.len() as u32;
        self.int_consts.push(v);
        self.push_inst(AirOp::ConstInt, 0, ty, idx, 0, block)
    }

    pub fn push_float_const(&mut self, v: f64, ty: TypeId, block: BlockId) -> InstId {
        let idx = self.float_consts.len() as u32;
        self.float_consts.push(v);
        self.push_inst(AirOp::ConstFloat, air_flags::FP_STRICT, ty, idx, 0, block)
    }

    pub fn push_bool_const(&mut self, v: bool, block: BlockId) -> InstId {
        self.push_inst(
            AirOp::ConstBool,
            0,
            prim::BOOL,
            u32::from(v),
            0,
            block,
        )
    }

    pub fn push_symbol(&mut self, sym: impl Into<String>) -> u32 {
        let s = sym.into();
        if let Some(pos) = self.symbols.iter().position(|x| x == &s) {
            return pos as u32;
        }
        let id = self.symbols.len() as u32;
        self.symbols.push(s);
        id
    }

    pub fn new_block(&mut self) -> BlockId {
        let id = BlockId(self.cfg_blocks.len() as u16);
        self.cfg_blocks.push(BasicBlock::new(id));
        id
    }

    pub fn add_pred(&mut self, target: BlockId, pred: BlockId) {
        let preds = &mut self.cfg_blocks[target.index()].preds;
        if !preds.contains(&pred) {
            preds.push(pred);
        }
    }

    pub fn live_phi_count(&self) -> usize {
        self.ops.iter().filter(|&&op| op == AirOp::Phi).count()
    }

    pub fn deterministic_hash(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(b"AIR_BODY");
        h.update(self.name.as_bytes());
        for i in 0..self.ops.len() {
            h.update(&[self.ops[i] as u8, self.flags[i]]);
            h.update(&self.types[i].0.to_le_bytes());
            h.update(&self.lhs[i].to_le_bytes());
            h.update(&self.rhs[i].to_le_bytes());
            h.update(&self.blocks[i].0.to_le_bytes());
        }
        for &c in &self.int_consts {
            h.update(&c.to_le_bytes());
        }
        for &f in &self.float_consts {
            h.update(&f.to_bits().to_le_bytes());
        }
        *h.finalize().as_bytes()
    }
}
