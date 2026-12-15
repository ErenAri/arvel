//! ARVEL Middle-End SSA IR (`AirBody`), Single-Pass Braun SSA Construction (CC 2013),
//! and Checked Hybrid Generics (`ValueWitness` / `InterfaceWitness` + Carbon-style 120 B
//! `<InstId, SpecificId>` overlays).

pub mod air;
pub mod braun;
pub mod generics;

pub use air::{
    AIR_INST_BYTES, AirBody, AirDebugLocal, AirFlags, AirOp, BasicBlock, BlockId, EnumLayoutInfo,
    LowerTypeEnv, StructLayoutInfo,
};
pub use braun::{BraunBuilder, lower_fn_body_to_air, lower_fn_body_to_air_with_env};
pub use generics::{
    GenericLowerer, GenericMode, InterfaceWitness, SPECIFIC_ENTRY_BYTES, SpecificEntry,
    SpecificId, VALUE_WITNESS_BYTES, ValueWitness,
};
