//! M3 AIR, Single-Pass Braun SSA, and Checked Hybrid Generics Verification Suite.

use arvel_air::air::air_flags;
use arvel_air::generics::GenericFnDecl;
use arvel_air::{
    AIR_INST_BYTES, AirBody, AirOp, BlockId, BraunBuilder, GenericLowerer, GenericMode,
    InterfaceWitness, SPECIFIC_ENTRY_BYTES, SpecificEntry, VALUE_WITNESS_BYTES, ValueWitness,
    lower_fn_body_to_air,
};
use arvel_base::{FileId, NodeId, TypeId, prim};
use arvel_syntax::NodeTag;

#[test]
fn air_01_exact_16_byte_soa_layout() {
    assert_eq!(AirBody::soa_bytes_per_inst(), AIR_INST_BYTES);
    assert_eq!(AIR_INST_BYTES, 16);
}

#[test]
fn air_02_exact_witness_and_specific_entry_sizes() {
    assert_eq!(std::mem::size_of::<ValueWitness>(), VALUE_WITNESS_BYTES);
    assert_eq!(VALUE_WITNESS_BYTES, 40);
    assert_eq!(std::mem::size_of::<SpecificEntry>(), SPECIFIC_ENTRY_BYTES);
    assert_eq!(SPECIFIC_ENTRY_BYTES, 120);
}

#[test]
fn air_03_braun_constant_folding_respects_modes() {
    let mut b = BraunBuilder::new("fold");
    let c1 = b.body.push_int_const(10, prim::I64, BlockId::ENTRY);
    let c2 = b.body.push_int_const(32, prim::I64, BlockId::ENTRY);
    let sum = b.emit_binop(AirOp::Add, air_flags::ARITH_TRAP, c1, c2);
    assert_eq!(b.body.ops[sum.index()], AirOp::ConstInt);
    assert_eq!(b.body.int_consts[b.body.lhs[sum.index()] as usize], 42);

    // Overflowing checked add MUST NOT fold to wrapping result!
    let max = b.body.push_int_const(i64::MAX, prim::I64, BlockId::ENTRY);
    let one = b.body.push_int_const(1, prim::I64, BlockId::ENTRY);
    let ovf_trap = b.emit_binop(AirOp::Add, air_flags::ARITH_TRAP, max, one);
    assert_eq!(b.body.ops[ovf_trap.index()], AirOp::Add);

    // Wrapping add folds to i64::MIN
    let ovf_wrap = b.emit_binop(AirOp::Add, air_flags::ARITH_WRAP, max, one);
    assert_eq!(b.body.ops[ovf_wrap.index()], AirOp::ConstInt);
    assert_eq!(b.body.int_consts[b.body.lhs[ovf_wrap.index()] as usize], i64::MIN);

    // Saturating add folds to i64::MAX
    let ovf_sat = b.emit_binop(AirOp::Add, air_flags::ARITH_SAT, max, one);
    assert_eq!(b.body.ops[ovf_sat.index()], AirOp::ConstInt);
    assert_eq!(b.body.int_consts[b.body.lhs[ovf_sat.index()] as usize], i64::MAX);
}

#[test]
fn air_04_braun_trivial_phi_eliminated() {
    let mut b = BraunBuilder::new("trivial_phi");
    let x = b.intern_var("x");
    let c7 = b.body.push_int_const(7, prim::I64, BlockId::ENTRY);
    b.write_variable(x, BlockId::ENTRY, c7);

    let b1 = b.body.new_block();
    let b2 = b.body.new_block();
    let merge = b.body.new_block();
    let cond = b.body.push_bool_const(true, BlockId::ENTRY);
    b.emit_cond_br(cond, b1, b2);

    b.seal_block(b1);
    b.cur_block = b1;
    b.emit_br(merge);

    b.seal_block(b2);
    b.cur_block = b2;
    b.emit_br(merge);

    b.seal_block(merge);
    b.cur_block = merge;
    let v = b.read_variable(x, merge);
    // Both paths have `c7` -> trivial Phi removed, resolves directly to `c7`!
    assert_eq!(b.resolve(v), c7);
    assert_eq!(b.body.live_phi_count(), 0);
}

#[test]
fn air_05_braun_diamond_non_trivial_phi() {
    let mut b = BraunBuilder::new("diamond");
    let x = b.intern_var("x");
    let cond = b.body.push_inst(AirOp::Param, 0, prim::BOOL, 0, 0, BlockId::ENTRY);
    let b1 = b.body.new_block();
    let b2 = b.body.new_block();
    let merge = b.body.new_block();
    b.emit_cond_br(cond, b1, b2);

    b.seal_block(b1);
    b.cur_block = b1;
    let c10 = b.body.push_int_const(10, prim::I64, b1);
    b.write_variable(x, b1, c10);
    b.emit_br(merge);

    b.seal_block(b2);
    b.cur_block = b2;
    let c20 = b.body.push_int_const(20, prim::I64, b2);
    b.write_variable(x, b2, c20);
    b.emit_br(merge);

    b.seal_block(merge);
    b.cur_block = merge;
    let phi = b.read_variable(x, merge);
    assert_eq!(b.body.ops[phi.index()], AirOp::Phi);
    assert_eq!(b.body.live_phi_count(), 1);
}

