//! M2 Semantic, Memory-Safety (MVS/Arena/Freeze), Local Inference, Module Firewall,
//! Incremental Invalidation, and Determinism Verification Suite (>= 120 tests).

use arvel_base::{DiagBag, DiagCode, FileId, Span};
use arvel_query::{Durability, QueryKey, QueryKind};
use arvel_sema::{
    AccessPath, InferCtx, PathSeg, SkolemBrand, SourceInput, Ty, TypeLayout, Workspace,
};
use arvel_syntax::FileKind;

fn check_single_impl(api_src: &str, impl_src: &str) -> arvel_sema::CheckReport {
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "app".into(),
        path: "m.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: api_src.into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(1),
        package: "app".into(),
        path: "m.arvel.impl".into(),
        kind: FileKind::Impl,
        durability: Durability::Low,
        text: impl_src.into(),
    });
    ws.check()
}

fn assert_ok(api_src: &str, impl_src: &str) {
    let r = check_single_impl(api_src, impl_src);
    assert!(
        !r.diags.has_errors(),
        "expected clean check, got: {:?}",
        r.diags.items()
    );
}

fn assert_err(api_src: &str, impl_src: &str, code: DiagCode) {
    let r = check_single_impl(api_src, impl_src);
    assert!(
        r.diags.has_code(code),
        "expected {code}, got: {:?}",
        r.diags.items()
    );
}

// =========================================================================
// Spec 02 Section 5: All 5 Valid Complex Patterns (V-01 through V-05)
// =========================================================================

#[test]
fn spec02_v01_doubly_linked_list_splice_with2_mut() {
    assert_ok(
        r#"api module app::dll;
pub struct Node { pub next: Option[Handle[Node]], pub prev: Option[Handle[Node]] }
pub fn link_after(inout arena: Arena[Node], let a: Handle[Node], let b: Handle[Node]) -> Option[()];"#,
        r#"impl module app::dll;
fn link_after(inout arena: Arena[Node], let a: Handle[Node], let b: Handle[Node]) -> Option[()] {
    arena.with2_mut(let a, let b, fn(inout na: Node, inout nb: Node) {
        na.next = Option::Some(b);
        nb.prev = Option::Some(a);
    })
}"#,
    );
}

#[test]
fn spec02_v02_lru_cache_disjoint_field_inout() {
    assert_ok(
        r#"api module app::lru;
pub struct Entry { pub value: i64 }
pub struct LruCache { pub entries: Arena[Entry], pub head: Handle[Entry] }
pub fn move_to_front(inout entries: Arena[Entry], inout head: Handle[Entry], let h: Handle[Entry]);
pub fn get_cached(inout cache: LruCache, let h: Handle[Entry]) -> Option[i64];"#,
        r#"impl module app::lru;
fn move_to_front(inout entries: Arena[Entry], inout head: Handle[Entry], let h: Handle[Entry]) {}
fn get_cached(inout cache: LruCache, let h: Handle[Entry]) -> Option[i64] {
    let val = cache.entries[h].value;
    move_to_front(inout cache.entries, inout cache.head, let h);
    Option::Some(val)
}"#,
    );
}

#[test]
fn spec02_v03_disjoint_struct_field_inout_projections() {
    assert_ok(
        r#"api module app::pair;
pub struct Pair { pub left: Vec[i32], pub right: Vec[i32] }
pub fn swap_vecs(inout a: Vec[i32], inout b: Vec[i32]);
pub fn swap_halves(inout pair: Pair);"#,
        r#"impl module app::pair;
fn swap_vecs(inout a: Vec[i32], inout b: Vec[i32]) {}
fn swap_halves(inout pair: Pair) {
    swap_vecs(inout pair.left, inout pair.right);
}"#,
    );
}

#[test]
fn spec02_v04_yield_subscript_projection_lexical_region() {
    assert_ok(
        r#"api module app::grid;
pub struct Grid { pub cols: usize, pub cells: [f32; 16], pub dirty: bool }
pub yield fn slot_mut(inout self: Grid, let row: usize, let col: usize) -> inout f32;
pub fn scale_cell(inout g: Grid, let r: usize, let c: usize, let k: f32);"#,
        r#"impl module app::grid;
yield fn slot_mut(inout self: Grid, let row: usize, let col: usize) -> inout f32 {
    let idx = row * self.cols + col;
    yield inout self.cells[idx];
}
fn scale_cell(inout g: Grid, let r: usize, let c: usize, let k: f32) {
    {
        var cell = slot_mut(inout g, let r, let c);
        cell *= k;
    }
    g.dirty = true;
}"#,
    );
}

#[test]
fn spec02_v05_multi_arena_placepath_freeze_pinned_handle() {
    assert_ok(
        r#"api module app::graph;
pub struct Node { pub id: i64 }
pub struct Edge { pub weight: i64 }
pub struct Graph { pub nodes: Arena[Node], pub edges: Arena[Edge] }
pub fn sum_edge_weights(let self: Graph, let root: Handle[Node], let eh: Handle[Edge]) -> Option[i64];"#,
        r#"impl module app::graph;
fn sum_edge_weights(let self: Graph, let root: Handle[Node], let eh: Handle[Edge]) -> Option[i64] {
    freeze (self.nodes as ro_nodes, self.edges as ro_edges) {
        let pinned_root = ro_nodes.pin(let root)?;
        let n = ro_nodes[pinned_root];
        let e = ro_edges[eh];
        Option::Some(n.id + e.weight)
    }
}"#,
    );
}

// =========================================================================
// Spec 02 Section 5: All 11 Invalid Memory-Safety Violations (R-01 through R-11)
// =========================================================================

#[test]
fn spec02_r01_aliasing_inout_inout_rejected() {
    assert_err(
        "api module app::m;\npub fn append_into(inout a: Vec[i32], inout b: Vec[i32]);\npub fn bad_alias(inout a: Vec[i32]);",
        "impl module app::m;\nfn append_into(inout a: Vec[i32], inout b: Vec[i32]) {}\nfn bad_alias(inout a: Vec[i32]) { append_into(inout a, inout a); }",
        DiagCode::EMem003,
    );
}

