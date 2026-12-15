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

    // Side pools for 64-bit constants, extra operands (Phi/Call args), and string names
    pub int_consts: Vec<i64>,
    pub float_consts: Vec<f64>,
    pub extra_u32: Vec<u32>,
    pub symbols: Vec<String>,
    pub cfg_blocks: Vec<BasicBlock>,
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
            cfg_blocks,
        }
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
