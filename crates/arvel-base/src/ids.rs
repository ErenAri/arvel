//! Pointer-free 32-bit index newtypes, sentinels, and pre-interned primitive IDs (INV-07).

/// Absent optional 32-bit index sentinel.
pub const NONE: u32 = u32::MAX;
/// Poison 32-bit index sentinel for non-cascading error recovery.
pub const ERROR: u32 = u32::MAX - 1;

macro_rules! define_id {
    ($name:ident, $doc:expr) => {
        #[doc = $doc]
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(transparent)]
        pub struct $name(pub u32);

        impl $name {
            pub const NONE: Self = Self(NONE);
            pub const ERROR: Self = Self(ERROR);

            #[inline]
            pub const fn new(raw: u32) -> Self {
                Self(raw)
            }

            #[inline]
            pub const fn is_none(self) -> bool {
                self.0 == NONE
            }

            #[inline]
            pub const fn is_error(self) -> bool {
                self.0 == ERROR
            }

            #[inline]
            pub const fn is_valid(self) -> bool {
                self.0 < ERROR
            }

            #[inline]
            pub const fn index(self) -> usize {
                self.0 as usize
            }
        }
    };
}

define_id!(TokenId, "Index into per-file SoA TokenList (5 B/token).");
define_id!(NodeId, "Index into per-file SoA Ast (13 B/node).");
define_id!(ZirInstId, "Index into per-file flat POD Zir (9 B/inst).");
define_id!(AirInstId, "Index into per-Body SoA AirBody (16 B/inst).");
define_id!(
    InternId,
    "Bit 31: 0=Global [shard:7 | slot:24], 1=WorkerLocal [local:31]."
);
define_id!(DeclId, "Module-scoped declaration index.");
define_id!(FileId, "Source file index in workspace.");
define_id!(ModId, "Logical module index.");
define_id!(BlockId, "Basic block index inside a Body.");
define_id!(SpecificId, "Release specialization overlay index.");
define_id!(ExtraIdx, "Offset into flat u32 overflow slab.");

pub type TypeId = InternId;
pub type NameId = InternId;
pub type ConstId = InternId;

impl InternId {
    pub const LOCAL_BIT: u32 = 1 << 31;
    pub const SHARD_SHIFT: u32 = 24;
    pub const SHARD_MASK: u32 = 0x7F;
    pub const SLOT_MASK: u32 = 0x00FF_FFFF;

    #[inline]
    pub const fn from_global(shard: u8, slot: u32) -> Self {
        debug_assert!(shard < 128);
        debug_assert!(slot <= Self::SLOT_MASK);
        Self(((shard as u32) << Self::SHARD_SHIFT) | (slot & Self::SLOT_MASK))
    }

    #[inline]
    pub const fn from_local(slot: u32) -> Self {
        Self(Self::LOCAL_BIT | (slot & !Self::LOCAL_BIT))
    }

    #[inline]
    pub const fn is_local(self) -> bool {
        (self.0 & Self::LOCAL_BIT) != 0
    }

    #[inline]
    pub const fn shard(self) -> usize {
        ((self.0 >> Self::SHARD_SHIFT) & Self::SHARD_MASK) as usize
    }

    #[inline]
    pub const fn slot(self) -> usize {
        (self.0 & Self::SLOT_MASK) as usize
    }

    #[inline]
    pub const fn is_primitive(self) -> bool {
        !self.is_local() && self.0 < 32
    }
}

/// Pre-interned primitive TypeIds in Shard 0 (indices 0..31).
pub mod prim {
    use super::TypeId;

    pub const UNIT: TypeId = TypeId::from_global(0, 0);
    pub const BOOL: TypeId = TypeId::from_global(0, 1);
    pub const I8: TypeId = TypeId::from_global(0, 2);
    pub const I16: TypeId = TypeId::from_global(0, 3);
    pub const I32: TypeId = TypeId::from_global(0, 4);
    pub const I64: TypeId = TypeId::from_global(0, 5);
    pub const ISIZE: TypeId = TypeId::from_global(0, 6);
    pub const U8: TypeId = TypeId::from_global(0, 7);
    pub const U16: TypeId = TypeId::from_global(0, 8);
    pub const U32: TypeId = TypeId::from_global(0, 9);
    pub const U64: TypeId = TypeId::from_global(0, 10);
    pub const USIZE: TypeId = TypeId::from_global(0, 11);
    pub const F32: TypeId = TypeId::from_global(0, 12);
    pub const F64: TypeId = TypeId::from_global(0, 13);
    pub const CHAR: TypeId = TypeId::from_global(0, 14);
    pub const STR: TypeId = TypeId::from_global(0, 15);
    pub const NEVER: TypeId = TypeId::from_global(0, 16);

    pub const ALL: &[(TypeId, &str)] = &[
        (UNIT, "()"),
        (BOOL, "bool"),
        (I8, "i8"),
        (I16, "i16"),
        (I32, "i32"),
        (I64, "i64"),
        (ISIZE, "isize"),
        (U8, "u8"),
        (U16, "u16"),
        (U32, "u32"),
        (U64, "u64"),
        (USIZE, "usize"),
        (F32, "f32"),
        (F64, "f64"),
        (CHAR, "char"),
        (STR, "str"),
        (NEVER, "!"),
    ];
}
