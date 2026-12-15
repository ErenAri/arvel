//! V1 Concurrency, BRC Guardrails, and Step 0 Ergonomics Semantic Test Suite (16 tests).
//! Covers:
//! - Step 0: Implicit call-site `let` convention ergonomics
//! - Step 1: `Shared[T]` / `Weak[T]` BRC guardrails (`W-MEM-001`, `E-MEM-010` `@deny(shared_cycles)`,
//!   `E-MEM-009` `@no_rc`, `@derive(Copy)` rejection on `Shared[T]`)
//! - Step 2: Colorless `task.scope` static data-race freedom (`E-MEM-006`, `E-MEM-008`, `E-MEM-001`,
//!   `E-MEM-005`, zero `async`/`await`/`Pin` coloring)

use arvel_base::{DiagCode, FileId};
use arvel_query::Durability;
use arvel_sema::{SourceInput, Workspace};
use arvel_syntax::FileKind;

fn check_single(api: &str, imp: &str) -> arvel_base::DiagBag {
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "v1app".into(),
        path: "m.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: api.into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(1),
        package: "v1app".into(),
        path: "m.arvel.impl".into(),
        kind: FileKind::Impl,
        durability: Durability::Low,
        text: imp.into(),
    });
    ws.check().diags
}

// ---- Step 0: Implicit call-site `let` ----

#[test]
fn v1_sema_01_implicit_let_single_arg() {
    let d = check_single(
        "api module v1app::m;\npub fn id(let x: i64) -> i64;\npub fn caller(let v: i64) -> i64;",
        "impl module v1app::m;\nfn id(let x: i64) -> i64 { x }\nfn caller(let v: i64) -> i64 { id(v) }",
    );
    assert!(!d.has_errors(), "unexpected errors: {:?}", d.items());
}

#[test]
fn v1_sema_02_implicit_let_multi_arg_mixed_inout_sink() {
    let d = check_single(
        "api module v1app::m;\npub fn mix(let a: i64, inout b: i64, sink c: i64) -> i64;\npub fn caller(let a: i64, inout b: i64, sink c: i64) -> i64;",
        "impl module v1app::m;\nfn mix(let a: i64, inout b: i64, sink c: i64) -> i64 { b = b + a + c; b }\nfn caller(let a: i64, inout b: i64, sink c: i64) -> i64 { mix(a, inout b, sink c) }",
    );
    assert!(!d.has_errors(), "unexpected errors: {:?}", d.items());
}

#[test]
fn v1_sema_03_explicit_let_still_accepted_for_backwards_compat() {
    let d = check_single(
        "api module v1app::m;\npub fn add(let a: i64, let b: i64) -> i64;\npub fn caller(let x: i64) -> i64;",
        "impl module v1app::m;\nfn add(let a: i64, let b: i64) -> i64 { a + b }\nfn caller(let x: i64) -> i64 { add(let x, x) }",
    );
    assert!(!d.has_errors(), "unexpected errors: {:?}", d.items());
}

// ---- Step 1: Shared[T] / Weak[T] BRC Guardrails ----

#[test]
fn v1_sema_04_shared_cycle_emits_w_mem_001_warning_only() {
    let d = check_single(
        "api module v1app::m;\npub struct CycleNode { pub val: i64, pub next: Option[Shared[CycleNode]] }",
        "impl module v1app::m;",
    );
    assert!(d.has_code(DiagCode::WMem001), "expected W-MEM-001 warning");
    assert!(!d.has_errors(), "W-MEM-001 must be a warning without @deny(shared_cycles)");
}

#[test]
fn v1_sema_05_deny_shared_cycles_upgrades_to_e_mem_010_error() {
    let d = check_single(
        "api module v1app::m;\n@deny(shared_cycles)\npub struct CycleNode { pub val: i64, pub next: Option[Shared[CycleNode]] }",
        "impl module v1app::m;",
    );
    assert!(d.has_code(DiagCode::EMem010), "expected E-MEM-010 error under @deny(shared_cycles)");
    assert!(d.has_errors(), "E-MEM-010 must be a hard error");
}

#[test]
fn v1_sema_06_deny_shared_cycles_allows_weak_back_edge() {
    let d = check_single(
        "api module v1app::m;\n@deny(shared_cycles)\npub struct TreeNode { pub val: i64, pub parent: Option[Weak[TreeNode]] }",
        "impl module v1app::m;",
    );
    assert!(!d.has_code(DiagCode::EMem010));
    assert!(!d.has_code(DiagCode::WMem001));
    assert!(!d.has_errors(), "Weak[T] back-edge must not trigger cycle error: {:?}", d.items());
}

#[test]
fn v1_sema_07_deny_shared_cycles_allows_acyclic_shared_field() {
    let d = check_single(
        "api module v1app::m;\npub struct Payload { pub id: i64 }\n@deny(shared_cycles)\npub struct Wrapper { pub data: Shared[Payload] }",
        "impl module v1app::m;",
    );
    assert!(!d.has_code(DiagCode::EMem010));
    assert!(!d.has_code(DiagCode::WMem001));
    assert!(!d.has_errors());
}