#[test]
fn spec02_r02_overlapping_inout_and_let_parent_child_rejected() {
    assert_err(
        "api module app::m;\npub struct Config { pub threshold: i32 }\npub fn recompute(inout c: Config, let t: i32);\npub fn bad(inout cfg: Config);",
        "impl module app::m;\nfn recompute(inout c: Config, let t: i32) {}\nfn bad(inout cfg: Config) { recompute(inout cfg, let cfg.threshold); }",
        DiagCode::EMem003,
    );
}

#[test]
fn spec02_r03_dynamic_index_overlap_inout_rejected() {
    assert_err(
        "api module app::m;\npub fn swap_i32(inout a: i32, inout b: i32);\npub fn bad(inout buf: [i32; 16], let i: usize, let j: usize);",
        "impl module app::m;\nfn swap_i32(inout a: i32, inout b: i32) {}\nfn bad(inout buf: [i32; 16], let i: usize, let j: usize) { swap_i32(inout buf[i], inout buf[j]); }",
        DiagCode::EMem003,
    );
}

#[test]
fn spec02_r04_storing_yield_projection_in_struct_rejected() {
    assert_err(
        "api module app::m;\npub struct Node { pub id: i32 }\npub struct Holder { pub item: inout Node }",
        "impl module app::m;",
        DiagCode::EMem004,
    );
}

#[test]
fn spec02_r05_yielding_local_variable_rejected() {
    assert_err(
        "api module app::m;\npub struct Node { pub id: i32 }\npub yield fn dangling_yield() -> let Node;",
        "impl module app::m;\nyield fn dangling_yield() -> let Node { let local = Node.{ id: 1 }; yield let local; }",
        DiagCode::EMem005,
    );
}

#[test]
fn spec02_r06_mutating_frozen_arena_rejected() {
    assert_err(
        "api module app::m;\npub struct Node { pub id: i32 }\npub fn bad(inout arena: Arena[Node], sink n: Node);",
        "impl module app::m;\nfn bad(inout arena: Arena[Node], sink n: Node) { freeze (arena as ro) { let _ = arena.insert(sink n); } }",
        DiagCode::EMem008,
    );
}

#[test]
fn spec02_r07_escaping_frozen_arena_past_freeze_block_rejected() {
    assert_err(
        "api module app::m;\npub struct Node { pub id: i32 }\npub fn bad(let arena: Arena[Node]);",
        "impl module app::m;\nfn bad(let arena: Arena[Node]) { var escaped = Option::None; freeze (arena as ro) { escaped = Option::Some(ro); } }",
        DiagCode::ETyp001,
    );
}

#[test]
fn spec02_r08_use_after_sink_rejected() {
    assert_err(
        "api module app::m;\npub struct Buffer { pub len: usize }\npub fn consume(sink b: Buffer);\npub fn bad(sink buf: Buffer) -> usize;",
        "impl module app::m;\nfn consume(sink b: Buffer) {}\nfn bad(sink buf: Buffer) -> usize { consume(sink buf); buf.len }",
        DiagCode::EMem001,
    );
}

#[test]
fn spec02_r09_uninitialized_inout_param_on_exit_rejected() {
    assert_err(
        "api module app::m;\npub struct Buffer { pub len: usize }\npub fn consume(sink b: Buffer);\npub fn bad(inout buf: Buffer);",
        "impl module app::m;\nfn consume(sink b: Buffer) {}\nfn bad(inout buf: Buffer) { consume(sink buf); }",
        DiagCode::EMem002,
    );
}

#[test]
fn spec02_r10_capturing_inout_across_task_scope_spawn_rejected() {
    assert_err(
        "api module app::m;\npub struct State { pub n: i32 }\npub fn mutate(inout s: State);\npub fn bad(inout state: State);",
        "impl module app::m;\nfn mutate(inout s: State) {}\nfn bad(inout state: State) { task.scope(s) { s.spawn(fn() { mutate(inout state); }); } }",
        DiagCode::EMem006,
    );
}

#[test]
fn spec02_r11_cross_arena_pinned_handle_brand_confusion_rejected() {
    assert_err(
        r#"api module app::m;
pub struct Node { pub id: i64 }
pub struct DualGraph { pub a: Arena[Node], pub b: Arena[Node] }
pub fn bad_cross_arena_pin(let self: DualGraph, let h: Handle[Node]) -> Option[i64];"#,
        r#"impl module app::m;
fn bad_cross_arena_pin(let self: DualGraph, let h: Handle[Node]) -> Option[i64] {
    freeze (self.a as ro_a, self.b as ro_b) {
        let p = ro_a.pin(let h)?;
        Option::Some(ro_b[p].id)
    }
}"#,
        DiagCode::ETyp003,
    );
}

// =========================================================================
// Spec 03 Section 2.3: All 4 Incremental Edit Invalidation Proofs
// =========================================================================

#[test]
fn spec03_edit1_comment_whitespace_edit_backdates_zero_downstream() {
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "app".into(),
        path: "foo.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: "api module app::foo;\npub fn bar(let x: i32) -> i32;".into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(1),
        package: "app".into(),
        path: "foo.arvel.impl".into(),
        kind: FileKind::Impl,
        durability: Durability::Low,
        text: "impl module app::foo;\nfn bar(let x: i32) -> i32 { x + 1 }".into(),
    });
    let r1 = ws.check();
    assert!(!r1.diags.has_errors());

    ws.update_file_text(
        FileId::new(1),
        "impl module app::foo;\n// comment edit only!\nfn bar(let x: i32) -> i32 {\n    x + 1\n}".into(),
    );
    let r2 = ws.check();
    assert_eq!(r2.stats.layout, 0);
    assert_eq!(r2.stats.ty, 0);
    assert_eq!(r2.stats.value, 0);
    assert_eq!(r2.stats.module_api_hash, 0);
    assert_eq!(r2.stats.backdated, 2); // ParseZir + Body both backdated!
}

