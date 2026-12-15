//! Checked Hybrid Generics (`INV-09`, Spec 03 Section 4):
//! - Debug/Dev: Single polymorphic body (`fn__poly`) + static `.rodata ValueWitness` (exact 40 B)
//!   and `InterfaceWitness` tables -> O(1) bodies regardless of instantiation count!
//! - Release: Carbon-style 120-byte `SpecificEntry <InstId, SpecificId>` overlay triggered ONLY
//!   by `@specialize` under an explicit code-size budget (`spec_budget_bytes`), reading cross-module
//!   bodies EXCLUSIVELY from `.arvel.api` (`SpecBodyHash`) — NEVER reading `.arvel.impl` across modules.

use arvel_base::{AirInstId as InstId, TypeId};
use rustc_hash::FxHashMap;

pub const VALUE_WITNESS_BYTES: usize = 40;
pub const SPECIFIC_ENTRY_BYTES: usize = 120;

/// Static `.rodata` Value Witness Table (exact 40 bytes, `#[repr(C)]`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct ValueWitness {
    pub size: u64,
    pub align: u64,
    pub stride: u64,
    pub move_fn_sym: u64,
    pub drop_fn_sym: u64,
}

impl ValueWitness {
    pub const fn new(size: u64, align: u64, move_fn_sym: u64, drop_fn_sym: u64) -> Self {
        let a = if align == 0 { 1 } else { align };
        let stride = (size + a - 1) & !(a - 1);
        Self {
            size,
            align: a,
            stride,
            move_fn_sym,
            drop_fn_sym,
        }
    }
}

/// Static `.rodata` Interface (Protocol) Witness Table for polymorphic dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterfaceWitness {
    pub interface_name: String,
    pub concrete_type: String,
    pub value_witness: ValueWitness,
    pub method_symbols: Vec<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct SpecificId(pub u32);

/// Carbon-style `<InstId, SpecificId>` specialization overlay entry (exact 120 bytes, `#[repr(C)]`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct SpecificEntry {
    pub specific_id: SpecificId,        // 4 B
    pub generic_fn_id: u32,             // 4 B
    pub inst_offset: InstId,            // 4 B
    pub arg_count: u32,                 // 4 B
    pub type_args: [TypeId; 8],         // 32 B
    pub spec_body_hash: [u8; 32],       // 32 B (sourced EXCLUSIVELY from `.arvel.api` SpecBodyHash)
    pub estimated_code_bytes: u32,      // 4 B
    pub source_is_api: u8,              // 1 B (MUST be 1 for cross-module specialization!)
    pub _pad: [u8; 3],                  // 3 B
    pub overlay_insts: [u32; 8],        // 32 B
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GenericMode {
    /// Debug/Dev: 0 monomorphizations, 1 polymorphic `fn__poly` body + witness tables.
    PolymorphicWitness,
    /// Release: `@specialize` overlays up to `spec_budget_bytes`, polymorphic fallback beyond budget.
    ReleaseBudgeted { spec_budget_bytes: u64 },
}

#[derive(Clone, Debug)]
pub struct GenericFnDecl {
    pub id: u32,
    pub name: String,
    pub is_specialize: bool,
    pub defined_in_api: bool,
    pub spec_body_hash: [u8; 32],
    pub estimated_code_bytes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoweredCallTarget {
    Polymorphic { symbol: String },
    Specialized { symbol: String, specific_id: SpecificId },
}

pub struct GenericLowerer {
    pub mode: GenericMode,
    pub emitted_poly_bodies: FxHashMap<u32, String>,
    pub value_witnesses: FxHashMap<TypeId, ValueWitness>,
    pub interface_witnesses: Vec<InterfaceWitness>,
    pub specific_entries: Vec<SpecificEntry>,
    spec_dedup: FxHashMap<(u32, Vec<TypeId>), SpecificId>,
    pub used_spec_budget_bytes: u64,
}

impl GenericLowerer {
    pub fn new(mode: GenericMode) -> Self {
        Self {
            mode,
            emitted_poly_bodies: FxHashMap::default(),
            value_witnesses: FxHashMap::default(),
            interface_witnesses: Vec::new(),
            specific_entries: Vec::new(),
            spec_dedup: FxHashMap::default(),
            used_spec_budget_bytes: 0,
        }
    }

    pub fn register_value_witness(&mut self, ty: TypeId, witness: ValueWitness) {
        self.value_witnesses.insert(ty, witness);
    }

    pub fn register_interface_witness(&mut self, witness: InterfaceWitness) {
        self.interface_witnesses.push(witness);
    }

    /// Resolve a generic call site `(decl, type_args)` according to `GenericMode` & `INV-09` firewall.
    pub fn instantiate_call(
        &mut self,
        decl: &GenericFnDecl,
        type_args: &[TypeId],
        cross_module: bool,
    ) -> LoweredCallTarget {
        // Always ensure the polymorphic body symbol exists (O(1) per generic function!)
        let poly_sym = self
            .emitted_poly_bodies
            .entry(decl.id)
            .or_insert_with(|| format!("{}__poly", decl.name))
            .clone();

        match self.mode {
            GenericMode::PolymorphicWitness => LoweredCallTarget::Polymorphic { symbol: poly_sym },
            GenericMode::ReleaseBudgeted { spec_budget_bytes } => {
                // Only specialize if explicitly `@specialize`
                if !decl.is_specialize {
                    return LoweredCallTarget::Polymorphic { symbol: poly_sym };
                }
                // Cross-module specialization firewall (`INV-05`, `INV-09`):
                // NEVER read `.arvel.impl` across modules; cross-module `@specialize` MUST come from `.arvel.api`!
                if cross_module && !decl.defined_in_api {
                    return LoweredCallTarget::Polymorphic { symbol: poly_sym };
                }

                let key = (decl.id, type_args.to_vec());
                if let Some(&sid) = self.spec_dedup.get(&key) {
                    return LoweredCallTarget::Specialized {
                        symbol: format!("{}__spec_{}", decl.name, sid.0),
                        specific_id: sid,
                    };
                }

                // Enforce I-cache / code-size budget
                let cost = decl.estimated_code_bytes as u64;
                if self.used_spec_budget_bytes + cost > spec_budget_bytes {
                    return LoweredCallTarget::Polymorphic { symbol: poly_sym };
                }

                let sid = SpecificId(self.specific_entries.len() as u32);
                let mut fixed_args = [TypeId::NONE; 8];
                for (i, &t) in type_args.iter().take(8).enumerate() {
                    fixed_args[i] = t;
                }
                self.specific_entries.push(SpecificEntry {
                    specific_id: sid,
                    generic_fn_id: decl.id,
                    inst_offset: InstId::new(0),
                    arg_count: type_args.len() as u32,
                    type_args: fixed_args,
                    spec_body_hash: decl.spec_body_hash,
                    estimated_code_bytes: decl.estimated_code_bytes,
                    source_is_api: u8::from(decl.defined_in_api),
                    _pad: [0; 3],
                    overlay_insts: [0; 8],
                });
                self.spec_dedup.insert(key, sid);
                self.used_spec_budget_bytes += cost;

                LoweredCallTarget::Specialized {
                    symbol: format!("{}__spec_{}", decl.name, sid.0),
                    specific_id: sid,
                }
            }
        }
    }

    pub fn total_emitted_bodies(&self) -> usize {
        self.emitted_poly_bodies.len() + self.specific_entries.len()
    }
}
