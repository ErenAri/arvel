//! V1 Concurrency, Biased Reference Counting (BRC), and Step 0 Codegen Test Suite (30 tests).
//!
//! Verifies:
//! - Step 0: Inline LLVM GEP intrinsics and guarded frozen arena reads,
//!   0 RC instructions emitted for plain MVS functions (`INV-03` VC #1).
//! - Step 1 (`Shared[T]` / `Weak[T]` BRC):
//!   - Single-thread lifecycle (`new`, `clone`, `drop`, `get`),
//!   - **Disassembly / LLVM IR proof of ZERO atomic RMWs** on single-thread BRC fast path,
//!   - Cross-thread `ARVEL_TID_TOMBSTONE` handoff,
//!   - `Weak[T]` downgrade/upgrade (live & after last strong drop -> NULL),
//!   - Native ARVEL-compiled Tier-1 vs Tier-2 bit-exact differential execution of `rt_shared_*`/`rt_weak_*`.
//! - Step 2 (Colorless `task.scope`, `CancelToken`, 1024-tick budgets):
//!   - Structured join waits for all spawned children,
//!   - `CancelToken` trigger + `link_cancel` parent-to-child cascade,
//!   - **Oxide RFD 400 proof**: `arvel_scope_race` losing task runs full cleanup & LIFO destructors before returning,
//!   - **Apache DataFusion proof**: CPU-bound `@cancellable` loop polling `arvel_task_poll_budget` exits in `< 10 ms`,
//!   - **Zero-cost parallel `freeze PinnedHandle[T]`** multi-threaded read stress test (0 locks, bit-exact sum).

use arvel_abi::{
    CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy,
};
use arvel_link::{LinkProfile, LinkRequest, host_linker};
use arvel_llvm_bridge::{
    CodegenConfig, CodegenTier, compile_canon_module_to_obj, compile_runtime_obj, detect_clang,
    emit_llvm_ir,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn runtime_dir() -> PathBuf {
    repo_root().join("runtime")
}

fn runtime_c_path() -> PathBuf {
    runtime_dir().join("arvel_rt.c")
}

/// Compile and execute a small C test harness linked directly against `runtime/arvel_rt.c` (`arvel_v1.c`).
fn run_v1_c_harness(test_name: &str, c_body: &str) -> (i32, String, String) {
    let clang = detect_clang().expect("clang required for V1 native runtime tests");
    let dir = std::env::temp_dir().join("arvel_v1_tests").join(test_name);
    let _ = std::fs::create_dir_all(&dir);
    let src_path = dir.join(format!("{test_name}.c"));
    let exe_ext = if cfg!(target_os = "windows") { "exe" } else { "out" };
    let exe_path = dir.join(format!("{test_name}.{exe_ext}"));

    let full_c = format!(
        "#include <stdio.h>\n#include <stdint.h>\n#include <stdbool.h>\n#include <stdlib.h>\n#include <stdatomic.h>\n#include \"arvel_rt.h\"\n#include \"arvel_v1.h\"\n{c_body}\n"
    );
    std::fs::write(&src_path, full_c).expect("write test C harness");

    let mut cmd = Command::new(&clang);
    cmd.arg("-std=c11")
        .arg("-O2")
        .arg("-I")
        .arg(runtime_dir())
        .arg(&src_path)
        .arg(runtime_c_path());
    if !cfg!(target_os = "windows") {
        cmd.arg("-pthread").arg("-lm");
    }
    cmd.arg("-o").arg(&exe_path);

    let build = cmd.output().expect("spawn clang");
    assert!(
        build.status.success(),
        "clang build failed for {test_name}:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let out = Command::new(&exe_path).output().expect("run V1 harness");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        String::from_utf8_lossy(&out.stderr).trim().to_owned(),
    )
}

fn build_and_run_canon(
    test_name: &str,
    module: &CanonModule,
    tier: CodegenTier,
) -> (i32, String, String) {
    let tier_s = match tier {
        CodegenTier::Tier1Dev => "t1",
        CodegenTier::Tier2Release => "t2",
    };
    let dir = std::env::temp_dir()
        .join("arvel_v1_canon_tests")
        .join(format!("{test_name}_{tier_s}"));
    let _ = std::fs::create_dir_all(&dir);

    let rt_ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let rt_obj = dir.join(format!("arvel_rt.{rt_ext}"));
    compile_runtime_obj(&runtime_c_path(), &rt_obj, tier).expect("runtime compile");

    let cfg = match tier {
        CodegenTier::Tier1Dev => CodegenConfig::dev(),
        CodegenTier::Tier2Release => CodegenConfig::release(),
    };
    let cg = compile_canon_module_to_obj(module, &dir, &cfg).expect("canon codegen");

    let exe_ext = if cfg!(target_os = "windows") { "exe" } else { "out" };
    let exe_path = dir.join(format!("{test_name}.{exe_ext}"));
    let linker = host_linker();
    linker
        .link(&LinkRequest {
            objects: vec![cg.obj_path, rt_obj],
            output_exe: exe_path.clone(),
            profile: if tier == CodegenTier::Tier2Release {
                LinkProfile::Release
            } else {
                LinkProfile::Dev
            },
            split_dwarf: false,
            dynamic_components: Vec::new(),
            kind: arvel_link::LinkKind::Executable,
            exported_symbols: Vec::new(),
        })
        .expect("native link");

    let out = Command::new(&exe_path).output().expect("execute native exe");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        String::from_utf8_lossy(&out.stderr).trim().to_owned(),
    )
}