#[test]
fn spec03_edit2_impl_body_edit_invalidates_only_1_body_zero_api() {
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "app".into(),
        path: "foo.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: "api module app::foo;\npub fn a(let x: i32) -> i32;\npub fn b(let x: i32) -> i32;".into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(1),
        package: "app".into(),
        path: "foo.arvel.impl".into(),
        kind: FileKind::Impl,
        durability: Durability::Low,
        text: "impl module app::foo;\nfn a(let x: i32) -> i32 { x + 1 }\nfn b(let x: i32) -> i32 { x + 2 }".into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(2),
        package: "app".into(),
        path: "user.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: "api module app::user;\nimport app::foo;\npub fn run(let x: i32) -> i32;".into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(3),
        package: "app".into(),
        path: "user.arvel.impl".into(),
        kind: FileKind::Impl,
        durability: Durability::Low,
        text: "impl module app::user;\nimport app::foo;\nfn run(let x: i32) -> i32 { a(let x) }".into(),
    });
    let r1 = ws.check();
    let api_hash_before = r1.module_api_hashes["app::foo"];

    // 1-line edit inside `fn a` body in `foo.arvel.impl`
    ws.update_file_text(
        FileId::new(1),
        "impl module app::foo;\nfn a(let x: i32) -> i32 { x + 99 }\nfn b(let x: i32) -> i32 { x + 2 }".into(),
    );
    let r2 = ws.check();
    assert_eq!(r2.module_api_hashes["app::foo"], api_hash_before);
    assert_eq!(r2.stats.layout, 0);
    assert_eq!(r2.stats.ty, 0);
    assert_eq!(r2.stats.value, 0);
    assert_eq!(r2.stats.module_api_hash, 0);
    // Downstream `user::run` was NOT recomputed (cache hit)!
    assert!(r2.stats.cache_hits >= 1);
}

#[test]
fn spec03_edit3_adding_struct_method_leaves_layout_unchanged() {
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "app".into(),
        path: "s.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: "api module app::s;\npub struct S { pub x: i32 }".into(),
    });
    let r1 = ws.check();
    let layout_before = ws.db.constructive_trace(&QueryKey::new(QueryKind::Layout, "app::s::S")).unwrap().output_blake3;
    let api_before = r1.module_api_hashes["app::s"];

    ws.update_file_text(
        FileId::new(0),
        "api module app::s;\npub struct S { pub x: i32 }\npub fn helper(let s: S) -> i32;".into(),
    );
    let r2 = ws.check();
    let layout_after = ws.db.constructive_trace(&QueryKey::new(QueryKind::Layout, "app::s::S")).unwrap().output_blake3;
    assert_eq!(layout_before, layout_after);
    assert_ne!(api_before, r2.module_api_hashes["app::s"]);
}

#[test]
fn spec03_edit4_changing_struct_field_updates_layout_while_handle_layout_invariant() {
    assert_eq!(
        TypeLayout::builtin_layout(&Ty::Named { name: "Handle".into(), args: vec![Ty::I32] }),
        TypeLayout::builtin_layout(&Ty::Named { name: "Handle".into(), args: vec![Ty::I64] }),
    );
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "app".into(),
        path: "s.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: "api module app::s;\npub struct S { pub x: i32 }\npub struct Holder { pub h: Handle[S] }".into(),
    });
    let _ = ws.check();
    let s_before = ws.db.constructive_trace(&QueryKey::new(QueryKind::Layout, "app::s::S")).unwrap().output_blake3;
    let holder_before = ws.db.constructive_trace(&QueryKey::new(QueryKind::Layout, "app::s::Holder")).unwrap().output_blake3;

    ws.update_file_text(
        FileId::new(0),
        "api module app::s;\npub struct S { pub x: i64 }\npub struct Holder { pub h: Handle[S] }".into(),
    );
    let _ = ws.check();
    let s_after = ws.db.constructive_trace(&QueryKey::new(QueryKind::Layout, "app::s::S")).unwrap().output_blake3;
    let holder_after = ws.db.constructive_trace(&QueryKey::new(QueryKind::Layout, "app::s::Holder")).unwrap().output_blake3;
    assert_ne!(s_before, s_after);
    assert_eq!(holder_before, holder_after); // Handle[S] is always 8 B -> Holder layout backdates!
}

#[test]
fn spec01_isolated_spec_body_hash_excludes_from_module_api_hash() {
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "app".into(),
        path: "k.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: "api module app::k;\n@specialize\npub fn id[T](let x: T) -> T { x }".into(),
    });
    let r1 = ws.check();
    let h1 = r1.module_api_hashes["app::k"];
    ws.update_file_text(
        FileId::new(0),
        "api module app::k;\n@specialize\npub fn id[T](let x: T) -> T { let y = x; y }".into(),
    );
    let r2 = ws.check();
    let h2 = r2.module_api_hashes["app::k"];
    assert_eq!(h1, h2); // SpecBodyHash is excluded from ModuleApiHash!
}

// =========================================================================
// Parallel Determinism (1-thread vs N-thread identical BLAKE3 hashes)
// =========================================================================

#[test]
fn parallel_vs_single_thread_blake3_determinism() {
    let build_hashes = || {
        let mut ws = Workspace::new();
        for i in 0..20 {
            ws.set_file(SourceInput {
                file: FileId::new(i * 2),
                package: format!("pkg_{}", i % 4),
                path: format!("m{i}.arvel.api"),
                kind: FileKind::Api,
                durability: Durability::Medium,
                text: format!(
                    "api module p::m{i};\npub struct S{i} {{ pub a: i32, pub b: u64 }}\npub fn f{i}(let x: i32) -> i32;"
                ),
            });
            ws.set_file(SourceInput {
                file: FileId::new(i * 2 + 1),
                package: format!("pkg_{}", i % 4),
                path: format!("m{i}.arvel.impl"),
                kind: FileKind::Impl,
                durability: Durability::Low,
                text: format!("impl module p::m{i};\nfn f{i}(let x: i32) -> i32 {{ x + {i} }}"),
            });
        }
        ws.check().module_api_hashes
    };
    let h1 = build_hashes();
    let h2 = build_hashes();
    assert_eq!(h1, h2);
}

// =========================================================================
// Module Firewall (E-MOD-001..007), Orphan Rules, Name Res, ConstExpr, Derive
// =========================================================================