#[test]
fn v1_sema_08_no_rc_rejects_shared_param_e_mem_009() {
    let d = check_single(
        "api module v1app::m;\npub fn kernel(let s: Shared[i64]) -> i64;",
        "impl module v1app::m;\n@no_rc\nfn kernel(let s: Shared[i64]) -> i64 { 0 }",
    );
    assert!(d.has_code(DiagCode::EMem009), "expected E-MEM-009 on @no_rc Shared param");
}

#[test]
fn v1_sema_09_no_rc_rejects_local_shared_binding_e_mem_009() {
    let d = check_single(
        "api module v1app::m;\npub fn kernel(let x: i64) -> i64;",
        "impl module v1app::m;\n@no_rc\nfn kernel(let x: i64) -> i64 { let s: Shared[i64] = x; 0 }",
    );
    assert!(d.has_code(DiagCode::EMem009), "expected E-MEM-009 on @no_rc local Shared binding");
}

#[test]
fn v1_sema_10_no_rc_permits_mvs_arena_and_handle() {
    let d = check_single(
        "api module v1app::m;\npub fn kernel(let a: Arena[i64], let h: Handle[i64]) -> i64;",
        "impl module v1app::m;\n@no_rc\nfn kernel(let a: Arena[i64], let h: Handle[i64]) -> i64 { 42 }",
    );
    assert!(!d.has_errors(), "@no_rc must allow plain MVS Arena/Handle: {:?}", d.items());
}

#[test]
fn v1_sema_11_derive_copy_rejected_on_shared_field() {
    let d = check_single(
        "api module v1app::m;\n@derive(Copy)\npub struct BadCopy { pub s: Shared[i64] }",
        "impl module v1app::m;",
    );
    assert!(d.has_code(DiagCode::EDrv001), "Shared[T] is non-Copy and must fail @derive(Copy)");
}

// ---- Step 2: Colorless task.scope & Static Data-Race Freedom ----

#[test]
fn v1_sema_12_task_scope_rejects_inout_capture_e_mem_006() {
    let d = check_single(
        "api module v1app::m;\npub fn bad_race(inout counter: i64) -> i64;",
        "impl module v1app::m;\nfn bad_race(inout counter: i64) -> i64 { task.scope (s) { s.spawn(fn() { counter = counter + 1; }); }; counter }",
    );
    assert!(d.has_code(DiagCode::EMem006), "expected E-MEM-006 for inout capture across task.scope: {:?}", d.items());
}

#[test]
fn v1_sema_13_freeze_inside_task_scope_allows_parallel_reads() {
    let d = check_single(
        "api module v1app::m;\npub fn par_read(let a: Arena[i64]) -> i64;",
        "impl module v1app::m;\nfn par_read(let a: Arena[i64]) -> i64 { freeze (a as ro) { task.scope (s) { let x: i64 = 1; }; 0 } }",
    );
    assert!(!d.has_errors(), "frozen arena read inside task.scope must succeed: {:?}", d.items());
}

#[test]
fn v1_sema_14_mutating_frozen_arena_rejected_e_mem_008() {
    let d = check_single(
        "api module v1app::m;\npub fn mutate(inout a: Arena[i64]);\npub fn bad(inout a: Arena[i64]);",
        "impl module v1app::m;\nfn mutate(inout a: Arena[i64]) {}\nfn bad(inout a: Arena[i64]) { freeze (a as ro) { mutate(inout a); } }",
    );
    assert!(d.has_code(DiagCode::EMem008), "expected E-MEM-008 mutating frozen arena: {:?}", d.items());
    assert!(!d.has_code(DiagCode::ESyn003), "unexpected syntax error: {:?}", d.items());
}

#[test]
fn v1_sema_15_use_after_sink_into_task_rejected_e_mem_001() {
    let d = check_single(
        "api module v1app::m;\npub struct Job { pub id: i64 }\npub fn consume(sink j: Job) -> i64;\npub fn bad(sink j: Job) -> i64;",
        "impl module v1app::m;\nfn consume(sink j: Job) -> i64 { j.id }\nfn bad(sink j: Job) -> i64 { let r: i64 = consume(sink j); j.id }",
    );
    assert!(d.has_code(DiagCode::EMem001), "expected E-MEM-001 use-after-sink");
}

#[test]
fn v1_sema_16_colorless_zero_async_await_keywords() {
    // INV-13 / P-15: `async` and `await` are ordinary identifiers, NOT colored function keywords.
    let d = check_single(
        "api module v1app::m;\npub fn colorless(let async: i64, let await: i64) -> i64;",
        "impl module v1app::m;\nfn colorless(let async: i64, let await: i64) -> i64 { async + await }",
    );
    assert!(!d.has_errors(), "async/await must not be reserved keywords in colorless ARVEL: {:?}", d.items());
}