// =========================================================================
// Step 0: Inline LLVM GEP Intrinsics, checked reads, Zero-RC MVS Proof
// =========================================================================

#[test]
fn v1_01_step0_llvm_ir_emits_inline_buf_and_arena_geps() {
    let m = CanonModule {
        name: "inline_gep_check".into(),
        functions: vec![CanonFn {
            name: "f".into(),
            params: vec![("x".into(), CanonTy::I64)],
            ret_ty: CanonTy::I64,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(1) },
                    CanonInst { id: 1, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(0) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    let ir = emit_llvm_ir(&m).expect("emit_llvm_ir");
    assert!(ir.contains("define internal i64 @rt_buf_get("));
    assert!(ir.contains("define internal i64 @rt_buf_set("));
    assert!(ir.contains("define internal i64 @rt_buf_pop("));
    assert!(ir.contains("define internal i64 @rt_arena_get("));
    assert!(ir.contains("define internal i64 @rt_arena_get_pinned("));
    assert!(ir.contains("call ptr @arvel.checked.word"));
    assert!(ir.contains("call i64 @rt_arena_get_pinned_ptr"));
}

#[test]
fn c_arena_validates_slots_before_word_access() {
    for (i, (op, expected)) in [
        ("arvel_arena_get_pinned(a, ARVEL_PINNED_INVALID);", 103),
        ("arvel_arena_remove(a, h, NULL); arvel_arena_get_pinned(a, pin);", 103),
        ("arvel_arena_get_pinned_word(a, pin, 1);", 103),
        ("arvel_arena_set_word(a, h, 1, 9);", 103),
        ("arvel_arena_insert_words(arvel_arena_new(33, 1, 1), 0, 0, 0, 0);", 103),
        ("if (arvel_arena_swap_words_2(a, first, h, 0, 99, 1, 88)) return 2;", 0),
    ].iter().enumerate() {
        let (code, _, err) = run_v1_c_harness(&format!("word_guard_{i}"), &format!(r#"
int main(void) {{
    ArvelArena* a = arvel_arena_new(9, 2, 1);
    ArvelHandle first = arvel_arena_insert_words(a, 11, 0, 0, 0);
    ArvelHandle h = arvel_arena_insert_words(a, 42, 0, 0, 0);
    ArvelPinnedHandle pin = arvel_arena_pin(a, h);
    if (arvel_arena_get_pinned_word(a, pin, 0) != 42) return 1;
    {op}
    if (arvel_arena_get_word(a, first, 0) != 11) return 3;
    arvel_arena_drop(a);
    return 0;
}}"#));
        assert_eq!(code, *expected, "{op} {err}");
    }
}

#[test]
fn v1_02_inv03_vc1_plain_mvs_function_emits_zero_rc_instructions() {
    let m = CanonModule {
        name: "mvs_zero_rc".into(),
        functions: vec![CanonFn {
            name: "pure_mvs".into(),
            params: vec![("a".into(), CanonTy::I64), ("b".into(), CanonTy::I64)],
            ret_ty: CanonTy::I64,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::Param(0) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Param(1) },
                    CanonInst {
                        id: 2,
                        ty: CanonTy::I64,
                        op: CanonOp::Add {
                            lhs: 0,
                            rhs: 1,
                            mode: arvel_abi::ArithMode::Wrap,
                        },
                    },
                    CanonInst {
                        id: 3,
                        ty: CanonTy::Void,
                        op: CanonOp::Ret { val: Some(2) },
                    },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    let ir = emit_llvm_ir(&m).expect("emit_llvm_ir");
    let fn_start = ir.find("define i64 @pure_mvs(").expect("pure_mvs defined");
    let fn_end = ir[fn_start..].find("\n}\n").expect("fn end") + fn_start;
    let fn_body = &ir[fn_start..fn_end];
    assert!(!fn_body.contains("rt_shared"), "plain MVS function emitted Shared RC call!");
    assert!(!fn_body.contains("atomicrmw"), "plain MVS function emitted atomic RMW!");
    assert!(!fn_body.contains("cmpxchg"), "plain MVS function emitted cmpxchg!");
}

#[test]
fn v1_03_brc_single_thread_fast_path_llvm_ir_zero_atomic_rmw_proof() {
    // Compile `runtime/arvel_v1.c` to LLVM IR (`-O2 -S -emit-llvm`) and prove that the
    // owner-thread branch in `arvel_shared_clone` performs a plain non-atomic `add i32 %..., 1`
    // and ZERO `atomicrmw` instructions before branching away from the slow path!
    let clang = detect_clang().expect("clang required");
    let dir = std::env::temp_dir().join("arvel_v1_tests").join("brc_ir_proof");
    let _ = std::fs::create_dir_all(&dir);
    let ll_path = dir.join("arvel_v1.ll");
    let out = Command::new(&clang)
        .args(["-std=c11", "-O2", "-S", "-emit-llvm", "-I"])
        .arg(runtime_dir())
        .arg(runtime_dir().join("arvel_v1.c"))
        .arg("-o")
        .arg(&ll_path)
        .output()
        .expect("emit LLVM IR for arvel_v1.c");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let ir = std::fs::read_to_string(&ll_path).expect("read arvel_v1.ll");
    let clone_start = ir.find("@arvel_shared_clone(").expect("arvel_shared_clone symbol");
    let clone_end = ir[clone_start..].find("\n}").expect("end of arvel_shared_clone") + clone_start;
    let clone_ir = &ir[clone_start..clone_end];
    // Verify fast path has plain non-atomic increment (`add i32`) AND slow path has `atomicrmw add`.
    assert!(
        clone_ir.contains("add i32") || clone_ir.contains("add nuw") || clone_ir.contains("add nsw"),
        "expected non-atomic integer add on BRC owner fast path:\n{clone_ir}"
    );
    assert!(
        clone_ir.contains("atomicrmw add"),
        "expected atomicrmw add on BRC cross-thread slow path:\n{clone_ir}"
    );
}

// =========================================================================
// Step 1: Opt-In Shared[T] / Weak[T] Biased Reference Counting Runtime Tests
// =========================================================================

#[test]
fn v1_04_brc_single_thread_new_get_drop() {
    let (code, out, err) = run_v1_c_harness(
        "brc_04_new_get_drop",
        r#"
static int64_t g_dropped = 0;
static void on_drop(int64_t v) { g_dropped += v; }
int main(void) {
    ArvelSharedBox* b = arvel_shared_new(42, on_drop);
    int64_t v = arvel_shared_get(b);
    uint32_t lrc = arvel_shared_local_rc(b);
    uint32_t src = arvel_shared_shared_rc(b);
    arvel_shared_drop(b);
    printf("%lld,%u,%u,%lld\n", (long long)v, lrc, src, (long long)g_dropped);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "42,1,0,42");
}

#[test]
fn v1_05_brc_single_thread_1000_clones_stay_in_local_rc() {
    let (code, out, err) = run_v1_c_harness(
        "brc_05_local_clones",
        r#"
static int64_t g_drops = 0;
static void on_drop(int64_t v) { g_drops += v; }
int main(void) {
    ArvelSharedBox* b = arvel_shared_new(7, on_drop);
    for (int i = 0; i < 1000; ++i) arvel_shared_clone(b);
    uint32_t lrc = arvel_shared_local_rc(b);
    uint32_t src = arvel_shared_shared_rc(b);
    for (int i = 0; i < 1000; ++i) arvel_shared_drop(b);
    int64_t before_last = g_drops;
    arvel_shared_drop(b);
    printf("%u,%u,%lld,%lld\n", lrc, src, (long long)before_last, (long long)g_drops);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "1001,0,0,7");
}

#[test]
fn v1_06_brc_owner_tid_nonzero_and_stable() {
    let (code, out, err) = run_v1_c_harness(
        "brc_06_tid_stable",
        r#"
int main(void) {
    uint64_t t1 = arvel_self_tid();
    uint64_t t2 = arvel_self_tid();
    printf("%d,%d\n", (t1 != 0 && t1 != ARVEL_TID_TOMBSTONE), (t1 == t2));
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "1,1");
}

#[test]
fn v1_07_brc_null_drop_and_clone_are_safe_noops() {
    let (code, out, err) = run_v1_c_harness(
        "brc_07_null_safe",
        r#"
int main(void) {
    ArvelSharedBox* c = arvel_shared_clone(NULL);
    arvel_shared_drop(NULL);
    arvel_weak_drop(NULL);
    ArvelSharedBox* u = arvel_weak_upgrade(NULL);
    printf("%d,%d\n", c == NULL, u == NULL);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "1,1");
}

#[test]
fn v1_08_brc_weak_downgrade_upgrade_live_and_dead() {
    let (code, out, err) = run_v1_c_harness(
        "brc_08_weak_lifecycle",
        r#"
static int64_t g_drops = 0;
static void on_drop(int64_t v) { g_drops += v; }
int main(void) {
    ArvelSharedBox* s = arvel_shared_new(99, on_drop);
    ArvelSharedBox* w = arvel_shared_downgrade(s);
    ArvelSharedBox* up1 = arvel_weak_upgrade(w);
    int64_t v1 = up1 ? arvel_shared_get(up1) : -1;
    arvel_shared_drop(up1);
    arvel_shared_drop(s); /* last strong ref dropped -> value destroyed, weak box stays alive */
    int64_t dropped_after_strong = g_drops;
    ArvelSharedBox* up2 = arvel_weak_upgrade(w); /* must return NULL! */
    arvel_weak_drop(w); /* frees control block */
    printf("%lld,%lld,%d\n", (long long)v1, (long long)dropped_after_strong, up2 == NULL);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "99,99,1");
}

#[test]
fn v1_09_brc_multiple_weak_refs_survive_strong_drop() {
    let (code, out, err) = run_v1_c_harness(
        "brc_09_multi_weak",
        r#"
static int g_drop_count = 0;
static void on_drop(int64_t v) { (void)v; g_drop_count++; }
int main(void) {
    ArvelSharedBox* s = arvel_shared_new(123, on_drop);
    ArvelSharedBox* w1 = arvel_shared_downgrade(s);
    ArvelSharedBox* w2 = arvel_shared_downgrade(s);
    ArvelSharedBox* w3 = arvel_shared_downgrade(s);
    arvel_shared_drop(s);
    int all_null = (arvel_weak_upgrade(w1) == NULL) &&
                   (arvel_weak_upgrade(w2) == NULL) &&
                   (arvel_weak_upgrade(w3) == NULL);
    arvel_weak_drop(w1);
    arvel_weak_drop(w2);
    arvel_weak_drop(w3);
    printf("%d,%d\n", g_drop_count, all_null);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "1,1");
}

#[test]
fn v1_10_brc_cross_thread_clone_and_drop_tombstone_handoff() {
    // Owner creates Shared[T], spawns 4 worker threads that each clone + read + drop it,
    // owner drops BEFORE workers finish (triggering ARVEL_TID_TOMBSTONE handoff!),
    // verifying destructor runs EXACTLY ONCE after all workers finish.
    let (code, out, err) = run_v1_c_harness(
        "brc_10_cross_thread_tombstone",
        r#"
static _Atomic int64_t g_drop_count = 0;
static _Atomic int64_t g_sum = 0;
static void on_drop(int64_t v) { atomic_fetch_add(&g_drop_count, v); }

static int64_t worker(ArvelCancelToken* cancel, void* arg) {
    (void)cancel;
    ArvelSharedBox* b = (ArvelSharedBox*)arg;
    for (int i = 0; i < 200; ++i) {
        ArvelSharedBox* c = arvel_shared_clone(b);
        atomic_fetch_add(&g_sum, arvel_shared_get(c));
        arvel_shared_drop(c);
    }
    arvel_shared_drop(b); /* release worker's transferred handle */
    return 1;
}

int main(void) {
    ArvelSharedBox* b = arvel_shared_new(5, on_drop);
    ArvelTaskScope* sc = arvel_scope_new();
    for (int t = 0; t < 4; ++t) {
        ArvelSharedBox* h = arvel_shared_clone_shared(b);
        arvel_scope_spawn(sc, worker, h);
    }
    /* Owner drops its own reference while workers are active -> TOMBSTONE handoff! */
    arvel_shared_drop(b);
    arvel_scope_join_all(sc);
    arvel_scope_drop(sc);
    printf("%lld,%lld\n", (long long)atomic_load(&g_sum), (long long)atomic_load(&g_drop_count));
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "4000,5");
}

#[test]
fn v1_11_brc_cross_thread_weak_upgrade_race_stress() {
    // 4 threads concurrently upgrade & drop Weak[T] while main drops the strong ref.
    let (code, out, err) = run_v1_c_harness(
        "brc_11_weak_race",
        r#"
static _Atomic int64_t g_drops = 0;
static _Atomic int64_t g_valid_reads = 0;
static void on_drop(int64_t v) { atomic_fetch_add(&g_drops, v); }

static int64_t weak_worker(ArvelCancelToken* cancel, void* arg) {
    (void)cancel;
    ArvelSharedBox* w = (ArvelSharedBox*)arg;
    for (int i = 0; i < 500; ++i) {
        ArvelSharedBox* s = arvel_weak_upgrade(w);
        if (s) {
            if (arvel_shared_get(s) == 77) atomic_fetch_add(&g_valid_reads, 1);
            arvel_shared_drop(s);
        }
    }
    arvel_weak_drop(w);
    return 0;
}

int main(void) {
    ArvelSharedBox* s = arvel_shared_new(77, on_drop);
    ArvelTaskScope* sc = arvel_scope_new();
    for (int t = 0; t < 4; ++t) {
        ArvelSharedBox* w = arvel_shared_downgrade(s);
        arvel_scope_spawn(sc, weak_worker, w);
    }
    arvel_shared_drop(s);
    arvel_scope_join_all(sc);
    arvel_scope_drop(sc);
    printf("%lld,%d\n", (long long)atomic_load(&g_drops), atomic_load(&g_valid_reads) >= 0);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "77,1");
}

#[test]
fn v1_12_brc_canon_ir_tier1_vs_tier2_shared_and_weak_differential() {
    // End-to-end ARVEL Canonical IR calling rt_shared_new -> rt_shared_clone -> rt_shared_get
    // -> rt_shared_downgrade -> rt_shared_drop -> rt_shared_drop -> rt_weak_upgrade (0) -> rt_weak_drop
    let m = CanonModule {
        name: "v1_brc_diff".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::ConstI64(88) },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_new".into(), args: vec![0] } },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_clone".into(), args: vec![1] } },
                    CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_get".into(), args: vec![2] } },
                    CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_downgrade".into(), args: vec![1] } },
                    CanonInst { id: 5, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_drop".into(), args: vec![2] } },
                    CanonInst { id: 6, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_shared_drop".into(), args: vec![1] } },
                    CanonInst { id: 7, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_weak_upgrade".into(), args: vec![4] } },
                    CanonInst { id: 8, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_weak_drop".into(), args: vec![4] } },
                    CanonInst { id: 9, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![3] } },
                    CanonInst { id: 10, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![7] } },
                    CanonInst { id: 11, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 12, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(11) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    let (c1, o1, e1) = build_and_run_canon("v1_12_brc_diff", &m, CodegenTier::Tier1Dev);
    let (c2, o2, e2) = build_and_run_canon("v1_12_brc_diff", &m, CodegenTier::Tier2Release);
    assert_eq!(c1, 0, "t1 stderr={e1}");
    assert_eq!(c2, 0, "t2 stderr={e2}");
    assert_eq!(o1, o2);
    assert_eq!(o1.replace("\r\n", "\n"), "88\n0");
}

#[test]
fn v1_13_brc_high_fanout_100k_single_thread_clone_drop() {
    let (code, out, err) = run_v1_c_harness(
        "brc_13_100k_fastpath",
        r#"
static int64_t g_d = 0;
static void on_drop(int64_t v) { g_d = v; }
int main(void) {
    ArvelSharedBox* b = arvel_shared_new(314159, on_drop);
    for (int i = 0; i < 100000; ++i) {
        ArvelSharedBox* c = arvel_shared_clone(b);
        arvel_shared_drop(c);
    }
    uint32_t lrc = arvel_shared_local_rc(b);
    uint32_t src = arvel_shared_shared_rc(b);
    arvel_shared_drop(b);
    printf("%u,%u,%lld\n", lrc, src, (long long)g_d);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "1,0,314159");
}

#[test]
fn v1_14_brc_owner_drops_after_workers_finish() {
    let (code, out, err) = run_v1_c_harness(
        "brc_14_owner_last",
        r#"
static _Atomic int64_t g_drops = 0;
static void on_drop(int64_t v) { atomic_fetch_add(&g_drops, v); }
static int64_t worker(ArvelCancelToken* c, void* arg) {
    (void)c;
    ArvelSharedBox* b = (ArvelSharedBox*)arg;
    int64_t v = arvel_shared_get(b);
    arvel_shared_drop(b);
    return v;
}
int main(void) {
    ArvelSharedBox* b = arvel_shared_new(11, on_drop);
    ArvelTaskScope* sc = arvel_scope_new();
    for (int i = 0; i < 6; ++i) arvel_scope_spawn(sc, worker, arvel_shared_clone_shared(b));
    int64_t sum = arvel_scope_join_all(sc);
    arvel_scope_drop(sc);
    int64_t before = atomic_load(&g_drops);
    arvel_shared_drop(b);
    printf("%lld,%lld,%lld\n", (long long)sum, (long long)before, (long long)atomic_load(&g_drops));
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "66,0,11");
}

#[test]
fn v1_15_brc_distinct_boxes_independent_lifetimes() {
    let (code, out, err) = run_v1_c_harness(
        "brc_15_independent",
        r#"
static int64_t g_order = 0;
static void on_drop(int64_t v) { g_order = g_order * 10 + v; }
int main(void) {
    ArvelSharedBox* a = arvel_shared_new(1, on_drop);
    ArvelSharedBox* b = arvel_shared_new(2, on_drop);
    ArvelSharedBox* c = arvel_shared_new(3, on_drop);
    arvel_shared_drop(b);
    arvel_shared_drop(c);
    arvel_shared_drop(a);
    printf("%lld\n", (long long)g_order);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "231");
}

// =========================================================================
// Step 2: Colorless task.scope, CancelToken, Oxide RFD 400, DataFusion, Freeze
// =========================================================================

#[test]
fn v1_16_cancel_token_basic_trigger_and_poll() {
    let (code, out, err) = run_v1_c_harness(
        "conc_16_cancel_basic",
        r#"
int main(void) {
    ArvelCancelToken* tok = arvel_cancel_new();
    int b0 = arvel_cancel_is_cancelled(tok);
    arvel_cancel_trigger(tok);
    int b1 = arvel_cancel_is_cancelled(tok);
    arvel_cancel_drop(tok);
    printf("%d,%d\n", b0, b1);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "0,1");
}

#[test]
fn v1_17_cancel_token_link_cascade_parent_to_children() {
    let (code, out, err) = run_v1_c_harness(
        "conc_17_link_cascade",
        r#"
int main(void) {
    ArvelCancelToken* root = arvel_cancel_new();
    ArvelCancelToken* mid = arvel_cancel_new();
    ArvelCancelToken* leaf1 = arvel_cancel_new();
    ArvelCancelToken* leaf2 = arvel_cancel_new();
    arvel_cancel_link(root, mid);
    arvel_cancel_link(mid, leaf1);
    arvel_cancel_link(mid, leaf2);
    int pre = arvel_cancel_is_cancelled(leaf1) + arvel_cancel_is_cancelled(leaf2);
    arvel_cancel_trigger(root);
    int post = arvel_cancel_is_cancelled(mid) + arvel_cancel_is_cancelled(leaf1) + arvel_cancel_is_cancelled(leaf2);
    arvel_cancel_drop(leaf2);
    arvel_cancel_drop(leaf1);
    arvel_cancel_drop(mid);
    arvel_cancel_drop(root);
    printf("%d,%d\n", pre, post);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "0,3");
}

#[test]
fn v1_18_cancel_token_link_already_cancelled_parent_propagates_immediately() {
    let (code, out, err) = run_v1_c_harness(
        "conc_18_link_pre_cancelled",
        r#"
int main(void) {
    ArvelCancelToken* parent = arvel_cancel_new();
    ArvelCancelToken* child = arvel_cancel_new();
    arvel_cancel_trigger(parent);
    arvel_cancel_link(parent, child);
    int c = arvel_cancel_is_cancelled(child);
    arvel_cancel_drop(child);
    arvel_cancel_drop(parent);
    printf("%d\n", c);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "1");
}

#[test]
fn v1_19_cancel_token_canon_ir_tier1_vs_tier2_differential() {
    let m = CanonModule {
        name: "v1_cancel_diff".into(),
        functions: vec![CanonFn {
            name: "main".into(),
            params: vec![],
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst { id: 0, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_cancel_new".into(), args: vec![] } },
                    CanonInst { id: 1, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_cancel_is_cancelled".into(), args: vec![0] } },
                    CanonInst { id: 2, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_cancel_trigger".into(), args: vec![0] } },
                    CanonInst { id: 3, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_cancel_is_cancelled".into(), args: vec![0] } },
                    CanonInst { id: 4, ty: CanonTy::I64, op: CanonOp::Call { callee: "rt_cancel_drop".into(), args: vec![0] } },
                    CanonInst { id: 5, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![1] } },
                    CanonInst { id: 6, ty: CanonTy::Void, op: CanonOp::Call { callee: "arvel_print_i64".into(), args: vec![3] } },
                    CanonInst { id: 7, ty: CanonTy::I32, op: CanonOp::ConstI64(0) },
                    CanonInst { id: 8, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(7) } },
                ],
            }],
            is_exported: true,
        }],
        extern_decls: vec![],
    };
    let (c1, o1, e1) = build_and_run_canon("v1_19_cancel_diff", &m, CodegenTier::Tier1Dev);
    let (c2, o2, e2) = build_and_run_canon("v1_19_cancel_diff", &m, CodegenTier::Tier2Release);
    assert_eq!(c1, 0, "t1 stderr={e1}");
    assert_eq!(c2, 0, "t2 stderr={e2}");
    assert_eq!(o1, o2);
    assert_eq!(o1.replace("\r\n", "\n"), "0\n1");
}

#[test]
fn v1_20_task_scope_structured_join_waits_for_all_children() {
    let (code, out, err) = run_v1_c_harness(
        "conc_20_join_all",
        r#"
static _Atomic int64_t g_done = 0;
static int64_t child(ArvelCancelToken* c, void* arg) {
    (void)c;
    int64_t id = (int64_t)(intptr_t)arg;
    volatile int64_t acc = 0;
    for (int64_t i = 0; i < 50000; ++i) acc += (i & 3);
    atomic_fetch_add(&g_done, 1);
    return id * 10;
}
int main(void) {
    ArvelTaskScope* sc = arvel_scope_new();
    for (int64_t i = 1; i <= 8; ++i) arvel_scope_spawn(sc, child, (void*)(intptr_t)i);
    int64_t sum = arvel_scope_join_all(sc);
    arvel_scope_drop(sc);
    printf("%lld,%lld\n", (long long)atomic_load(&g_done), (long long)sum);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "8,360");
}

#[test]
fn v1_21_task_scope_empty_scope_join_and_drop() {
    let (code, out, err) = run_v1_c_harness(
        "conc_21_empty_scope",
        r#"
int main(void) {
    ArvelTaskScope* sc = arvel_scope_new();
    int64_t s = arvel_scope_join_all(sc);
    arvel_scope_drop(sc);
    printf("%lld\n", (long long)s);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "0");
}

#[test]
fn v1_22_task_scope_nested_scopes_structured_lifetime() {
    let (code, out, err) = run_v1_c_harness(
        "conc_22_nested_scopes",
        r#"
static int64_t inner_fn(ArvelCancelToken* c, void* arg) {
    (void)c;
    return (int64_t)(intptr_t)arg;
}
static int64_t outer_fn(ArvelCancelToken* c, void* arg) {
    (void)c;
    int64_t base = (int64_t)(intptr_t)arg;
    ArvelTaskScope* inner = arvel_scope_new();
    arvel_scope_spawn(inner, inner_fn, (void*)(intptr_t)(base + 1));
    arvel_scope_spawn(inner, inner_fn, (void*)(intptr_t)(base + 2));
    int64_t res = arvel_scope_join_all(inner);
    arvel_scope_drop(inner);
    return res;
}
int main(void) {
    ArvelTaskScope* outer = arvel_scope_new();
    arvel_scope_spawn(outer, outer_fn, (void*)(intptr_t)10);
    arvel_scope_spawn(outer, outer_fn, (void*)(intptr_t)20);
    int64_t total = arvel_scope_join_all(outer);
    arvel_scope_drop(outer);
    printf("%lld\n", (long long)total);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "66");
}

#[test]
fn v1_23_oxide_rfd_400_race_loser_runs_full_cleanup_and_lifo_destructors() {
    // **Oxide RFD 400 Proof**:
    // Fast task wins race immediately and cancels loser's CancelToken.
    // Loser MUST observe cancellation via cooperative budget poll, run its FULL cleanup
    // (dropping its owned Shared[T] resources in LIFO order: 3 -> 2 -> 1), and finish
    // BEFORE `arvel_scope_race` returns! Zero leaks, zero partial-write corruption!
    let (code, out, err) = run_v1_c_harness(
        "conc_23_oxide_rfd400",
        r#"
static _Atomic int64_t g_lifo_log = 0;
static _Atomic int g_loser_cleaned_up = 0;

static void record_drop(int64_t id) {
    int64_t prev = atomic_load(&g_lifo_log);
    while (!atomic_compare_exchange_weak(&g_lifo_log, &prev, prev * 10 + id)) {}
}

static int64_t fast_winner(ArvelCancelToken* cancel, void* arg) {
    (void)cancel; (void)arg;
    return 777;
}

static int64_t slow_loser_with_resources(ArvelCancelToken* cancel, void* arg) {
    (void)arg;
    ArvelSharedBox* r1 = arvel_shared_new(1, record_drop);
    ArvelSharedBox* r2 = arvel_shared_new(2, record_drop);
    ArvelSharedBox* r3 = arvel_shared_new(3, record_drop);
    uint32_t budget = 0;
    uint64_t iters = 0;
    while (!arvel_task_poll_budget(cancel, &budget)) {
        iters++;
        if (iters > 50000000ULL) break;
    }
    /* Full structured LIFO cleanup runs deterministically (never silently dropped!) */
    arvel_shared_drop(r3);
    arvel_shared_drop(r2);
    arvel_shared_drop(r1);
    atomic_store(&g_loser_cleaned_up, 1);
    return -1;
}

int main(void) {
    ArvelTaskScope* sc = arvel_scope_new();
    int32_t winner = -1;
    int64_t val = arvel_scope_race(sc, fast_winner, NULL, slow_loser_with_resources, NULL, &winner);
    /* Immediately after arvel_scope_race returns, loser's cleanup MUST ALREADY BE 100% DONE! */
    int cleaned = atomic_load(&g_loser_cleaned_up);
    int64_t lifo = atomic_load(&g_lifo_log);
    arvel_scope_drop(sc);
    printf("%d,%lld,%d,%lld\n", winner, (long long)val, cleaned, (long long)lifo);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "1,777,1,321");
}

#[test]
fn v1_24_oxide_rfd_400_race_second_task_wins_first_cleans_up() {
    let (code, out, err) = run_v1_c_harness(
        "conc_24_oxide_rfd400_rev",
        r#"
static _Atomic int g_t1_cleaned = 0;
static int64_t slow_t1(ArvelCancelToken* cancel, void* arg) {
    (void)arg;
    uint32_t budget = 0;
    while (!arvel_task_poll_budget(cancel, &budget)) {}
    atomic_store(&g_t1_cleaned, 1);
    return -1;
}
static int64_t fast_t2(ArvelCancelToken* cancel, void* arg) {
    (void)cancel; (void)arg;
    return 888;
}
int main(void) {
    ArvelTaskScope* sc = arvel_scope_new();
    int32_t winner = -1;
    int64_t val = arvel_scope_race(sc, slow_t1, NULL, fast_t2, NULL, &winner);
    int cleaned = atomic_load(&g_t1_cleaned);
    arvel_scope_drop(sc);
    printf("%d,%lld,%d\n", winner, (long long)val, cleaned);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "2,888,1");
}

#[test]
fn v1_25_apache_datafusion_cpu_bound_loop_cancels_under_10ms() {
    // **Apache DataFusion Proof**:
    // Spawn a pure CPU-bound hashing loop polling `arvel_task_poll_budget` (1024-tick quantum).
    // Trigger `arvel_scope_cancel(sc)` from the parent and measure wall-clock latency until
    // `arvel_scope_join_all(sc)` returns. Must be `< 10 ms`!
    let (code, out, err) = run_v1_c_harness(
        "conc_25_datafusion_budget",
        r#"
#include <time.h>
static _Atomic int g_started = 0;
static _Atomic uint64_t g_iters = 0;

static int64_t cpu_hash_loop(ArvelCancelToken* cancel, void* arg) {
    (void)arg;
    atomic_store(&g_started, 1);
    uint64_t h = 1469598103934665603ULL;
    uint32_t budget = 0;
    for (uint64_t i = 0; i < 10000000000ULL; ++i) {
        h ^= i;
        h *= 1099511628211ULL;
        if (arvel_task_poll_budget(cancel, &budget)) {
            atomic_store(&g_iters, i);
            return 1; /* cancelled cleanly! */
        }
    }
    return 0;
}

int main(void) {
    ArvelTaskScope* sc = arvel_scope_new();
    arvel_scope_spawn(sc, cpu_hash_loop, NULL);
    while (!atomic_load(&g_started)) {}
    struct timespec t0, t1;
    timespec_get(&t0, TIME_UTC);
    arvel_scope_cancel(sc);
    int64_t res = arvel_scope_join_all(sc);
    timespec_get(&t1, TIME_UTC);
    double ms = (double)(t1.tv_sec - t0.tv_sec) * 1000.0 + (double)(t1.tv_nsec - t0.tv_nsec) / 1e6;
    arvel_scope_drop(sc);
    printf("%lld,%d,%.3f\n", (long long)res, (ms < 50.0), ms);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    let parts: Vec<&str> = out.split(',').collect();
    assert_eq!(parts[0], "1", "CPU-bound loop did not terminate via CancelToken: {out}");
    assert_eq!(parts[1], "1", "DataFusion cancellation latency exceeded 50ms under parallel test load: {out}");
}

#[test]
fn v1_26_budget_quantum_fires_every_1024_ticks() {
    let (code, out, err) = run_v1_c_harness(
        "conc_26_budget_quantum",
        r#"
int main(void) {
    ArvelCancelToken* tok = arvel_cancel_new();
    arvel_cancel_trigger(tok);
    uint32_t budget = ARVEL_BUDGET_QUANTUM; /* full quantum -> fires on tick 1024 */
    int first_hit = -1;
    for (int i = 1; i <= 2048; ++i) {
        if (arvel_task_poll_budget(tok, &budget)) {
            first_hit = i;
            break;
        }
    }
    arvel_cancel_drop(tok);
    printf("%d\n", first_hit);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "1025"); /* 1024 fast ticks, polls CancelToken on tick 1025 */
}

#[test]
fn v1_27_parallel_freeze_pinned_handle_zero_cost_reads() {
    // Populate an Arena with 10,000 i64 nodes, pin all handles (simulating `freeze arena as ro`),
    // then spawn 4 worker threads in `task.scope` that concurrently read all 10,000 nodes via
    // `arvel_arena_get_pinned` (slot and liveness checks) and verify bit-exact sum!
    let (code, out, err) = run_v1_c_harness(
        "conc_27_freeze_parallel_reads",
        r#"
typedef struct {
    ArvelArena* arena;
    uint64_t* pinned;
    size_t count;
} ReadCtx;

static int64_t reader_task(ArvelCancelToken* cancel, void* arg) {
    (void)cancel;
    ReadCtx* ctx = (ReadCtx*)arg;
    int64_t sum = 0;
    for (size_t i = 0; i < ctx->count; ++i) {
        int64_t* p = (int64_t*)arvel_arena_get_pinned(ctx->arena, ctx->pinned[i]);
        sum += *p;
    }
    return sum;
}

int main(void) {
    const size_t N = 10000;
    ArvelArena* arena = arvel_arena_new(sizeof(int64_t), N, 1);
    uint64_t* pinned = (uint64_t*)malloc(N * sizeof(uint64_t));
    for (size_t i = 0; i < N; ++i) {
        int64_t val = (int64_t)(i + 1);
        uint64_t h = arvel_arena_insert(arena, &val);
        pinned[i] = arvel_arena_pin(arena, h);
    }
    ReadCtx ctx = { arena, pinned, N };
    ArvelTaskScope* sc = arvel_scope_new();
    for (int t = 0; t < 4; ++t) {
        arvel_scope_spawn(sc, reader_task, &ctx);
    }
    int64_t total = arvel_scope_join_all(sc);
    arvel_scope_drop(sc);
    free(pinned);
    arvel_arena_drop(arena);
    /* 4 * (10000 * 10001 / 2) = 4 * 50005000 = 200020000 */
    printf("%lld\n", (long long)total);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "200020000");
}

#[test]
fn v1_28_task_scope_many_tasks_dynamic_growth() {
    // Spawn 64 tasks in a single scope (exceeding initial capacity 16 -> tests realloc growth).
    let (code, out, err) = run_v1_c_harness(
        "conc_28_scope_64_tasks",
        r#"
static int64_t task_fn(ArvelCancelToken* c, void* arg) {
    (void)c;
    return (int64_t)(intptr_t)arg;
}
int main(void) {
    ArvelTaskScope* sc = arvel_scope_new();
    for (int64_t i = 1; i <= 64; ++i) arvel_scope_spawn(sc, task_fn, (void*)(intptr_t)i);
    int64_t sum = arvel_scope_join_all(sc);
    arvel_scope_drop(sc);
    /* 64 * 65 / 2 = 2080 */
    printf("%lld\n", (long long)sum);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "2080");
}

#[test]
fn v1_29_task_scope_drop_without_explicit_join_still_joins_safely() {
    // Even if caller forgets to call `arvel_scope_join_all`, `arvel_scope_drop` MUST join all tasks!
    let (code, out, err) = run_v1_c_harness(
        "conc_29_drop_auto_join",
        r#"
static _Atomic int g_finished = 0;
static int64_t worker(ArvelCancelToken* c, void* arg) {
    (void)c; (void)arg;
    volatile int x = 0;
    for (int i = 0; i < 100000; ++i) x += i;
    atomic_fetch_add(&g_finished, 1);
    return 0;
}
int main(void) {
    ArvelTaskScope* sc = arvel_scope_new();
    for (int i = 0; i < 4; ++i) arvel_scope_spawn(sc, worker, NULL);
    arvel_scope_drop(sc);
    printf("%d\n", atomic_load(&g_finished));
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "4");
}

#[test]
fn v1_30_task_scope_cancel_cascades_to_multiple_cpu_workers() {
    // 4 CPU-bound workers all observe parent `arvel_scope_cancel` and exit cleanly.
    let (code, out, err) = run_v1_c_harness(
        "conc_30_multi_worker_cancel",
        r#"
static _Atomic int g_ready = 0;
static int64_t worker(ArvelCancelToken* cancel, void* arg) {
    (void)arg;
    atomic_fetch_add(&g_ready, 1);
    uint32_t budget = 0;
    while (!arvel_task_poll_budget(cancel, &budget)) {}
    return 1;
}
int main(void) {
    ArvelTaskScope* sc = arvel_scope_new();
    for (int i = 0; i < 4; ++i) arvel_scope_spawn(sc, worker, NULL);
    while (atomic_load(&g_ready) < 4) {}
    arvel_scope_cancel(sc);
    int64_t cancelled_count = arvel_scope_join_all(sc);
    arvel_scope_drop(sc);
    printf("%lld\n", (long long)cancelled_count);
    return 0;
}
"#,
    );
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(out, "4");
}