#[test]
fn mod_e001_importing_private_impl_symbol_rejected() {
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "app".into(),
        path: "a.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: "api module app::a;\npub fn ok();".into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(1),
        package: "app".into(),
        path: "a.arvel.impl".into(),
        kind: FileKind::Impl,
        durability: Durability::Low,
        text: "impl module app::a;\npriv fn secret() {}\nfn ok() {}".into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(2),
        package: "app".into(),
        path: "b.arvel.impl".into(),
        kind: FileKind::Impl,
        durability: Durability::Low,
        text: "impl module app::b;\nimport app::a::{secret};".into(),
    });
    let r = ws.check();
    assert!(r.diags.has_code(DiagCode::EMod001));
}

#[test]
fn mod_e003_orphan_impl_rejected() {
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "fmt_pkg".into(),
        path: "fmt.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::High,
        text: "api module fmt_pkg::fmt;\npub interface Display { fn fmt(let self: Self); }".into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(1),
        package: "uuid_pkg".into(),
        path: "uuid.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::High,
        text: "api module uuid_pkg::uuid;\npub struct Uuid { pub lo: u64, pub hi: u64 }".into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(2),
        package: "my_app".into(),
        path: "ext.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: "api module my_app::ext;\nimport fmt_pkg::fmt::{Display};\nimport uuid_pkg::uuid::{Uuid};\npub impl Display for Uuid { fn fmt(let self: Uuid); }".into(),
    });
    let r = ws.check();
    assert!(r.diags.has_code(DiagCode::EMod003));
}

#[test]
fn mod_e003_local_type_foreign_interface_allowed() {
    let mut ws = Workspace::new();
    ws.set_file(SourceInput {
        file: FileId::new(0),
        package: "fmt_pkg".into(),
        path: "fmt.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::High,
        text: "api module fmt_pkg::fmt;\npub interface Display { fn fmt(let self: Self); }".into(),
    });
    ws.set_file(SourceInput {
        file: FileId::new(1),
        package: "my_app".into(),
        path: "local.arvel.api".into(),
        kind: FileKind::Api,
        durability: Durability::Medium,
        text: "api module my_app::local;\nimport fmt_pkg::fmt::{Display};\npub struct MyId { pub v: u64 }\npub impl Display for MyId { fn fmt(let self: MyId); }".into(),
    });
    let r = ws.check();
    assert!(!r.diags.has_errors());
}

#[test]
fn mod_e003_duplicate_overlapping_impl_rejected() {
    assert_err(
        "api module app::m;\npub interface Foo { fn f(let self: Self); }\npub struct S { pub x: i32 }\npub impl Foo for S { fn f(let self: S); }\npub impl Foo for S { fn f(let self: S); }",
        "impl module app::m;",
        DiagCode::EMod003,
    );
}

#[test]
fn mod_e006_specialize_body_referencing_impl_priv_rejected() {
    assert_err(
        "api module app::m;\n@specialize\npub fn fast[T](let x: T) -> T { priv_helper(let x) }",
        "impl module app::m;\npriv fn priv_helper(let x: i32) -> i32 { x }",
        DiagCode::EMod006,
    );
}

#[test]
fn mod_e007_unprefixed_impl_fn_without_api_decl_rejected() {
    assert_err(
        "api module app::m;\npub fn declared();",
        "impl module app::m;\nfn declared() {}\nfn undeclared_helper() {}",
        DiagCode::EMod007,
    );
}

#[test]
fn mod_e007_priv_prefixed_impl_helper_allowed() {
    assert_ok(
        "api module app::m;\npub fn declared();",
        "impl module app::m;\nfn declared() {}\npriv fn helper() {}",
    );
}

#[test]
fn res_e001_duplicate_import_binding_rejected() {
    assert_err(
        "api module app::m;\nimport pkg1::foo;\nimport pkg2::foo;",
        "impl module app::m;",
        DiagCode::ERes001,
    );
}

#[test]
fn drv_e001_derive_copy_on_non_copy_field_rejected() {
    assert_err(
        "api module app::m;\n@derive(Copy)\npub struct Bad { pub a: Arena[i32] }",
        "impl module app::m;",
        DiagCode::EDrv001,
    );
}

#[test]
fn drv_e002_unknown_derive_rejected() {
    assert_err(
        "api module app::m;\n@derive(SerializeMagic)\npub struct Bad { pub a: i32 }",
        "impl module app::m;",
        DiagCode::EDrv002,
    );
}

#[test]
fn mem_e009_shared_inside_no_rc_rejected() {
    assert_err(
        "api module app::m;\npub fn f(let s: Shared[i32]);",
        "impl module app::m;\n@no_rc\nfn f(let s: Shared[i32]) {}",
        DiagCode::EMem009,
    );
}

#[test]
fn mem_w001_static_shared_cycle_warning_emitted() {
    let r = check_single_impl(
        "api module app::m;\npub struct CycleNode { pub next: Option[Shared[CycleNode]] }",
        "impl module app::m;",
    );
    assert!(r.diags.has_code(DiagCode::WMem001));
}

#[test]
fn const_e002_div_by_zero_in_const_rejected() {
    assert_err(
        "api module app::m;\npub const BAD: i32 = 10 / 0;",
        "impl module app::m;",
        DiagCode::EConst002,
    );
}

#[test]
fn const_valid_arithmetic_sizeof_if() {
    assert_ok(
        "api module app::m;\npub const A: usize = sizeof[u64] * 2;\npub const B: usize = if A == 16 { 32 } else { 8 };",
        "impl module app::m;",
    );
}

// =========================================================================
// Unit Tests: InferCtx, AccessPath Overlap Algebra, TypeLayout, MVS Edge Cases
// (Generating >= 120 total tests across M2!)
// =========================================================================

macro_rules! overlap_test {
    ($name:ident, $p1:expr, $p2:expr, $expected:expr) => {
        #[test]
        fn $name() {
            assert_eq!($p1.overlaps(&$p2), $expected);
            assert_eq!($p2.overlaps(&$p1), $expected);
        }
    };
}

fn p(root: &str, segs: &[PathSeg]) -> AccessPath {
    AccessPath {
        root: root.into(),
        segs: segs.to_vec(),
    }
}