#[test]
fn air_06_braun_while_loop_seals_header_phi() {
    let src = "impl module m;\nfn sum(let n: i64) -> i64 { var acc: i64 = 0; var i: i64 = 0; while i < n { acc += i; i += 1; } acc }";
    let parsed = arvel_syntax::parse_file(FileId::new(0), src);
    assert!(!parsed.diags.has_errors(), "{:?}", parsed.diags.items());
    let ast = &parsed.ast;
    let fn_nid = (0..ast.node_count())
        .find(|&i| ast.tags[i] == NodeTag::FnDecl)
        .unwrap();
    let ms = ast.lhs[fn_nid] as usize;
    let sig = NodeId::new(ast.extra_data[ms + 3]);
    let body = NodeId::new(ast.extra_data[ms + 4]);
    let air = lower_fn_body_to_air(ast, src, "sum", sig, body);
    // Loop header needs Phis for `acc` and `i`
    assert!(air.live_phi_count() >= 2, "expected >= 2 loop Phis, got {}", air.live_phi_count());
    assert!(!air.ops.contains(&AirOp::UnreachableTrap));
}

#[test]
fn air_07_braun_zero_undef_emits_unreachable_trap() {
    let mut b = BraunBuilder::new("no_undef");
    let uninit = b.intern_var("never_written");
    let v = b.read_variable(uninit, BlockId::ENTRY);
    assert_eq!(b.body.ops[v.index()], AirOp::UnreachableTrap);
}

#[test]
fn air_08_debug_generics_1000_instantiations_emit_exactly_one_body() {
    let mut lowerer = GenericLowerer::new(GenericMode::PolymorphicWitness);
    lowerer.register_value_witness(prim::I64, ValueWitness::new(8, 8, 0, 0));
    lowerer.register_interface_witness(InterfaceWitness {
        interface_name: "Hash".into(),
        concrete_type: "i64".into(),
        value_witness: ValueWitness::new(8, 8, 0, 0),
        method_symbols: vec!["i64__Hash__hash".into()],
    });

    let decl = GenericFnDecl {
        id: 1,
        name: "sort_slice".into(),
        is_specialize: true, // Even @specialize compiles polymorphically in Debug/Dev!
        defined_in_api: true,
        spec_body_hash: [0xAB; 32],
        estimated_code_bytes: 512,
    };

    for i in 0..1000u32 {
        let target = lowerer.instantiate_call(&decl, &[TypeId::new(100 + i)], true);
        assert_eq!(
            target,
            arvel_air::generics::LoweredCallTarget::Polymorphic {
                symbol: "sort_slice__poly".into()
            }
        );
    }
    assert_eq!(lowerer.emitted_poly_bodies.len(), 1);
    assert_eq!(lowerer.specific_entries.len(), 0);
    assert_eq!(lowerer.total_emitted_bodies(), 1);
}

#[test]
fn air_09_release_generics_respect_budget_and_api_firewall() {
    let mut lowerer = GenericLowerer::new(GenericMode::ReleaseBudgeted {
        spec_budget_bytes: 1024,
    });
    let api_spec = GenericFnDecl {
        id: 1,
        name: "hot_dot".into(),
        is_specialize: true,
        defined_in_api: true,
        spec_body_hash: [0x11; 32],
        estimated_code_bytes: 512,
    };
    let impl_only = GenericFnDecl {
        id: 2,
        name: "impl_secret".into(),
        is_specialize: true,
        defined_in_api: false, // NOT in `.arvel.api` -> MUST NOT specialize cross-module!
        spec_body_hash: [0x22; 32],
        estimated_code_bytes: 256,
    };

    // First two API specializations fit in 1024 B budget
    let t1 = lowerer.instantiate_call(&api_spec, &[prim::F32], true);
    let t2 = lowerer.instantiate_call(&api_spec, &[prim::F64], true);
    assert!(matches!(t1, arvel_air::generics::LoweredCallTarget::Specialized { .. }));
    assert!(matches!(t2, arvel_air::generics::LoweredCallTarget::Specialized { .. }));
    assert_eq!(lowerer.used_spec_budget_bytes, 1024);

    // 3rd specialization exceeds budget -> falls back to polymorphic witness!
    let t3 = lowerer.instantiate_call(&api_spec, &[prim::I64], true);
    assert!(matches!(t3, arvel_air::generics::LoweredCallTarget::Polymorphic { .. }));

    // Cross-module call to impl-only fn NEVER reads `.arvel.impl` -> polymorphic fallback!
    let t4 = lowerer.instantiate_call(&impl_only, &[prim::I64], true);
    assert!(matches!(t4, arvel_air::generics::LoweredCallTarget::Polymorphic { .. }));
    assert_eq!(lowerer.specific_entries.len(), 2);
    assert!(lowerer.specific_entries.iter().all(|e| e.source_is_api == 1));
}