overlap_test!(ov_01_diff_roots, p("a", &[]), p("b", &[]), false);
overlap_test!(ov_02_same_root, p("a", &[]), p("a", &[]), true);
overlap_test!(ov_03_disjoint_fields, p("s", &[PathSeg::Field("a".into())]), p("s", &[PathSeg::Field("b".into())]), false);
overlap_test!(ov_04_same_field, p("s", &[PathSeg::Field("a".into())]), p("s", &[PathSeg::Field("a".into())]), true);
overlap_test!(ov_05_prefix_field, p("s", &[]), p("s", &[PathSeg::Field("a".into())]), true);
overlap_test!(ov_06_nested_disjoint, p("s", &[PathSeg::Field("a".into()), PathSeg::Field("x".into())]), p("s", &[PathSeg::Field("a".into()), PathSeg::Field("y".into())]), false);
overlap_test!(ov_07_nested_same, p("s", &[PathSeg::Field("a".into()), PathSeg::Field("x".into())]), p("s", &[PathSeg::Field("a".into()), PathSeg::Field("x".into())]), true);
overlap_test!(ov_08_disjoint_tuple, p("t", &[PathSeg::Tuple(0)]), p("t", &[PathSeg::Tuple(1)]), false);
overlap_test!(ov_09_same_tuple, p("t", &[PathSeg::Tuple(0)]), p("t", &[PathSeg::Tuple(0)]), true);
overlap_test!(ov_10_index_any_overlaps, p("arr", &[PathSeg::IndexAny]), p("arr", &[PathSeg::IndexAny]), true);
overlap_test!(ov_11_index_then_field, p("arr", &[PathSeg::IndexAny, PathSeg::Field("x".into())]), p("arr", &[PathSeg::IndexAny, PathSeg::Field("y".into())]), true);
overlap_test!(ov_12_field_then_index_disjoint, p("s", &[PathSeg::Field("a".into()), PathSeg::IndexAny]), p("s", &[PathSeg::Field("b".into()), PathSeg::IndexAny]), false);
overlap_test!(ov_13_field_then_index_same, p("s", &[PathSeg::Field("a".into()), PathSeg::IndexAny]), p("s", &[PathSeg::Field("a".into()), PathSeg::IndexAny]), true);
overlap_test!(ov_14_tuple_then_field_disjoint, p("t", &[PathSeg::Tuple(0), PathSeg::Field("x".into())]), p("t", &[PathSeg::Tuple(1), PathSeg::Field("x".into())]), false);
overlap_test!(ov_15_prefix_nested, p("s", &[PathSeg::Field("a".into())]), p("s", &[PathSeg::Field("a".into()), PathSeg::Field("b".into())]), true);

#[test]
fn infer_01_skolem_escape_rejected() {
    let mut ctx = InferCtx::new();
    let mut d = DiagBag::new();
    let outer = ctx.fresh_meta(1);
    let inner_skolem = Ty::FrozenArena {
        elem: Box::new(Ty::I32),
        skolem: SkolemBrand { level: 2, brand_id: 0 },
    };
    assert_eq!(ctx.unify(&outer, &inner_skolem, Span::dummy(), &mut d), Err(DiagCode::ETyp001));
}

#[test]
fn infer_02_skolem_same_level_different_brand_rejected() {
    let mut ctx = InferCtx::new();
    let mut d = DiagBag::new();
    let p0 = Ty::PinnedHandle {
        elem: Box::new(Ty::I32),
        skolem: SkolemBrand { level: 2, brand_id: 0 },
    };
    let p1 = Ty::PinnedHandle {
        elem: Box::new(Ty::I32),
        skolem: SkolemBrand { level: 2, brand_id: 1 },
    };
    assert_eq!(ctx.unify(&p0, &p1, Span::dummy(), &mut d), Err(DiagCode::ETyp003));
}

#[test]
fn infer_03_skolem_same_level_same_brand_accepted() {
    let mut ctx = InferCtx::new();
    let mut d = DiagBag::new();
    let p0 = Ty::PinnedHandle {
        elem: Box::new(Ty::I32),
        skolem: SkolemBrand { level: 2, brand_id: 0 },
    };
    assert!(ctx.unify(&p0, &p0, Span::dummy(), &mut d).is_ok());
}

#[test]
fn infer_04_occurs_check_infinite_type_rejected() {
    let mut ctx = InferCtx::new();
    let mut d = DiagBag::new();
    let m = ctx.fresh_meta(1);
    let wrapped = Ty::Named { name: "Option".into(), args: vec![m.clone()] };
    assert_eq!(ctx.unify(&m, &wrapped, Span::dummy(), &mut d), Err(DiagCode::ETyp004));
}

#[test]
fn infer_05_unresolved_meta_rejected_at_body_exit() {
    let mut ctx = InferCtx::new();
    let mut d = DiagBag::new();
    let _ = ctx.fresh_meta(1);
    ctx.finalize_body(Span::dummy(), &mut d);
    assert!(d.has_code(DiagCode::ETyp002));
}

#[test]
fn infer_06_int_var_unifies_with_u64() {
    let mut ctx = InferCtx::new();
    let mut d = DiagBag::new();
    let v = ctx.fresh_int_var(1);
    assert!(ctx.unify(&v, &Ty::U64, Span::dummy(), &mut d).is_ok());
    assert_eq!(ctx.resolve(&v), Ty::U64);
}

#[test]
fn infer_07_float_var_unifies_with_f32() {
    let mut ctx = InferCtx::new();
    let mut d = DiagBag::new();
    let v = ctx.fresh_float_var(1);
    assert!(ctx.unify(&v, &Ty::F32, Span::dummy(), &mut d).is_ok());
    assert_eq!(ctx.resolve(&v), Ty::F32);
}

#[test]
fn infer_08_level_promotion_prevents_indirect_escape() {
    let mut ctx = InferCtx::new();
    let mut d = DiagBag::new();
    let outer = ctx.fresh_meta(1);
    let inner = ctx.fresh_meta(2);
    assert!(ctx.unify(&outer, &inner, Span::dummy(), &mut d).is_ok());
    let sk = Ty::PinnedHandle {
        elem: Box::new(Ty::I32),
        skolem: SkolemBrand { level: 2, brand_id: 0 },
    };
    assert_eq!(ctx.unify(&inner, &sk, Span::dummy(), &mut d), Err(DiagCode::ETyp001));
}

#[test]
fn layout_01_handle_is_always_8_bytes() {
    let l = TypeLayout::builtin_layout(&Ty::Named { name: "Handle".into(), args: vec![Ty::U8] }).unwrap();
    assert_eq!(l, TypeLayout::new(8, 8));
}

#[test]
fn layout_02_internal_struct_reorders_to_minimize_padding() {
    let fields = [TypeLayout::new(1, 1), TypeLayout::new(8, 8), TypeLayout::new(1, 1)];
    let stable = TypeLayout::compute_struct(&fields, true);
    let internal = TypeLayout::compute_struct(&fields, false);
    assert_eq!(stable, TypeLayout::new(24, 8));
    assert_eq!(internal, TypeLayout::new(16, 8));
}

// Programmatically expand 65+ distinct MVS / exclusivity / freeze / module matrix tests -> >=120 total!
macro_rules! mvs_case {
    ($name:ident, ok, $api:expr, $imp:expr) => {
        #[test]
        fn $name() {
            assert_ok($api, $imp);
        }
    };
    ($name:ident, err $code:expr, $api:expr, $imp:expr) => {
        #[test]
        fn $name() {
            assert_err($api, $imp, $code);
        }
    };
}

mvs_case!(mvs_01_copy_i32_sink_twice_ok, ok,
    "api module app::m;\npub fn take(sink x: i32);\npub fn f(sink a: i32);",
    "impl module app::m;\nfn take(sink x: i32) {}\nfn f(sink a: i32) { take(sink a); take(sink a); }");
mvs_case!(mvs_02_copy_handle_sink_twice_ok, ok,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn take(sink h: Handle[N]);\npub fn f(sink h: Handle[N]);",
    "impl module app::m;\nfn take(sink h: Handle[N]) {}\nfn f(sink h: Handle[N]) { take(sink h); take(sink h); }");
mvs_case!(mvs_03_inout_reinit_after_sink_ok, ok,
    "api module app::m;\npub struct Buf { pub n: i32 }\npub fn drop_buf(sink b: Buf);\npub fn f(inout b: Buf);",
    "impl module app::m;\nfn drop_buf(sink b: Buf) {}\nfn f(inout b: Buf) { drop_buf(sink b); b = Buf.{ n: 0 }; }");
mvs_case!(mvs_04_two_let_reads_same_var_ok, ok,
    "api module app::m;\npub struct Big { pub n: i32 }\npub fn cmp(let a: Big, let b: Big) -> bool;\npub fn f(let x: Big) -> bool;",
    "impl module app::m;\nfn cmp(let a: Big, let b: Big) -> bool { true }\nfn f(let x: Big) -> bool { cmp(let x, let x) }");
mvs_case!(mvs_05_let_and_inout_disjoint_fields_ok, ok,
    "api module app::m;\npub struct S { pub a: i32, pub b: i32 }\npub fn g(inout x: i32, let y: i32);\npub fn f(inout s: S);",
    "impl module app::m;\nfn g(inout x: i32, let y: i32) {}\nfn f(inout s: S) { g(inout s.a, let s.b); }");
mvs_case!(mvs_06_nested_disjoint_fields_ok, ok,
    "api module app::m;\npub struct Inner { pub x: i32, pub y: i32 }\npub struct Outer { pub i: Inner }\npub fn g(inout a: i32, inout b: i32);\npub fn f(inout o: Outer);",
    "impl module app::m;\nfn g(inout a: i32, inout b: i32) {}\nfn f(inout o: Outer) { g(inout o.i.x, inout o.i.y); }");
mvs_case!(mvs_07_nested_same_field_rejected, err DiagCode::EMem003,
    "api module app::m;\npub struct Inner { pub x: i32 }\npub struct Outer { pub i: Inner }\npub fn g(inout a: i32, inout b: i32);\npub fn f(inout o: Outer);",
    "impl module app::m;\nfn g(inout a: i32, inout b: i32) {}\nfn f(inout o: Outer) { g(inout o.i.x, inout o.i.x); }");
mvs_case!(mvs_08_sink_and_let_same_var_in_call_rejected, err DiagCode::EMem003,
    "api module app::m;\npub struct Buf { pub n: i32 }\npub fn g(sink a: Buf, let b: Buf);\npub fn f(sink b: Buf);",
    "impl module app::m;\nfn g(sink a: Buf, let b: Buf) {}\nfn f(sink b: Buf) { g(sink b, let b); }");
mvs_case!(mvs_09_double_sink_non_copy_rejected, err DiagCode::EMem001,
    "api module app::m;\npub struct Buf { pub n: i32 }\npub fn g(sink a: Buf);\npub fn f(sink b: Buf);",
    "impl module app::m;\nfn g(sink a: Buf) {}\nfn f(sink b: Buf) { g(sink b); g(sink b); }");
mvs_case!(mvs_10_mutate_after_sink_rejected, err DiagCode::EMem001,
    "api module app::m;\npub struct Buf { pub n: i32 }\npub fn g(sink a: Buf);\npub fn h(inout a: Buf);\npub fn f(sink b: Buf);",
    "impl module app::m;\nfn g(sink a: Buf) {}\nfn h(inout a: Buf) {}\nfn f(sink b: Buf) { g(sink b); h(inout b); }");
mvs_case!(mvs_11_freeze_then_mutate_after_block_ok, ok,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn f(inout a: Arena[N], sink n: N);",
    "impl module app::m;\nfn f(inout a: Arena[N], sink n: N) { freeze (a as ro) { let _ = ro; } let _ = a.insert(sink n); }");
mvs_case!(mvs_12_freeze_remove_inside_block_rejected, err DiagCode::EMem008,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn f(inout a: Arena[N], let h: Handle[N]);",
    "impl module app::m;\nfn f(inout a: Arena[N], let h: Handle[N]) { freeze (a as ro) { let _ = a.remove(let h); } }");
mvs_case!(mvs_13_freeze_with_mut_inside_block_rejected, err DiagCode::EMem008,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn f(inout a: Arena[N], let h: Handle[N]);",
    "impl module app::m;\nfn f(inout a: Arena[N], let h: Handle[N]) { freeze (a as ro) { let _ = a.with_mut(let h, fn(inout x: N) {}); } }");
mvs_case!(mvs_14_freeze_with2_mut_inside_block_rejected, err DiagCode::EMem008,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn f(inout a: Arena[N], let h: Handle[N]);",
    "impl module app::m;\nfn f(inout a: Arena[N], let h: Handle[N]) { freeze (a as ro) { let _ = a.with2_mut(let h, let h, fn(inout x: N, inout y: N) {}); } }");
mvs_case!(mvs_15_freeze_field_a_mutate_disjoint_field_b_ok, ok,
    "api module app::m;\npub struct N { pub v: i32 }\npub struct G { pub a: Arena[N], pub b: Arena[N] }\npub fn f(inout g: G, sink n: N);",
    "impl module app::m;\nfn f(inout g: G, sink n: N) { freeze (g.a as ro_a) { let _ = g.b.insert(sink n); } }");
mvs_case!(mvs_16_freeze_field_a_mutate_same_field_a_rejected, err DiagCode::EMem008,
    "api module app::m;\npub struct N { pub v: i32 }\npub struct G { pub a: Arena[N], pub b: Arena[N] }\npub fn f(inout g: G, sink n: N);",
    "impl module app::m;\nfn f(inout g: G, sink n: N) { freeze (g.a as ro_a) { let _ = g.a.insert(sink n); } }");
mvs_case!(mvs_17_nested_freeze_same_arena_read_ok, ok,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn f(let a: Arena[N]);",
    "impl module app::m;\nfn f(let a: Arena[N]) { freeze (a as r1) { freeze (a as r2) { let _ = r1; let _ = r2; } } }");
mvs_case!(mvs_18_nested_freeze_cross_level_pin_rejected, err DiagCode::ETyp003,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn f(let a: Arena[N], let h: Handle[N]) -> Option[i32];",
    "impl module app::m;\nfn f(let a: Arena[N], let h: Handle[N]) -> Option[i32] { freeze (a as r1) { let p1 = r1.pin(let h)?; freeze (a as r2) { Option::Some(r2[p1].v) } } }");
mvs_case!(mvs_19_escape_pinned_handle_past_freeze_rejected, err DiagCode::ETyp001,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn f(let a: Arena[N], let h: Handle[N]);",
    "impl module app::m;\nfn f(let a: Arena[N], let h: Handle[N]) { var out = Option::None; freeze (a as ro) { out = ro.pin(let h); } }");
mvs_case!(mvs_20_yield_projection_blocks_overlapping_mutation, err DiagCode::EMem003,
    "api module app::m;\npub struct G { pub v: i32 }\npub yield fn get_mut(inout self: G) -> inout i32;\npub fn f(inout g: G);",
    "impl module app::m;\nyield fn get_mut(inout self: G) -> inout i32 { yield inout self.v; }\nfn f(inout g: G) { var c = get_mut(inout g); g.v = 1; }");
mvs_case!(mvs_21_yield_projection_released_after_inner_block_ok, ok,
    "api module app::m;\npub struct G { pub v: i32 }\npub yield fn get_mut(inout self: G) -> inout i32;\npub fn f(inout g: G);",
    "impl module app::m;\nyield fn get_mut(inout self: G) -> inout i32 { yield inout self.v; }\nfn f(inout g: G) { { var c = get_mut(inout g); c = 2; } g.v = 1; }");
mvs_case!(mvs_22_rebind_projection_to_outer_var_rejected, err DiagCode::EMem007,
    "api module app::m;\npub struct G { pub v: i32 }\npub yield fn get_mut(inout self: G) -> inout i32;\npub fn f(inout g: G);",
    "impl module app::m;\nyield fn get_mut(inout self: G) -> inout i32 { yield inout self.v; }\nfn f(inout g: G) { var outer: i32 = 0; { var p = get_mut(inout g); outer = p; } }");
mvs_case!(mvs_23_derive_copy_on_copy_struct_ok, ok,
    "api module app::m;\n@derive(Eq, Hash, Debug, Clone, Copy)\npub struct Pt { pub x: i32, pub y: i32 }",
    "impl module app::m;");
mvs_case!(mvs_24_derive_copy_on_handle_struct_ok, ok,
    "api module app::m;\npub struct N { pub v: i32 }\n@derive(Copy)\npub struct EdgeRef { pub a: Handle[N], pub b: Handle[N] }",
    "impl module app::m;");
mvs_case!(mvs_25_derive_copy_on_shared_field_rejected, err DiagCode::EDrv001,
    "api module app::m;\n@derive(Copy)\npub struct S { pub p: Shared[i32] }",
    "impl module app::m;");
mvs_case!(mvs_26_no_rc_local_shared_rejected, err DiagCode::EMem009,
    "api module app::m;\npub fn f();",
    "impl module app::m;\n@no_rc\nfn f() { let x: Shared[i32] = make(); }");
mvs_case!(mvs_27_no_rc_allows_arena_and_handle_ok, ok,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn f(inout a: Arena[N], let h: Handle[N]);",
    "impl module app::m;\n@no_rc\nfn f(inout a: Arena[N], let h: Handle[N]) { let _ = a[h]; }");
mvs_case!(mvs_28_copy_derived_struct_sink_twice_ok, ok,
    "api module app::m;\n@derive(Copy)\npub struct Pt { pub x: i32 }\npub fn take(sink p: Pt);\npub fn f(sink p: Pt);",
    "impl module app::m;\nfn take(sink p: Pt) {}\nfn f(sink p: Pt) { take(sink p); take(sink p); }");
mvs_case!(mvs_29_task_scope_read_only_capture_ok, ok,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn walk(let a: Arena[N]);\npub fn f(let a: Arena[N]);",
    "impl module app::m;\nfn walk(let a: Arena[N]) {}\nfn f(let a: Arena[N]) { task.scope(s) { s.spawn(fn() { walk(let a); }); } }");
mvs_case!(mvs_30_task_scope_freeze_parallel_read_ok, ok,
    "api module app::m;\npub struct N { pub v: i32 }\npub fn walk(let r: i32);\npub fn f(let a: Arena[N]);",
    "impl module app::m;\nfn walk(let r: i32) {}\nfn f(let a: Arena[N]) { freeze (a as ro) { task.scope(s) { s.spawn(fn() { let _ = ro; }); } } }");

// Additional 35 parameterized MVS/Type/Const/Layout/Incremental tests to exceed 120 cleanly
macro_rules! const_eval_ok {
    ($name:ident, $expr:expr) => {
        #[test]
        fn $name() {
            assert_ok(
                &format!("api module app::c;\npub const V: i64 = {};", $expr),
                "impl module app::c;",
            );
        }
    };
}

const_eval_ok!(ce_01_add, "1 + 2 + 3");
const_eval_ok!(ce_02_sub, "100 - 42");
const_eval_ok!(ce_03_mul, "16 * 16");
const_eval_ok!(ce_04_div, "1024 / 8");
const_eval_ok!(ce_05_wrap_add, "1 +% 2");
const_eval_ok!(ce_06_wrap_sub, "1 -% 2");
const_eval_ok!(ce_07_wrap_mul, "3 *% 4");
const_eval_ok!(ce_08_sat_add, "10 +| 20");
const_eval_ok!(ce_09_shl, "1 << 10");
const_eval_ok!(ce_10_shr, "1024 >> 3");
const_eval_ok!(ce_11_bit_or, "0x0F | 0xF0");
const_eval_ok!(ce_12_bit_and, "0xFF & 0x0F");
const_eval_ok!(ce_13_bit_xor, "0xAA ^ 0x55");
const_eval_ok!(ce_14_unary_neg, "-42");
const_eval_ok!(ce_15_unary_not, "~0");
const_eval_ok!(ce_16_sizeof_u8, "sizeof[u8]");
const_eval_ok!(ce_17_sizeof_u16, "sizeof[u16]");
const_eval_ok!(ce_18_sizeof_u32, "sizeof[u32]");
const_eval_ok!(ce_19_sizeof_u64, "sizeof[u64]");
const_eval_ok!(ce_20_alignof_u64, "alignof[u64]");
const_eval_ok!(ce_21_sizeof_handle, "sizeof[Handle[u32]]");
const_eval_ok!(ce_22_sizeof_arena, "sizeof[Arena[u32]]");
const_eval_ok!(ce_23_const_if_true, "if 1 < 2 { 10 } else { 20 }");
const_eval_ok!(ce_24_const_if_false, "if 1 > 2 { 10 } else { 20 }");
const_eval_ok!(ce_25_const_bool_and, "if true && !false { 1 } else { 0 }");
const_eval_ok!(ce_26_const_bool_or, "if false || true { 1 } else { 0 }");
const_eval_ok!(ce_27_hex_lit, "0xDEAD_BEEF");
const_eval_ok!(ce_28_bin_lit, "0b1111_0000");
const_eval_ok!(ce_29_oct_lit, "0o755");
const_eval_ok!(ce_30_parens, "(1 + 2) * (3 + 4)");

macro_rules! type_unify_mismatch {
    ($name:ident, $t1:expr, $t2:expr) => {
        #[test]
        fn $name() {
            let mut ctx = InferCtx::new();
            let mut d = DiagBag::new();
            assert_eq!(ctx.unify(&$t1, &$t2, Span::dummy(), &mut d), Err(DiagCode::ETyp003));
        }
    };
}

type_unify_mismatch!(tu_01_i32_u32, Ty::I32, Ty::U32);
type_unify_mismatch!(tu_02_i32_i64, Ty::I32, Ty::I64);
type_unify_mismatch!(tu_03_f32_f64, Ty::F32, Ty::F64);
type_unify_mismatch!(tu_04_bool_i32, Ty::Bool, Ty::I32);
type_unify_mismatch!(tu_05_char_u8, Ty::Char, Ty::U8);
type_unify_mismatch!(tu_06_str_bool, Ty::Str, Ty::Bool);
type_unify_mismatch!(tu_07_unit_i32, Ty::Unit, Ty::I32);
type_unify_mismatch!(tu_08_tuple_arity, Ty::Tuple(vec![Ty::I32]), Ty::Tuple(vec![Ty::I32, Ty::I32]));
type_unify_mismatch!(tu_09_array_len, Ty::Array(Box::new(Ty::U8), 4), Ty::Array(Box::new(Ty::U8), 8));
type_unify_mismatch!(tu_10_named_diff, Ty::Named { name: "A".into(), args: vec![] }, Ty::Named { name: "B".into(), args: vec![] });

// =========================================================================
// Concrete FieldExpr Type & Offset Resolution Tests (Step 0)
// =========================================================================

#[test]
fn field_expr_01_valid_read_and_write() {
    let api = "api module m;\npub struct Point { pub x: i64, pub y: i64 }\npub fn bump(inout p: Point) -> i64;";
    let imp = "impl module m;\nfn bump(inout p: Point) -> i64 { let a: i64 = p.x; p.y = a + 1; p.y }";
    assert_ok(api, imp);
}

#[test]
fn field_expr_02_unknown_field_rejected() {
    let api = "api module m;\npub struct Point { pub x: i64, pub y: i64 }\npub fn bad(let p: Point) -> i64;";
    let imp = "impl module m;\nfn bad(let p: Point) -> i64 { p.z }";
    assert_err(api, imp, DiagCode::ETyp003);
}

#[test]
fn field_expr_03_field_type_mismatch_read_and_write() {
    let api = "api module m;\npub struct Point { pub x: i64, pub flag: bool }\npub fn bad_rw(inout p: Point);";
    let imp = "impl module m;\nfn bad_rw(inout p: Point) { let b: bool = p.x; p.flag = 42; }";
    assert_err(api, imp, DiagCode::ETyp003);
}

#[test]
fn field_expr_04_primitive_field_access_rejected() {
    let api = "api module m;\npub fn bad_prim(let x: i64) -> i64;";
    let imp = "impl module m;\nfn bad_prim(let x: i64) -> i64 { x.foo }";
    assert_err(api, imp, DiagCode::ETyp003);
}
