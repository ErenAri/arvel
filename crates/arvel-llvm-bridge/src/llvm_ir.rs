//! Single Legalized LLVM IR Emitter from Verified `CanonModule` (`INV-10`, `P-12`).
//!
//! Guarantees:
//! - Zero `undef` and zero `poison` ever emitted.
//! - Zero `nsw`/`nuw` on wrapping arithmetic; checked overflow intrinsics + `@arvel_trap_overflow` on `Trap`.
//! - Explicit div-by-zero (`@arvel_trap_div_zero`) and `INT64_MIN / -1` (`@arvel_trap_overflow`) guards.
//! - Strict IEEE-754 floating-point (zero `fast`/`nnan`/`ninf`/`reassoc`), explicit `@llvm.fma.f64` & `CanonNan`.

use arvel_abi::{
    ArithMode, AtomicOrdering, CanonFn, CanonModule, CanonOp, CanonTy, CmpPred, verify_canon_module,
};
use std::fmt::Write;
use arvel_abi::canon_ir::{SliceOp, slice_intrinsic};
#[path = "loop_scan.rs"]
mod loop_scan;
#[path = "bare_asm.rs"]
mod bare_asm;
use loop_scan::Reduction;

// Harley–Seal (https://arxiv.org/abs/1611.07612). Each carry-save adder
// reduces three bit planes to parity and a carry of twice the weight.
// Emit in postorder so only one pending carry per level stays live.
fn emit_block_popcount(ir: &mut String) {
    const V: &str = "<4 x i64>";
    ir.push_str(r#"
declare <4 x i64> @llvm.ctpop.v4i64(<4 x i64>)
declare i64 @llvm.vector.reduce.add.v4i64(<4 x i64>)
define internal i64 @simd_popcount512_blocks(i64 %addr, i64 %blocks) alwaysinline {
entry:
  %empty = icmp sle i64 %blocks, 0
  br i1 %empty, label %zero, label %loop
zero:
  ret i64 0
loop:
  %left = phi i64 [ %blocks, %entry ], [ %dec, %loop ]
  %base = phi i64 [ %addr, %entry ], [ %next, %loop ]
  %acc = phi <4 x i64> [ zeroinitializer, %entry ], [ %sum, %loop ]
"#);
    for level in 0..4 {
        let last = 8 >> level;
        writeln!(ir, "  %s{level}_0 = phi {V} [ zeroinitializer, %entry ], [ %s{level}_{last}, %loop ]").unwrap();
    }
    for i in 1..=16 {
        writeln!(ir, "  %a{i} = add i64 %base, {}", (i - 1) * 32).unwrap();
        writeln!(ir, "  %p{i} = inttoptr i64 %a{i} to ptr").unwrap();
        writeln!(ir, "  %c0_{i} = load {V}, ptr %p{i}, align 1").unwrap();
        let mut j = i;
        let mut level = 0;
        while j % 2 == 0 {
            let a = format!("%s{level}_{}", j / 2 - 1);
            let b = format!("%c{level}_{}", j - 1);
            let c = format!("%c{level}_{j}");
            j /= 2;
            let id = format!("{level}_{j}");
            writeln!(ir, "  %x{id} = xor {V} {a}, {b}").unwrap();
            writeln!(ir, "  %s{id} = xor {V} %x{id}, {c}").unwrap();
            writeln!(ir, "  %u{id} = and {V} {a}, {b}").unwrap();
            writeln!(ir, "  %v{id} = and {V} %x{id}, {c}").unwrap();
            level += 1;
            writeln!(ir, "  %c{level}_{j} = or {V} %u{id}, %v{id}").unwrap();
        }
    }
    ir.push_str(r#"  %bits = call <4 x i64> @llvm.ctpop.v4i64(<4 x i64> %c4_1)
  %sum = add <4 x i64> %acc, %bits
  %next = add i64 %base, 512
  %dec = sub i64 %left, 1
  %done = icmp eq i64 %dec, 0
  br i1 %done, label %finish, label %loop
finish:
"#);
    // Weight each residual plane in parallel. Only the final result crosses
    // lanes, saving four horizontal reductions per invocation.
    let mut acc = "%sum".to_owned();
    for level in (0..4).rev() {
        let last = 8 >> level;
        writeln!(ir, "  %b{level} = call {V} @llvm.ctpop.v4i64({V} %s{level}_{last})").unwrap();
        writeln!(ir, "  %d{level} = add {V} {acc}, {acc}").unwrap();
        writeln!(ir, "  %r{level} = add {V} %d{level}, %b{level}").unwrap();
        acc = format!("%r{level}");
    }
    ir.push_str("  %total = call i64 @llvm.vector.reduce.add.v4i64(<4 x i64> %r0)\n  ret i64 %total\n}\n");
}

/// Emit one single legalized LLVM IR text module from a verified `CanonModule`.
pub fn emit_llvm_ir(module: &CanonModule) -> Result<String, String> {
    emit_llvm_ir_with_options(module, None, "baseline")
}

/// Emit legalized LLVM IR with optional DWARF5 debug metadata (`-g` / `-gsplit-dwarf`).
pub fn emit_llvm_ir_with_debug(
    module: &CanonModule,
    debug_source_file: Option<&str>,
) -> Result<String, String> {
    emit_llvm_ir_with_options(module, debug_source_file, "baseline")
}

/// Emit legalized LLVM IR with optional DWARF5 debug metadata and target CPU ISA hint.
pub fn emit_llvm_ir_with_options(
    module: &CanonModule,
    debug_source_file: Option<&str>,
    target_cpu: &str,
) -> Result<String, String> {
    emit_with_loop_scans(module, debug_source_file, target_cpu, true)
}

pub(crate) fn emit_with_loop_scans(
    module: &CanonModule,
    debug_source_file: Option<&str>,
    target_cpu: &str,
    loop_scans: bool,
) -> Result<String, String> {
    emit_target(module, debug_source_file, target_cpu, loop_scans, None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BareTarget {
    Riscv64,
    Aarch64,
    Thumbv7m,
}

impl BareTarget {
    pub fn triple(self) -> &'static str {
        match self {
            Self::Riscv64 => "riscv64-unknown-elf",
            Self::Aarch64 => "aarch64-none-elf",
            Self::Thumbv7m => "thumbv7m-none-eabi",
        }
    }
}

pub fn emit_rv64(module: &CanonModule) -> Result<String, String> {
    emit_bare(module, BareTarget::Riscv64)
}

pub fn emit_bare(module: &CanonModule, arch: BareTarget) -> Result<String, String> {
    emit_target(module, None, "baseline", false, Some(arch))
}

fn emit_target(
    module: &CanonModule,
    debug_source_file: Option<&str>,
    target_cpu: &str,
    loop_scans: bool,
    arch: Option<BareTarget>,
) -> Result<String, String> {
    if let Err(errs) = verify_canon_module(module) {
        return Err(format!("CanonIr verification failed: {errs:?}"));
    }

    let mut ir = String::with_capacity(4096);
    writeln!(ir, "; ModuleID = '{}'", module.name).unwrap();
    // LLVM keys internal profile records by source name. Keep it stable
    // when profile generation and use have different build directories.
    let source = module.name.replace('\\', "\\5C").replace('"', "\\22");
    writeln!(ir, "source_filename = \"{source}\"").unwrap();
    if let Some(target) = arch {
        writeln!(ir, "target triple = \"{}\"", target.triple()).unwrap();
        let fence = match target {
            BareTarget::Riscv64 => "fence iorw, iorw",
            BareTarget::Aarch64 | BareTarget::Thumbv7m => "dsb sy",
        };
        let hint = match target {
            BareTarget::Riscv64 => "nop",
            BareTarget::Aarch64 | BareTarget::Thumbv7m => "yield",
        };
        ir.push_str(&include_str!("bare_mmio.ll").replace("IO_BARRIER", fence).replace("CPU_RELAX", hint));
    } else {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        writeln!(ir, "target triple = \"x86_64-pc-windows-msvc\"").unwrap();
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        writeln!(ir, "target triple = \"x86_64-unknown-linux-gnu\"").unwrap();
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        writeln!(ir, "target triple = \"aarch64-unknown-linux-gnu\"").unwrap();
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        writeln!(ir, "target triple = \"arm64-apple-darwin\"").unwrap();
    }
    writeln!(ir).unwrap();

    // Standard V0 runtime & LLVM intrinsic declarations
    writeln!(ir, "; ---- ARVEL V0 Minimal Runtime Declarations (RL-5) ----").unwrap();
    writeln!(ir, "declare void @arvel_trap_overflow() cold noreturn").unwrap();
    writeln!(ir, "declare void @arvel_trap_div_zero() cold noreturn").unwrap();
    writeln!(ir, "declare void @arvel_trap_arena_stale() cold noreturn").unwrap();
    writeln!(ir, "declare void @arvel_trap_unreachable() cold noreturn").unwrap();
    writeln!(ir, "declare ptr @arvel_arena_new(i32, i32, i8)").unwrap();
    writeln!(ir, "declare void @arvel_arena_drop(ptr)").unwrap();
    writeln!(ir, "declare i64 @arvel_arena_insert(ptr, ptr) cold").unwrap();
    writeln!(ir, "declare i1 @arvel_arena_remove(ptr, i64, ptr)").unwrap();
    writeln!(ir, "declare i1 @arvel_arena_contains(ptr, i64)").unwrap();
    writeln!(ir, "declare ptr @arvel_arena_get_checked(ptr, i64)").unwrap();
    writeln!(ir, "declare i32 @arvel_arena_pin(ptr, i64)").unwrap();
    writeln!(ir, "declare ptr @arvel_arena_get_pinned(ptr, i32)").unwrap();
    writeln!(ir, "declare void @arvel_print_i64(i64)").unwrap();
    writeln!(ir, "declare void @arvel_print_u64_hex(i64)").unwrap();
    writeln!(ir, "declare void @arvel_print_f64(double)").unwrap();
    writeln!(ir, "declare i64 @rt_arena_new(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_arena_drop(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_arena_insert4(i64, i64, i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_arena_with2_swap(i64, i64, i64, i64, i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_buf_new(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_buf_zeros(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_buf_drop(i64)").unwrap();
    writeln!(ir, "declare void @arvel_buf_push(ptr, i64) cold").unwrap();
    writeln!(ir, "declare i64 @rt_fma_bits(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_fadd_bits(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_fdiv_bits(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_shared_new(i64)").unwrap();
    writeln!(ir, "declare ptr @arvel_shared_clone_slow(ptr) cold").unwrap();
    writeln!(ir, "declare void @arvel_shared_drop_slow(ptr) cold").unwrap();
    writeln!(ir, "@g_arvel_tls_tid = external thread_local global i64").unwrap();
    writeln!(ir, "declare i64 @rt_shared_get(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_shared_downgrade(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_weak_upgrade(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_weak_drop(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_cancel_new()").unwrap();
    writeln!(ir, "declare i64 @rt_cancel_drop(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_cancel_trigger(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_cancel_is_cancelled(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_print_i64(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_print_u64_hex(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_read_byte()").unwrap();
    writeln!(ir, "declare i64 @rt_write_byte(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_write_err_byte(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_exit(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_alloc(i64)").unwrap();
    writeln!(ir, "; ---- V4-OSS-BENCH-1 Dense u8/f32 Buffers & f32 Transcendental Shims ----").unwrap();
    writeln!(ir, "declare i64 @rt_u8buf_new(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_u8buf_zeros(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_u8buf_drop(i64)").unwrap();
    writeln!(ir, "declare void @arvel_u8buf_push(ptr, i64) cold").unwrap();
    writeln!(ir, "declare i64 @rt_f32buf_new(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f32buf_zeros(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f32buf_drop(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f32_exp(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f32_sin(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f32_cos(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f32_pow(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f32_to_i64_round(i64)").unwrap();
    writeln!(ir, "; ---- V6-GLOBAL-BENCH Dense f64 & i32 Buffers + f64 Formatting ----").unwrap();
    writeln!(ir, "declare i64 @rt_f64buf_new(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f64buf_zeros(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f64buf_drop(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f64buf_push_bits(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_f32buf_push_bits(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_i32buf_new(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_i32buf_zeros(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_i32buf_drop(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_i32buf_push(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_print_f64_fixed9(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_print_f64_fixed6(i64)").unwrap();
    writeln!(ir, "; ---- V7-BATCH-1 Pillar 2: Generational SoaArena ----").unwrap();
    writeln!(ir, "declare i64 @rt_soa_arena_new(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_soa_arena_insert(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_soa_arena_remove(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_soa_arena_get(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_soa_arena_len(i64)").unwrap();
    writeln!(ir, "declare i64 @rt_soa_arena_col_slice(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @rt_soa_arena_drop(i64)").unwrap();
    writeln!(ir, "; ---- V3-BATCH-2 Minimal OS PAL Declarations ----").unwrap();
    writeln!(ir, "declare i64 @pal_alloc(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_realloc(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_free(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_memcmp(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_cstr_len(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_write_stdout(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_write_stderr(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_read_stdin(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_fs_read_file(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_fs_write_file(i64, i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_fs_exists(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_fs_remove(i64, i64)
declare i64 @pal_mmap_readonly(i64, i64, i64)
declare i64 @pal_munmap(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_env_argc()").unwrap();
    writeln!(ir, "declare i64 @pal_env_argv(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_env_var(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_time_monotonic_ns()").unwrap();
    writeln!(ir, "declare i64 @pal_sleep_ms(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_mutex_new()").unwrap();
    writeln!(ir, "declare i64 @pal_mutex_lock(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_mutex_unlock(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_mutex_drop(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_chan_new(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_chan_send(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_chan_recv(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_chan_close(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_chan_drop(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_tcp_bind(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_tcp_local_port(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_tcp_accept(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_tcp_listener_close(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_tcp_connect(i64, i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_tcp_read(i64, i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_tcp_write_all(i64, i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_tcp_shutdown(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_tcp_close(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_scope_new()").unwrap();
    writeln!(ir, "declare i64 @pal_scope_cancel_token(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_scope_cancel(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_scope_join_all(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_scope_drop(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_scope_spawn_i64(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_cpu_count()").unwrap();
    writeln!(ir, "declare i64 @pal_open_socket_count()").unwrap();
    writeln!(ir, "; ---- V7-BATCH-1 Pillar 3: sink-Leased Zero-Copy io_uring PAL ----").unwrap();
    writeln!(ir, "declare i64 @pal_uring_new(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_kernel_active(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_register_buffers(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_fixed_bufs_active(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_register_file(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_fixed_files_active(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_unregister_files(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_leased_count(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_acquire_buf(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_buf_ptr(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_buf_release(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_open_file(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_close_file(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_submit_read(i64, i64, i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_submit_write(i64, i64, i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_submit_write_fsync_linked(i64, i64, i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_submit_fsync(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_submit_nop(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_submit_batch(i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_submit_and_wait(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_wait_one(i64, i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_cancel_and_drain(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @pal_uring_drop(i64)").unwrap();
    writeln!(ir).unwrap();

    // ---- Step 0: Inline LLVM GEP Hot-Path Intrinsics for Arena[T] & Buf (alwaysinline + !invariant.load) ----
    // ArvelBuf layout:   { ptr data (off 0), i64 len (off 8), i64 cap (off 16) }
    // ArvelArena layout: { ptr values (off 0), ptr meta (off 8), ptr free_next (off 16), i32 len (off 24), i32 cap (off 28), i32 elem_size (off 32) }
    ir.push_str(r#"define internal i64 @rt_shared_clone(i64 %b) alwaysinline {
entry:
  %isnull = icmp eq i64 %b, 0
  br i1 %isnull, label %ret0, label %chk
chk:
  %p = inttoptr i64 %b to ptr
  %owner = load i64, ptr %p, align 8
  %self = load i64, ptr @g_arvel_tls_tid, align 8
  %nz = icmp ne i64 %self, 0
  %eq = icmp eq i64 %owner, %self
  %fast = and i1 %nz, %eq
  br i1 %fast, label %fast_path, label %slow_path
fast_path:
  %lrc_p = getelementptr inbounds i8, ptr %p, i64 8
  %lrc = load i32, ptr %lrc_p, align 4
  %lrc1 = add i32 %lrc, 1
  store i32 %lrc1, ptr %lrc_p, align 4
  ret i64 %b
slow_path:
  %res = call ptr @arvel_shared_clone_slow(ptr %p)
  %ri = ptrtoint ptr %res to i64
  ret i64 %ri
ret0:
  ret i64 0
}

define internal i64 @rt_shared_drop(i64 %b) alwaysinline {
entry:
  %isnull = icmp eq i64 %b, 0
  br i1 %isnull, label %done, label %chk
chk:
  %p = inttoptr i64 %b to ptr
  %owner = load i64, ptr %p, align 8
  %self = load i64, ptr @g_arvel_tls_tid, align 8
  %nz = icmp ne i64 %self, 0
  %eq = icmp eq i64 %owner, %self
  %own = and i1 %nz, %eq
  br i1 %own, label %chk_rc, label %slow_path
chk_rc:
  %lrc_p = getelementptr inbounds i8, ptr %p, i64 8
  %lrc = load i32, ptr %lrc_p, align 4
  %gt1 = icmp ugt i32 %lrc, 1
  br i1 %gt1, label %fast_dec, label %slow_path
fast_dec:
  %lrc1 = sub i32 %lrc, 1
  store i32 %lrc1, ptr %lrc_p, align 4
  ret i64 0
slow_path:
  call void @arvel_shared_drop_slow(ptr %p)
  ret i64 0
done:
  ret i64 0
}

define internal i64 @rt_buf_data(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %r = ptrtoint ptr %d to i64
  ret i64 %r
}

define internal i64 @rt_buf_push(i64 %b, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %len_p = getelementptr inbounds i8, ptr %p, i64 8
  %cap_p = getelementptr inbounds i8, ptr %p, i64 16
  %len = load i64, ptr %len_p, align 8, !tbaa !14
  %cap = load i64, ptr %cap_p, align 8, !tbaa !14
  %has_room = icmp ult i64 %len, %cap
  br i1 %has_room, label %fast, label %slow, !prof !9
fast:
  %data = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i64, ptr %data, i64 %len
  store i64 %val, ptr %ep, align 8, !tbaa !17
  %nlen = add nuw i64 %len, 1
  store i64 %nlen, ptr %len_p, align 8, !tbaa !14
  ret i64 0
slow:
  call void @arvel_buf_push(ptr %p, i64 %val)
  ret i64 0
}

define internal i64 @rt_buf_len(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %len_p = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %len_p, align 8, !tbaa !14
  ret i64 %len
}

define internal i64 @rt_buf_pop(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %len_p = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %len_p, align 8, !tbaa !14
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %nlen = sub nuw i64 %len, 1
  store i64 %nlen, ptr %len_p, align 8, !tbaa !14
  %data = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i64, ptr %data, i64 %nlen
  %val = load i64, ptr %ep, align 8, !tbaa !17
  ret i64 %val
}

define internal i64 @rt_buf_get(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %len_p = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %len_p, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %data = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i64, ptr %data, i64 %idx
  %val = load i64, ptr %ep, align 8, !tbaa !17
  ret i64 %val
}

define internal i64 @rt_buf_set(i64 %b, i64 %idx, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %len_p = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %len_p, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %data = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i64, ptr %data, i64 %idx
  store i64 %val, ptr %ep, align 8, !tbaa !17
  ret i64 0
}

define internal ptr @arvel.checked.word(i64 %a, i64 %slot, i64 %word) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %ep = getelementptr inbounds i8, ptr %ap, i64 32
  %size = load i32, ptr %ep, align 4, !tbaa !15
  %words = lshr i32 %size, 3
  %n = zext i32 %words to i64
  %valid = icmp ult i64 %word, %n
  br i1 %valid, label %ok, label %trap, !prof !9
trap:
  call void @arvel_trap_arena_stale()
  unreachable
ok:
  %p = inttoptr i64 %slot to ptr
  %wp = getelementptr inbounds i64, ptr %p, i64 %word
  ret ptr %wp
}

define internal i64 @rt_arena_get(i64 %a, i64 %h, i64 %word) alwaysinline {
entry:
  %slot = call i64 @rt_arena_get_ptr(i64 %a, i64 %h)
  %wp = call ptr @arvel.checked.word(i64 %a, i64 %slot, i64 %word)
  %res = load i64, ptr %wp, align 1, !tbaa !17
  ret i64 %res
}

define internal i64 @rt_arena_set(i64 %a, i64 %h, i64 %word, i64 %val) alwaysinline {
entry:
  %slot = call i64 @rt_arena_get_ptr(i64 %a, i64 %h)
  %wp = call ptr @arvel.checked.word(i64 %a, i64 %slot, i64 %word)
  store i64 %val, ptr %wp, align 1, !tbaa !17
  ret i64 0
}

define internal i64 @rt_arena_pin(i64 %a, i64 %h) alwaysinline {
entry:
  %live = call i64 @rt_arena_contains(i64 %a, i64 %h)
  %ok = icmp ne i64 %live, 0
  %idx = and i64 %h, 4294967295
  %result = select i1 %ok, i64 %idx, i64 -1
  ret i64 %result
}

define internal i64 @rt_arena_get_pinned(i64 %a, i64 %ph, i64 %word) alwaysinline {
entry:
  %slot = call i64 @rt_arena_get_pinned_ptr(i64 %a, i64 %ph)
  %wp = call ptr @arvel.checked.word(i64 %a, i64 %slot, i64 %word)
  %res = load i64, ptr %wp, align 1, !tbaa !17
  ret i64 %res
}

define internal i64 @rt_arena_contains(i64 %a, i64 %h) alwaysinline {
entry:
  %a_ok = icmp ne i64 %a, 0
  %h_ok = icmp ne i64 %h, 0
  %ok0 = and i1 %a_ok, %h_ok
  br i1 %ok0, label %chk_len, label %no, !prof !9
chk_len:
  %ap = inttoptr i64 %a to ptr
  %idx64 = and i64 %h, 4294967295
  %idx32 = trunc i64 %idx64 to i32
  %hm64 = lshr i64 %h, 32
  %hm32 = trunc i64 %hm64 to i32
  %len_p = getelementptr inbounds i8, ptr %ap, i64 24
  %len32 = load i32, ptr %len_p, align 4, !tbaa !15
  %inb = icmp ult i32 %idx32, %len32
  %live = and i32 %hm32, 1
  %is_live = icmp ne i32 %live, 0
  %ok1 = and i1 %inb, %is_live
  br i1 %ok1, label %chk_gen, label %no, !prof !9
chk_gen:
  %meta_p = getelementptr inbounds i8, ptr %ap, i64 8
  %meta = load ptr, ptr %meta_p, align 8, !tbaa !15
  %mp = getelementptr inbounds i32, ptr %meta, i64 %idx64
  %cur_m = load i32, ptr %mp, align 4, !tbaa !16
  %eq = icmp eq i32 %cur_m, %hm32
  %res = zext i1 %eq to i64
  ret i64 %res
no:
  ret i64 0
}

define internal i64 @rt_arena_remove(i64 %a, i64 %h) alwaysinline {
entry:
  %ok = call i64 @rt_arena_contains(i64 %a, i64 %h)
  %is_ok = icmp ne i64 %ok, 0
  br i1 %is_ok, label %do_rem, label %fail, !prof !9
do_rem:
  %ap = inttoptr i64 %a to ptr
  %idx64 = and i64 %h, 4294967295
  %idx32 = trunc i64 %idx64 to i32
  %meta_p = getelementptr inbounds i8, ptr %ap, i64 8
  %meta = load ptr, ptr %meta_p, align 8, !tbaa !15
  %mp = getelementptr inbounds i32, ptr %meta, i64 %idx64
  %cur_m = load i32, ptr %mp, align 4, !tbaa !16
  %old_gen = and i32 %cur_m, 16777215
  %tag_p = getelementptr inbounds i8, ptr %ap, i64 44
  %tag8 = load i8, ptr %tag_p, align 1, !invariant.load !0, !tbaa !15
  %tag32 = zext i8 %tag8 to i32
  %tsh = shl i32 %tag32, 24
  %retire = icmp uge i32 %old_gen, 16777215
  br i1 %retire, label %do_retire, label %do_free, !prof !8
do_retire:
  store i32 %tsh, ptr %mp, align 4, !tbaa !16
  br label %dec_lc
do_free:
  %dg0 = add i32 %old_gen, 1
  %dead_gen = and i32 %dg0, 16777215
  %new_m = or i32 %tsh, %dead_gen
  store i32 %new_m, ptr %mp, align 4, !tbaa !16
  %fh_p = getelementptr inbounds i8, ptr %ap, i64 36
  %fh = load i32, ptr %fh_p, align 4, !tbaa !15
  %fn_p = getelementptr inbounds i8, ptr %ap, i64 16
  %fn_arr = load ptr, ptr %fn_p, align 8, !tbaa !15
  %fnslot = getelementptr inbounds i32, ptr %fn_arr, i64 %idx64
  store i32 %fh, ptr %fnslot, align 4, !tbaa !16
  store i32 %idx32, ptr %fh_p, align 4, !tbaa !15
  br label %dec_lc
dec_lc:
  %lc_p = getelementptr inbounds i8, ptr %ap, i64 40
  %lc = load i32, ptr %lc_p, align 4, !tbaa !15
  %nlc = sub i32 %lc, 1
  store i32 %nlc, ptr %lc_p, align 4, !tbaa !15
  ret i64 1
fail:
  ret i64 0
}

define internal i64 @rt_arena_insert_ptr(i64 %a, i64 %elem) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %ep = inttoptr i64 %elem to ptr
  %has_ep = icmp ne i64 %elem, 0
  br i1 %has_ep, label %chk_fl, label %slow, !prof !9
chk_fl:
  %fh_p = getelementptr inbounds i8, ptr %ap, i64 36
  %fh = load i32, ptr %fh_p, align 4, !tbaa !15
  %has_free = icmp ne i32 %fh, -1
  br i1 %has_free, label %pop_free, label %chk_bump
pop_free:
  %fidx64 = zext i32 %fh to i64
  %fn_p = getelementptr inbounds i8, ptr %ap, i64 16
  %fn_arr = load ptr, ptr %fn_p, align 8, !tbaa !15
  %fnslot = getelementptr inbounds i32, ptr %fn_arr, i64 %fidx64
  %next_fh = load i32, ptr %fnslot, align 4, !tbaa !16
  store i32 %next_fh, ptr %fh_p, align 4, !tbaa !15
  %fmeta_p = getelementptr inbounds i8, ptr %ap, i64 8
  %fmeta_arr = load ptr, ptr %fmeta_p, align 8, !tbaa !15
  %fmslot = getelementptr inbounds i32, ptr %fmeta_arr, i64 %fidx64
  %fold_m = load i32, ptr %fmslot, align 4, !tbaa !16
  %fold_g = and i32 %fold_m, 16777215
  %fnew_g0 = add i32 %fold_g, 1
  %fnew_g1 = or i32 %fnew_g0, 1
  %fnew_g = and i32 %fnew_g1, 16777215
  %ftag_p = getelementptr inbounds i8, ptr %ap, i64 44
  %ftag8 = load i8, ptr %ftag_p, align 1, !invariant.load !0, !tbaa !15
  %ftag32 = zext i8 %ftag8 to i32
  %ftsh = shl i32 %ftag32, 24
  %fmval = or i32 %ftsh, %fnew_g
  store i32 %fmval, ptr %fmslot, align 4, !tbaa !16
  br label %fast_copy
chk_bump:
  %len_p = getelementptr inbounds i8, ptr %ap, i64 24
  %len = load i32, ptr %len_p, align 4, !tbaa !15
  %cap_p = getelementptr inbounds i8, ptr %ap, i64 28
  %cap = load i32, ptr %cap_p, align 4, !tbaa !15
  %has_cap = icmp ult i32 %len, %cap
  br i1 %has_cap, label %do_bump, label %slow, !prof !9
do_bump:
  %nlen = add nuw i32 %len, 1
  store i32 %nlen, ptr %len_p, align 4, !tbaa !15
  %bidx64 = zext i32 %len to i64
  %btag_p = getelementptr inbounds i8, ptr %ap, i64 44
  %btag8 = load i8, ptr %btag_p, align 1, !invariant.load !0, !tbaa !15
  %btag32 = zext i8 %btag8 to i32
  %btsh = shl i32 %btag32, 24
  %bmval = or i32 %btsh, 1
  %bmeta_p = getelementptr inbounds i8, ptr %ap, i64 8
  %bmeta_arr = load ptr, ptr %bmeta_p, align 8, !tbaa !15
  %bmslot = getelementptr inbounds i32, ptr %bmeta_arr, i64 %bidx64
  store i32 %bmval, ptr %bmslot, align 4, !tbaa !16
  br label %fast_copy
fast_copy:
  %idx64 = phi i64 [ %fidx64, %pop_free ], [ %bidx64, %do_bump ]
  %mval = phi i32 [ %fmval, %pop_free ], [ %bmval, %do_bump ]
  %vals = load ptr, ptr %ap, align 8, !tbaa !15
  %esz_p = getelementptr inbounds i8, ptr %ap, i64 32
  %esz32 = load i32, ptr %esz_p, align 4, !invariant.load !0, !tbaa !15
  %esz64 = zext i32 %esz32 to i64
  %boff = mul nuw i64 %idx64, %esz64
  %dst = getelementptr inbounds i8, ptr %vals, i64 %boff
  switch i32 %esz32, label %copy_generic [
    i32 8, label %copy8
    i32 16, label %copy16
    i32 24, label %copy24
    i32 32, label %copy32
  ]
copy8:
  %w8_0 = load i64, ptr %ep, align 1
  store i64 %w8_0, ptr %dst, align 8, !tbaa !17
  br label %copy_done
copy16:
  %w16_0 = load i64, ptr %ep, align 1
  %ep16_1 = getelementptr inbounds i8, ptr %ep, i64 8
  %w16_1 = load i64, ptr %ep16_1, align 1
  store i64 %w16_0, ptr %dst, align 8, !tbaa !17
  %d16_1 = getelementptr inbounds i8, ptr %dst, i64 8
  store i64 %w16_1, ptr %d16_1, align 8, !tbaa !17
  br label %copy_done
copy24:
  %w24_0 = load i64, ptr %ep, align 1
  %ep24_1 = getelementptr inbounds i8, ptr %ep, i64 8
  %w24_1 = load i64, ptr %ep24_1, align 1
  %ep24_2 = getelementptr inbounds i8, ptr %ep, i64 16
  %w24_2 = load i64, ptr %ep24_2, align 1
  store i64 %w24_0, ptr %dst, align 8, !tbaa !17
  %d24_1 = getelementptr inbounds i8, ptr %dst, i64 8
  store i64 %w24_1, ptr %d24_1, align 8, !tbaa !17
  %d24_2 = getelementptr inbounds i8, ptr %dst, i64 16
  store i64 %w24_2, ptr %d24_2, align 8, !tbaa !17
  br label %copy_done
copy32:
  %w32_0 = load i64, ptr %ep, align 1
  %ep32_1 = getelementptr inbounds i8, ptr %ep, i64 8
  %w32_1 = load i64, ptr %ep32_1, align 1
  %ep32_2 = getelementptr inbounds i8, ptr %ep, i64 16
  %w32_2 = load i64, ptr %ep32_2, align 1
  %ep32_3 = getelementptr inbounds i8, ptr %ep, i64 24
  %w32_3 = load i64, ptr %ep32_3, align 1
  store i64 %w32_0, ptr %dst, align 8, !tbaa !17
  %d32_1 = getelementptr inbounds i8, ptr %dst, i64 8
  store i64 %w32_1, ptr %d32_1, align 8, !tbaa !17
  %d32_2 = getelementptr inbounds i8, ptr %dst, i64 16
  store i64 %w32_2, ptr %d32_2, align 8, !tbaa !17
  %d32_3 = getelementptr inbounds i8, ptr %dst, i64 24
  store i64 %w32_3, ptr %d32_3, align 8, !tbaa !17
  br label %copy_done
copy_generic:
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %dst, ptr align 1 %ep, i64 %esz64, i1 false)
  br label %copy_done
copy_done:
  %lc_p = getelementptr inbounds i8, ptr %ap, i64 40
  %lc = load i32, ptr %lc_p, align 4, !tbaa !15
  %nlc = add nuw i32 %lc, 1
  store i32 %nlc, ptr %lc_p, align 4, !tbaa !15
  %m64 = zext i32 %mval to i64
  %msh = shl i64 %m64, 32
  %h = or i64 %msh, %idx64
  ret i64 %h
slow:
  %sh = call i64 @arvel_arena_insert(ptr %ap, ptr %ep)
  ret i64 %sh
}

define internal i64 @rt_arena_get_ptr(i64 %a, i64 %h) alwaysinline {
entry:
  %live = call i64 @rt_arena_contains(i64 %a, i64 %h)
  %ok = icmp ne i64 %live, 0
  br i1 %ok, label %read, label %trap, !prof !9
trap:
  call void @arvel_trap_arena_stale()
  unreachable
read:
  %ap = inttoptr i64 %a to ptr
  %idx64 = and i64 %h, 4294967295
  %vals = load ptr, ptr %ap, align 8, !tbaa !15
  %esz_p = getelementptr inbounds i8, ptr %ap, i64 32
  %esz32 = load i32, ptr %esz_p, align 4, !tbaa !15
  %esz64 = zext i32 %esz32 to i64
  %byte_off = mul nuw i64 %idx64, %esz64
  %slot_p = getelementptr inbounds i8, ptr %vals, i64 %byte_off
  %res = ptrtoint ptr %slot_p to i64
  ret i64 %res
}

define internal i64 @rt_arena_set_ptr(i64 %a, i64 %h, i64 %elem) alwaysinline {
entry:
  %slot = call i64 @rt_arena_get_ptr(i64 %a, i64 %h)
  %slot_p = inttoptr i64 %slot to ptr
  %ap = inttoptr i64 %a to ptr
  %esz_p = getelementptr inbounds i8, ptr %ap, i64 32
  %esz32 = load i32, ptr %esz_p, align 4, !tbaa !15
  %esz64 = zext i32 %esz32 to i64
  %src_p = inttoptr i64 %elem to ptr
  call void @llvm.memcpy.p0.p0.i64(ptr %slot_p, ptr %src_p, i64 %esz64, i1 false)
  ret i64 0
}

define internal i64 @rt_arena_get_pinned_ptr(i64 %a, i64 %ph) alwaysinline {
entry:
  %null = icmp eq i64 %a, 0
  br i1 %null, label %trap, label %bounds, !prof !8
bounds:
  %ap = inttoptr i64 %a to ptr
  %lp = getelementptr inbounds i8, ptr %ap, i64 24
  %len = load i32, ptr %lp, align 4, !tbaa !15
  %n = zext i32 %len to i64
  %valid = icmp ult i64 %ph, %n
  br i1 %valid, label %check, label %trap, !prof !9
check:
  %mp = getelementptr inbounds i8, ptr %ap, i64 8
  %meta = load ptr, ptr %mp, align 8, !tbaa !15
  %slot = getelementptr inbounds i32, ptr %meta, i64 %ph
  %generation = load i32, ptr %slot, align 4, !tbaa !16
  %live = trunc i32 %generation to i1
  br i1 %live, label %read, label %trap, !prof !9
trap:
  call void @arvel_trap_arena_stale()
  unreachable
read:
  %vals = load ptr, ptr %ap, align 8, !tbaa !15
  %ep = getelementptr inbounds i8, ptr %ap, i64 32
  %size = load i32, ptr %ep, align 4, !tbaa !15
  %stride = zext i32 %size to i64
  %off = mul nuw i64 %ph, %stride
  %p = getelementptr inbounds i8, ptr %vals, i64 %off
  %res = ptrtoint ptr %p to i64
  ret i64 %res
}

; ---- V4-OSS-BENCH-1 Inline Dense Memory, u8/f32 Buffers & Strict IEEE-754 f32 Ops ----
define internal i64 @pal_load_u8(i64 %addr) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %b = load i8, ptr %p, align 1, !tbaa !17
  %r = zext i8 %b to i64
  ret i64 %r
}
define internal i64 @pal_store_u8(i64 %addr, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %b = trunc i64 %val to i8
  store i8 %b, ptr %p, align 1, !tbaa !17
  ret i64 0
}
define internal i64 @pal_load_i64(i64 %addr) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %v = load i64, ptr %p, align 8, !tbaa !17
  ret i64 %v
}
define internal i64 @pal_store_i64(i64 %addr, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  store i64 %val, ptr %p, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @pal_memcpy(i64 %dst, i64 %src, i64 %len) alwaysinline {
entry:
  %dp = inttoptr i64 %dst to ptr
  %sp = inttoptr i64 %src to ptr
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %dp, ptr align 1 %sp, i64 %len, i1 false)
  ret i64 0
}
define internal i64 @rt_load_u8(i64 %addr) alwaysinline {
entry:
  %r = call i64 @pal_load_u8(i64 %addr)
  ret i64 %r
}
define internal i64 @rt_store_u8(i64 %addr, i64 %val) alwaysinline {
entry:
  %r = call i64 @pal_store_u8(i64 %addr, i64 %val)
  ret i64 %r
}
define internal i64 @rt_load_i64(i64 %addr) alwaysinline {
entry:
  %r = call i64 @pal_load_i64(i64 %addr)
  ret i64 %r
}
define internal i64 @rt_store_i64(i64 %addr, i64 %val) alwaysinline {
entry:
  %r = call i64 @pal_store_i64(i64 %addr, i64 %val)
  ret i64 %r
}
define internal i64 @rt_lshr64(i64 %word, i64 %distance) alwaysinline {
entry:
  %shift = and i64 %distance, 63
  %result = lshr i64 %word, %shift
  ret i64 %result
}
define internal i64 @rt_store_u32(i64 %addr, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %word = trunc i64 %val to i32
  store i32 %word, ptr %p, align 1, !tbaa !17
  ret i64 0
}
define internal i64 @rt_store_u64_le(i64 %addr, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  store i64 %val, ptr %p, align 1, !tbaa !17
  ret i64 0
}
define internal i64 @rt_load_u32(i64 %addr) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %v = load i32, ptr %p, align 1, !tbaa !17
  %r = zext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_load_i32(i64 %addr) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %v = load i32, ptr %p, align 1, !tbaa !17
  %r = sext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_load_f32_bits(i64 %addr) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %v = load i32, ptr %p, align 4, !tbaa !17
  %r = zext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_store_f32_bits(i64 %addr, i64 %bits) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %v = trunc i64 %bits to i32
  store i32 %v, ptr %p, align 4, !tbaa !17
  ret i64 0
}

; Dense contiguous u8 buffer (1 byte/elem, bounds-checked with cold trap)
define internal i64 @rt_u8buf_len(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  ret i64 %len
}
define internal i64 @rt_u8buf_data(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %r = ptrtoint ptr %d to i64
  ret i64 %r
}
define internal i64 @rt_u8buf_push(i64 %b, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %cp = getelementptr inbounds i8, ptr %p, i64 16
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %cap = load i64, ptr %cp, align 8, !tbaa !14
  %room = icmp ult i64 %len, %cap
  br i1 %room, label %fast, label %slow, !prof !9
fast:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i8, ptr %d, i64 %len
  %bv = trunc i64 %val to i8
  store i8 %bv, ptr %ep, align 1, !tbaa !17
  %nlen = add nuw i64 %len, 1
  store i64 %nlen, ptr %lp, align 8, !tbaa !14
  ret i64 0
slow:
  call void @arvel_u8buf_push(ptr %p, i64 %val)
  ret i64 0
}
define internal i64 @rt_u8buf_get(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i8, ptr %d, i64 %idx
  %bv = load i8, ptr %ep, align 1, !tbaa !17
  %r = zext i8 %bv to i64
  ret i64 %r
}
define internal i64 @rt_u8buf_set(i64 %b, i64 %idx, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i8, ptr %d, i64 %idx
  %bv = trunc i64 %val to i8
  store i8 %bv, ptr %ep, align 1, !tbaa !17
  ret i64 0
}
define internal i64 @rt_u8buf_get_u32(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %end = add i64 %idx, 4
  %oob = icmp ugt i64 %end, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i8, ptr %d, i64 %idx
  %v = load i32, ptr %ep, align 1, !tbaa !17
  %r = zext i32 %v to i64
  ret i64 %r
}

; Dense contiguous f32 buffer (4 bytes/elem, bounds-checked with cold trap)
define internal i64 @rt_f32buf_len(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  ret i64 %len
}
define internal i64 @rt_f32buf_data(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %r = ptrtoint ptr %d to i64
  ret i64 %r
}
define internal i64 @rt_f32buf_get_bits(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds float, ptr %d, i64 %idx
  %v = load i32, ptr %ep, align 4, !tbaa !17
  %r = zext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_f32buf_set_bits(i64 %b, i64 %idx, i64 %bits) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds float, ptr %d, i64 %idx
  %v = trunc i64 %bits to i32
  store i32 %v, ptr %ep, align 4, !tbaa !17
  ret i64 0
}
; Compiler-only preheader-guarded unchecked dense buffer accessors (Pillar 1B ODeSSy loop versioning)
define internal i64 @rt_buf_get_unchecked(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i64, ptr %d, i64 %idx
  %v = load i64, ptr %ep, align 8, !tbaa !17
  ret i64 %v
}
define internal i64 @rt_buf_set_unchecked(i64 %b, i64 %idx, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i64, ptr %d, i64 %idx
  store i64 %val, ptr %ep, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @rt_u8buf_get_unchecked(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i8, ptr %d, i64 %idx
  %v = load i8, ptr %ep, align 1, !tbaa !17
  %r = zext i8 %v to i64
  ret i64 %r
}
define internal i64 @rt_u8buf_set_unchecked(i64 %b, i64 %idx, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i8, ptr %d, i64 %idx
  %v = trunc i64 %val to i8
  store i8 %v, ptr %ep, align 1, !tbaa !17
  ret i64 0
}
define internal i64 @rt_f32buf_get_bits_unchecked(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds float, ptr %d, i64 %idx
  %v = load i32, ptr %ep, align 4, !tbaa !17
  %r = zext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_f32buf_set_bits_unchecked(i64 %b, i64 %idx, i64 %bits) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds float, ptr %d, i64 %idx
  %v = trunc i64 %bits to i32
  store i32 %v, ptr %ep, align 4, !tbaa !17
  ret i64 0
}

; Dense contiguous f64 buffer (8 bytes/elem, bounds-checked with cold trap)
define internal i64 @rt_f64buf_len(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  ret i64 %len
}
define internal i64 @rt_f64buf_data(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %r = ptrtoint ptr %d to i64
  ret i64 %r
}
define internal i64 @rt_f64buf_get_bits(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds double, ptr %d, i64 %idx
  %v = load i64, ptr %ep, align 8, !tbaa !17
  ret i64 %v
}
define internal i64 @rt_f64buf_set_bits(i64 %b, i64 %idx, i64 %bits) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds double, ptr %d, i64 %idx
  store i64 %bits, ptr %ep, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @rt_f64buf_get_bits_unchecked(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds double, ptr %d, i64 %idx
  %v = load i64, ptr %ep, align 8, !tbaa !17
  ret i64 %v
}
define internal i64 @rt_f64buf_set_bits_unchecked(i64 %b, i64 %idx, i64 %bits) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds double, ptr %d, i64 %idx
  store i64 %bits, ptr %ep, align 8, !tbaa !17
  ret i64 0
}

; Dense contiguous i32 buffer (4 bytes/elem, bounds-checked with cold trap)
define internal i64 @rt_i32buf_len(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  ret i64 %len
}
define internal i64 @rt_i32buf_data(i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %r = ptrtoint ptr %d to i64
  ret i64 %r
}
define internal i64 @rt_i32buf_get(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i32, ptr %d, i64 %idx
  %v = load i32, ptr %ep, align 4, !tbaa !17
  %r = sext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_i32buf_set(i64 %b, i64 %idx, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i32, ptr %d, i64 %idx
  %v = trunc i64 %val to i32
  store i32 %v, ptr %ep, align 4, !tbaa !17
  ret i64 0
}
define internal i64 @rt_i32buf_get_unchecked(i64 %b, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i32, ptr %d, i64 %idx
  %v = load i32, ptr %ep, align 4, !tbaa !17
  %r = sext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_i32buf_set_unchecked(i64 %b, i64 %idx, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %b to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i32, ptr %d, i64 %idx
  %v = trunc i64 %val to i32
  store i32 %v, ptr %ep, align 4, !tbaa !17
  ret i64 0
}
define internal i64 @rt_f64_load(i64 %ptr, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %ep = getelementptr inbounds double, ptr %p, i64 %idx
  %v = load i64, ptr %ep, align 8, !tbaa !17
  ret i64 %v
}
define internal i64 @rt_f64_store(i64 %ptr, i64 %idx, i64 %bits) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %ep = getelementptr inbounds double, ptr %p, i64 %idx
  store i64 %bits, ptr %ep, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @rt_i32_load(i64 %ptr, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %ep = getelementptr inbounds i32, ptr %p, i64 %idx
  %v = load i32, ptr %ep, align 4, !tbaa !17
  %r = sext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_i32_store(i64 %ptr, i64 %idx, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %ep = getelementptr inbounds i32, ptr %p, i64 %idx
  %v = trunc i64 %val to i32
  store i32 %v, ptr %ep, align 4, !tbaa !17
  ret i64 0
}

; Strict IEEE-754 f64 scalar operations (zero -ffast-math, bit-exact Tier-1 == Tier-2)
define internal i64 @rt_f64_add(i64 %a, i64 %b) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %bf = bitcast i64 %b to double
  %rf = fadd double %af, %bf
  %r = bitcast double %rf to i64
  ret i64 %r
}
define internal i64 @rt_f64_sub(i64 %a, i64 %b) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %bf = bitcast i64 %b to double
  %rf = fsub double %af, %bf
  %r = bitcast double %rf to i64
  ret i64 %r
}
define internal i64 @rt_f64_mul(i64 %a, i64 %b) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %bf = bitcast i64 %b to double
  %rf = fmul double %af, %bf
  %r = bitcast double %rf to i64
  ret i64 %r
}
define internal i64 @rt_f64_div(i64 %a, i64 %b) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %bf = bitcast i64 %b to double
  %rf = fdiv double %af, %bf
  %r = bitcast double %rf to i64
  ret i64 %r
}
define internal i64 @rt_f64_neg(i64 %a) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %rf = fneg double %af
  %r = bitcast double %rf to i64
  ret i64 %r
}
define internal i64 @rt_f64_sqrt(i64 %a) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %rf = call double @llvm.sqrt.f64(double %af)
  %r = bitcast double %rf to i64
  ret i64 %r
}
define internal i64 @rt_f64_fma(i64 %a, i64 %b, i64 %c) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %bf = bitcast i64 %b to double
  %cf = bitcast i64 %c to double
  %rf = call double @llvm.fma.f64(double %af, double %bf, double %cf)
  %r = bitcast double %rf to i64
  ret i64 %r
}
define internal i64 @rt_f64_from_i64(i64 %v) alwaysinline {
entry:
  %df = sitofp i64 %v to double
  %r = bitcast double %df to i64
  ret i64 %r
}
define internal i64 @rt_f64_to_i64(i64 %a) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %r = fptosi double %af to i64
  ret i64 %r
}
define internal i64 @rt_f64_lt(i64 %a, i64 %b) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %bf = bitcast i64 %b to double
  %c = fcmp olt double %af, %bf
  %r = zext i1 %c to i64
  ret i64 %r
}
define internal i64 @rt_f64_le(i64 %a, i64 %b) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %bf = bitcast i64 %b to double
  %c = fcmp ole double %af, %bf
  %r = zext i1 %c to i64
  ret i64 %r
}
define internal i64 @rt_f64_gt(i64 %a, i64 %b) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %bf = bitcast i64 %b to double
  %c = fcmp ogt double %af, %bf
  %r = zext i1 %c to i64
  ret i64 %r
}
define internal i64 @rt_f64_ge(i64 %a, i64 %b) alwaysinline {
entry:
  %af = bitcast i64 %a to double
  %bf = bitcast i64 %b to double
  %c = fcmp oge double %af, %bf
  %r = zext i1 %c to i64
  ret i64 %r
}

; Strict IEEE-754 f32 arithmetic & explicit @llvm.fma.f32 / @llvm.sqrt.f32 (INV-10)
define internal i64 @rt_f32_add(i64 %a, i64 %b) alwaysinline {
entry:
  %a32 = trunc i64 %a to i32
  %b32 = trunc i64 %b to i32
  %af = bitcast i32 %a32 to float
  %bf = bitcast i32 %b32 to float
  %rf = fadd float %af, %bf
  %r32 = bitcast float %rf to i32
  %r = zext i32 %r32 to i64
  ret i64 %r
}
define internal i64 @rt_f32_sub(i64 %a, i64 %b) alwaysinline {
entry:
  %a32 = trunc i64 %a to i32
  %b32 = trunc i64 %b to i32
  %af = bitcast i32 %a32 to float
  %bf = bitcast i32 %b32 to float
  %rf = fsub float %af, %bf
  %r32 = bitcast float %rf to i32
  %r = zext i32 %r32 to i64
  ret i64 %r
}
define internal i64 @rt_f32_mul(i64 %a, i64 %b) alwaysinline {
entry:
  %a32 = trunc i64 %a to i32
  %b32 = trunc i64 %b to i32
  %af = bitcast i32 %a32 to float
  %bf = bitcast i32 %b32 to float
  %rf = fmul float %af, %bf
  %r32 = bitcast float %rf to i32
  %r = zext i32 %r32 to i64
  ret i64 %r
}
define internal i64 @rt_f32_div(i64 %a, i64 %b) alwaysinline {
entry:
  %a32 = trunc i64 %a to i32
  %b32 = trunc i64 %b to i32
  %af = bitcast i32 %a32 to float
  %bf = bitcast i32 %b32 to float
  %rf = fdiv float %af, %bf
  %r32 = bitcast float %rf to i32
  %r = zext i32 %r32 to i64
  ret i64 %r
}
define internal i64 @rt_f32_fma(i64 %a, i64 %b, i64 %c) alwaysinline {
entry:
  %a32 = trunc i64 %a to i32
  %b32 = trunc i64 %b to i32
  %c32 = trunc i64 %c to i32
  %af = bitcast i32 %a32 to float
  %bf = bitcast i32 %b32 to float
  %cf = bitcast i32 %c32 to float
  %rf = call float @llvm.fma.f32(float %af, float %bf, float %cf)
  %r32 = bitcast float %rf to i32
  %r = zext i32 %r32 to i64
  ret i64 %r
}
define internal i64 @rt_f32_sqrt(i64 %a) alwaysinline {
entry:
  %a32 = trunc i64 %a to i32
  %af = bitcast i32 %a32 to float
  %rf = call float @llvm.sqrt.f32(float %af)
  %r32 = bitcast float %rf to i32
  %r = zext i32 %r32 to i64
  ret i64 %r
}
define internal i64 @rt_f32_neg(i64 %a) alwaysinline {
entry:
  %r = xor i64 %a, 2147483648
  ret i64 %r
}
define internal i64 @rt_f32_lt(i64 %a, i64 %b) alwaysinline {
entry:
  %a32 = trunc i64 %a to i32
  %b32 = trunc i64 %b to i32
  %af = bitcast i32 %a32 to float
  %bf = bitcast i32 %b32 to float
  %c = fcmp olt float %af, %bf
  %r = zext i1 %c to i64
  ret i64 %r
}
define internal i64 @rt_f32_gt(i64 %a, i64 %b) alwaysinline {
entry:
  %a32 = trunc i64 %a to i32
  %b32 = trunc i64 %b to i32
  %af = bitcast i32 %a32 to float
  %bf = bitcast i32 %b32 to float
  %c = fcmp ogt float %af, %bf
  %r = zext i1 %c to i64
  ret i64 %r
}
define internal i64 @rt_f32_from_i64(i64 %x) alwaysinline {
entry:
  %f = sitofp i64 %x to float
  %u = bitcast float %f to i32
  %r = zext i32 %u to i64
  ret i64 %r
}

; ---- Pillar 2 (V5): Portable Deterministic SIMD (`f32x8`, `u8x16`) ----
declare <8 x float> @llvm.fma.v8f32(<8 x float>, <8 x float>, <8 x float>)
declare <4 x double> @llvm.fma.v4f64(<4 x double>, <4 x double>, <4 x double>)
declare i64 @llvm.cttz.i64(i64, i1)
declare void @llvm.prefetch.p0(ptr, i32, i32, i32)

define internal i64 @simd_f32x8_load(i64 %src, i64 %off, i64 %dst_v) alwaysinline {
entry:
  %sp = inttoptr i64 %src to ptr
  %ep = getelementptr inbounds float, ptr %sp, i64 %off
  %v = load <8 x float>, ptr %ep, align 4, !tbaa !17
  %dp = inttoptr i64 %dst_v to ptr
  store <8 x float> %v, ptr %dp, align 4, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f32x8_store(i64 %dst, i64 %off, i64 %src_v) alwaysinline {
entry:
  %sp = inttoptr i64 %src_v to ptr
  %v = load <8 x float>, ptr %sp, align 4, !tbaa !17
  %dp = inttoptr i64 %dst to ptr
  %ep = getelementptr inbounds float, ptr %dp, i64 %off
  store <8 x float> %v, ptr %ep, align 4, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f32x8_splat(i64 %bits, i64 %dst_v) alwaysinline {
entry:
  %u = trunc i64 %bits to i32
  %f = bitcast i32 %u to float
  %v0 = insertelement <8 x float> zeroinitializer, float %f, i32 0
  %v = shufflevector <8 x float> %v0, <8 x float> zeroinitializer, <8 x i32> zeroinitializer
  %dp = inttoptr i64 %dst_v to ptr
  store <8 x float> %v, ptr %dp, align 4, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f32x8_add(i64 %a, i64 %b, i64 %dst) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %bp = inttoptr i64 %b to ptr
  %dp = inttoptr i64 %dst to ptr
  %va = load <8 x float>, ptr %ap, align 4, !tbaa !17
  %vb = load <8 x float>, ptr %bp, align 4, !tbaa !17
  %vr = fadd <8 x float> %va, %vb
  store <8 x float> %vr, ptr %dp, align 4, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f32x8_mul(i64 %a, i64 %b, i64 %dst) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %bp = inttoptr i64 %b to ptr
  %dp = inttoptr i64 %dst to ptr
  %va = load <8 x float>, ptr %ap, align 4, !tbaa !17
  %vb = load <8 x float>, ptr %bp, align 4, !tbaa !17
  %vr = fmul <8 x float> %va, %vb
  store <8 x float> %vr, ptr %dp, align 4, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f32x8_fma(i64 %a, i64 %b, i64 %c, i64 %dst) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %bp = inttoptr i64 %b to ptr
  %cp = inttoptr i64 %c to ptr
  %dp = inttoptr i64 %dst to ptr
  %va = load <8 x float>, ptr %ap, align 4, !tbaa !17
  %vb = load <8 x float>, ptr %bp, align 4, !tbaa !17
  %vc = load <8 x float>, ptr %cp, align 4, !tbaa !17
  %vr = call <8 x float> @llvm.fma.v8f32(<8 x float> %va, <8 x float> %vb, <8 x float> %vc)
  store <8 x float> %vr, ptr %dp, align 4, !tbaa !17
  ret i64 0
}
define internal float @__arvel_f32x8_tree_sum(<8 x float> %v) alwaysinline {
entry:
  %lo4 = shufflevector <8 x float> %v, <8 x float> zeroinitializer, <4 x i32> <i32 0, i32 1, i32 2, i32 3>
  %hi4 = shufflevector <8 x float> %v, <8 x float> zeroinitializer, <4 x i32> <i32 4, i32 5, i32 6, i32 7>
  %s4 = fadd <4 x float> %lo4, %hi4
  %lo2 = shufflevector <4 x float> %s4, <4 x float> zeroinitializer, <2 x i32> <i32 0, i32 1>
  %hi2 = shufflevector <4 x float> %s4, <4 x float> zeroinitializer, <2 x i32> <i32 2, i32 3>
  %s2 = fadd <2 x float> %lo2, %hi2
  %e0 = extractelement <2 x float> %s2, i32 0
  %e1 = extractelement <2 x float> %s2, i32 1
  %s1 = fadd float %e0, %e1
  ret float %s1
}
define internal i64 @simd_f32x8_reduce_add(i64 %a) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %va = load <8 x float>, ptr %ap, align 4, !tbaa !17
  %s = call float @__arvel_f32x8_tree_sum(<8 x float> %va)
  %u = bitcast float %s to i32
  %r = zext i32 %u to i64
  ret i64 %r
}
define internal i64 @simd_f32x8_dot(i64 %a_ptr, i64 %b_ptr, i64 %n) alwaysinline {
entry:
  %ap = inttoptr i64 %a_ptr to ptr
  %bp = inttoptr i64 %b_ptr to ptr
  %n32 = and i64 %n, -32
  %n16 = and i64 %n, -16
  %n8 = and i64 %n, -8
  br label %loop32
loop32:
  %i32 = phi i64 [ 0, %entry ], [ %i32_next, %body32 ]
  %a0 = phi <8 x float> [ zeroinitializer, %entry ], [ %a0_next, %body32 ]
  %a1 = phi <8 x float> [ zeroinitializer, %entry ], [ %a1_next, %body32 ]
  %a2 = phi <8 x float> [ zeroinitializer, %entry ], [ %a2_next, %body32 ]
  %a3 = phi <8 x float> [ zeroinitializer, %entry ], [ %a3_next, %body32 ]
  %c32 = icmp slt i64 %i32, %n32
  br i1 %c32, label %body32, label %after32
body32:
  %p0a = getelementptr inbounds float, ptr %ap, i64 %i32
  %p0b = getelementptr inbounds float, ptr %bp, i64 %i32
  %v0a = load <8 x float>, ptr %p0a, align 4, !tbaa !17
  %v0b = load <8 x float>, ptr %p0b, align 4, !tbaa !17
  %a0_next = call <8 x float> @llvm.fma.v8f32(<8 x float> %v0a, <8 x float> %v0b, <8 x float> %a0)
  %i32_8 = add nuw nsw i64 %i32, 8
  %p1a = getelementptr inbounds float, ptr %ap, i64 %i32_8
  %p1b = getelementptr inbounds float, ptr %bp, i64 %i32_8
  %v1a = load <8 x float>, ptr %p1a, align 4, !tbaa !17
  %v1b = load <8 x float>, ptr %p1b, align 4, !tbaa !17
  %a1_next = call <8 x float> @llvm.fma.v8f32(<8 x float> %v1a, <8 x float> %v1b, <8 x float> %a1)
  %i32_16 = add nuw nsw i64 %i32, 16
  %p2a = getelementptr inbounds float, ptr %ap, i64 %i32_16
  %p2b = getelementptr inbounds float, ptr %bp, i64 %i32_16
  %v2a = load <8 x float>, ptr %p2a, align 4, !tbaa !17
  %v2b = load <8 x float>, ptr %p2b, align 4, !tbaa !17
  %a2_next = call <8 x float> @llvm.fma.v8f32(<8 x float> %v2a, <8 x float> %v2b, <8 x float> %a2)
  %i32_24 = add nuw nsw i64 %i32, 24
  %p3a = getelementptr inbounds float, ptr %ap, i64 %i32_24
  %p3b = getelementptr inbounds float, ptr %bp, i64 %i32_24
  %v3a = load <8 x float>, ptr %p3a, align 4, !tbaa !17
  %v3b = load <8 x float>, ptr %p3b, align 4, !tbaa !17
  %a3_next = call <8 x float> @llvm.fma.v8f32(<8 x float> %v3a, <8 x float> %v3b, <8 x float> %a3)
  %i32_next = add nuw nsw i64 %i32, 32
  br label %loop32
after32:
  %m01 = fadd <8 x float> %a0, %a1
  %m23 = fadd <8 x float> %a2, %a3
  %acc_32 = fadd <8 x float> %m01, %m23
  br label %loop16
loop16:
  %i16 = phi i64 [ %i32, %after32 ], [ %i16_next, %body16 ]
  %acc0 = phi <8 x float> [ %acc_32, %after32 ], [ %acc0_next, %body16 ]
  %acc1 = phi <8 x float> [ zeroinitializer, %after32 ], [ %acc1_next, %body16 ]
  %c16 = icmp slt i64 %i16, %n16
  br i1 %c16, label %body16, label %after16
body16:
  %pa0 = getelementptr inbounds float, ptr %ap, i64 %i16
  %pb0 = getelementptr inbounds float, ptr %bp, i64 %i16
  %va0 = load <8 x float>, ptr %pa0, align 4, !tbaa !17
  %vb0 = load <8 x float>, ptr %pb0, align 4, !tbaa !17
  %acc0_next = call <8 x float> @llvm.fma.v8f32(<8 x float> %va0, <8 x float> %vb0, <8 x float> %acc0)
  %i16_8 = add nuw nsw i64 %i16, 8
  %pa1 = getelementptr inbounds float, ptr %ap, i64 %i16_8
  %pb1 = getelementptr inbounds float, ptr %bp, i64 %i16_8
  %va1 = load <8 x float>, ptr %pa1, align 4, !tbaa !17
  %vb1 = load <8 x float>, ptr %pb1, align 4, !tbaa !17
  %acc1_next = call <8 x float> @llvm.fma.v8f32(<8 x float> %va1, <8 x float> %vb1, <8 x float> %acc1)
  %i16_next = add nuw nsw i64 %i16, 16
  br label %loop16
after16:
  %acc_m = fadd <8 x float> %acc0, %acc1
  %c8 = icmp slt i64 %i16, %n8
  br i1 %c8, label %body8, label %reduce
body8:
  %pa2 = getelementptr inbounds float, ptr %ap, i64 %i16
  %pb2 = getelementptr inbounds float, ptr %bp, i64 %i16
  %va2 = load <8 x float>, ptr %pa2, align 4, !tbaa !17
  %vb2 = load <8 x float>, ptr %pb2, align 4, !tbaa !17
  %acc8 = call <8 x float> @llvm.fma.v8f32(<8 x float> %va2, <8 x float> %vb2, <8 x float> %acc_m)
  %i8_end = add nuw nsw i64 %i16, 8
  br label %reduce
reduce:
  %acc_fin = phi <8 x float> [ %acc_m, %after16 ], [ %acc8, %body8 ]
  %i_tail0 = phi i64 [ %i16, %after16 ], [ %i8_end, %body8 ]
  %sum0 = call float @__arvel_f32x8_tree_sum(<8 x float> %acc_fin)
  br label %tail
tail:
  %it = phi i64 [ %i_tail0, %reduce ], [ %it_next, %tail_body ]
  %st = phi float [ %sum0, %reduce ], [ %st_next, %tail_body ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tail_body, label %done
tail_body:
  %pat = getelementptr inbounds float, ptr %ap, i64 %it
  %pbt = getelementptr inbounds float, ptr %bp, i64 %it
  %fat = load float, ptr %pat, align 4, !tbaa !17
  %fbt = load float, ptr %pbt, align 4, !tbaa !17
  %st_next = call float @llvm.fma.f32(float %fat, float %fbt, float %st)
  %it_next = add nuw nsw i64 %it, 1
  br label %tail
done:
  %u = bitcast float %st to i32
  %r = zext i32 %u to i64
  ret i64 %r
}
; Maximum of nonempty, non-NaN f32 data, returned as raw bits.
; The 32 independent lanes allow four AVX2 loads per iteration.
define internal i64 @simd_f32_max_bits(i64 %src, i64 %n) alwaysinline {
entry:
  %valid = icmp sgt i64 %n, 0
  br i1 %valid, label %init, label %empty
empty:
  ret i64 0
init:
  %base = inttoptr i64 %src to ptr
  %first = load float, ptr %base, align 1
  %seed = insertelement <32 x float> zeroinitializer, float %first, i32 0
  %start = shufflevector <32 x float> %seed, <32 x float> zeroinitializer, <32 x i32> zeroinitializer
  %end = and i64 %n, -32
  %short = icmp eq i64 %end, 0
  br i1 %short, label %reduce, label %seedvec
seedvec:
  %initial = load <32 x float>, ptr %base, align 1
  br label %loop
loop:
  %i = phi i64 [32, %seedvec], [%next, %body]
  %running = phi <32 x float> [%initial, %seedvec], [%max, %body]
  %more = icmp ult i64 %i, %end
  br i1 %more, label %body, label %reduce
body:
  %p = getelementptr float, ptr %base, i64 %i
  %v = load <32 x float>, ptr %p, align 1
  ; Keep the load as the second operand so x86 can fold it into vmaxps.
  %gt = fcmp ogt <32 x float> %running, %v
  %max = select <32 x i1> %gt, <32 x float> %running, <32 x float> %v
  %next = add i64 %i, 32
  br label %loop
reduce:
  %acc = phi <32 x float> [%start, %init], [%running, %loop]
  %l16 = shufflevector <32 x float> %acc, <32 x float> zeroinitializer, <16 x i32> <i32 0, i32 1, i32 2, i32 3, i32 4, i32 5, i32 6, i32 7, i32 8, i32 9, i32 10, i32 11, i32 12, i32 13, i32 14, i32 15>
  %r16 = shufflevector <32 x float> %acc, <32 x float> zeroinitializer, <16 x i32> <i32 16, i32 17, i32 18, i32 19, i32 20, i32 21, i32 22, i32 23, i32 24, i32 25, i32 26, i32 27, i32 28, i32 29, i32 30, i32 31>
  %gt16 = fcmp ogt <16 x float> %l16, %r16
  %m16 = select <16 x i1> %gt16, <16 x float> %l16, <16 x float> %r16
  %l8 = shufflevector <16 x float> %m16, <16 x float> zeroinitializer, <8 x i32> <i32 0, i32 1, i32 2, i32 3, i32 4, i32 5, i32 6, i32 7>
  %r8 = shufflevector <16 x float> %m16, <16 x float> zeroinitializer, <8 x i32> <i32 8, i32 9, i32 10, i32 11, i32 12, i32 13, i32 14, i32 15>
  %gt8 = fcmp ogt <8 x float> %l8, %r8
  %m8 = select <8 x i1> %gt8, <8 x float> %l8, <8 x float> %r8
  %l4 = shufflevector <8 x float> %m8, <8 x float> zeroinitializer, <4 x i32> <i32 0, i32 1, i32 2, i32 3>
  %r4 = shufflevector <8 x float> %m8, <8 x float> zeroinitializer, <4 x i32> <i32 4, i32 5, i32 6, i32 7>
  %gt4 = fcmp ogt <4 x float> %l4, %r4
  %m4 = select <4 x i1> %gt4, <4 x float> %l4, <4 x float> %r4
  %l2 = shufflevector <4 x float> %m4, <4 x float> zeroinitializer, <2 x i32> <i32 0, i32 1>
  %r2 = shufflevector <4 x float> %m4, <4 x float> zeroinitializer, <2 x i32> <i32 2, i32 3>
  %gt2 = fcmp ogt <2 x float> %l2, %r2
  %m2 = select <2 x i1> %gt2, <2 x float> %l2, <2 x float> %r2
  %l1 = shufflevector <2 x float> %m2, <2 x float> zeroinitializer, <1 x i32> <i32 0>
  %r1 = shufflevector <2 x float> %m2, <2 x float> zeroinitializer, <1 x i32> <i32 1>
  %gt1 = fcmp ogt <1 x float> %l1, %r1
  %m1 = select <1 x i1> %gt1, <1 x float> %l1, <1 x float> %r1
  %best = extractelement <1 x float> %m1, i32 0
  br label %tail
tail:
  %j = phi i64 [%end, %reduce], [%inc, %scalar]
  %value = phi float [%best, %reduce], [%new, %scalar]
  %left = icmp ult i64 %j, %n
  br i1 %left, label %scalar, label %done
scalar:
  %q = getelementptr float, ptr %base, i64 %j
  %x = load float, ptr %q, align 1
  %larger = fcmp ogt float %x, %value
  %new = select i1 %larger, float %x, float %value
  %inc = add i64 %j, 1
  br label %tail
done:
  %bits = bitcast float %value to i32
  %out = zext i32 %bits to i64
  ret i64 %out
}

define internal i64 @simd_f32x32_eq_mask(i64 %src, i64 %bits) alwaysinline {
entry:
  %p = inttoptr i64 %src to ptr
  %v = load <32 x float>, ptr %p, align 1
  %b = trunc i64 %bits to i32
  %x = bitcast i32 %b to float
  %s = insertelement <32 x float> zeroinitializer, float %x, i32 0
  %splat = shufflevector <32 x float> %s, <32 x float> zeroinitializer, <32 x i32> zeroinitializer
  %cmp = fcmp oeq <32 x float> %v, %splat
  %mask = bitcast <32 x i1> %cmp to i32
  %result = zext i32 %mask to i64
  ret i64 %result
}

define internal i64 @simd_f32x8_eq_mask(i64 %src, i64 %bits) alwaysinline {
entry:
  %p = inttoptr i64 %src to ptr
  %v = load <8 x float>, ptr %p, align 1
  %b = trunc i64 %bits to i32
  %x = bitcast i32 %b to float
  %s = insertelement <8 x float> zeroinitializer, float %x, i32 0
  %splat = shufflevector <8 x float> %s, <8 x float> zeroinitializer, <8 x i32> zeroinitializer
  %cmp = fcmp oeq <8 x float> %v, %splat
  %mask = bitcast <8 x i1> %cmp to i8
  %result = zext i8 %mask to i64
  ret i64 %result
}

define internal i64 @simd_f32x8_sum_sq(i64 %x_ptr, i64 %n) alwaysinline {
entry:
  %r = call i64 @simd_f32x8_dot(i64 %x_ptr, i64 %x_ptr, i64 %n)
  ret i64 %r
}
; Unaligned 32-byte zeroth and first moments. Individual products fit in
; 16 bits (31*255), but the weighted reduction needs 32 bits (496*255).
declare i16 @llvm.vector.reduce.add.v32i16(<32 x i16>)
declare i32 @llvm.vector.reduce.add.v32i32(<32 x i32>)
define internal i64 @simd_u8x32_moments(i64 %ptr) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %bytes = load <32 x i8>, ptr %p, align 1
  %v = zext <32 x i8> %bytes to <32 x i16>
  %products = mul <32 x i16> %v, <i16 0, i16 1, i16 2, i16 3, i16 4, i16 5, i16 6, i16 7, i16 8, i16 9, i16 10, i16 11, i16 12, i16 13, i16 14, i16 15, i16 16, i16 17, i16 18, i16 19, i16 20, i16 21, i16 22, i16 23, i16 24, i16 25, i16 26, i16 27, i16 28, i16 29, i16 30, i16 31>
  %wide = zext <32 x i16> %products to <32 x i32>
  %sum = call i16 @llvm.vector.reduce.add.v32i16(<32 x i16> %v)
  %moment = call i32 @llvm.vector.reduce.add.v32i32(<32 x i32> %wide)
  %lo = zext i16 %sum to i64
  %m = zext i32 %moment to i64
  %hi = shl i64 %m, 32
  %packed = or i64 %hi, %lo
  ret i64 %packed
}
; Four independent vectors per step, folded across halves before adjacent pairs.
; Used when the consumer requires this precise binary32 summation order.
define internal i64 @simd_f32_dot32_blocks(i64 %x, i64 %y, i64 %blocks) alwaysinline {
entry:
  %a = inttoptr i64 %x to ptr
  %b = inttoptr i64 %y to ptr
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %s0 = phi <8 x float> [zeroinitializer, %entry], [%f0, %body]
  %s1 = phi <8 x float> [zeroinitializer, %entry], [%f1, %body]
  %s2 = phi <8 x float> [zeroinitializer, %entry], [%f2, %body]
  %s3 = phi <8 x float> [zeroinitializer, %entry], [%f3, %body]
  %more = icmp slt i64 %i, %blocks
  br i1 %more, label %body, label %reduce
body:
  %off = shl i64 %i, 5
  %j0 = add i64 %off, 0
  %p0 = getelementptr float, ptr %a, i64 %j0
  %q0 = getelementptr float, ptr %b, i64 %j0
  %u0 = load <8 x float>, ptr %p0, align 1
  %v0 = load <8 x float>, ptr %q0, align 1
  %f0 = call <8 x float> @llvm.fma.v8f32(<8 x float> %u0, <8 x float> %v0, <8 x float> %s0)
  %j1 = add i64 %off, 8
  %p1 = getelementptr float, ptr %a, i64 %j1
  %q1 = getelementptr float, ptr %b, i64 %j1
  %u1 = load <8 x float>, ptr %p1, align 1
  %v1 = load <8 x float>, ptr %q1, align 1
  %f1 = call <8 x float> @llvm.fma.v8f32(<8 x float> %u1, <8 x float> %v1, <8 x float> %s1)
  %j2 = add i64 %off, 16
  %p2 = getelementptr float, ptr %a, i64 %j2
  %q2 = getelementptr float, ptr %b, i64 %j2
  %u2 = load <8 x float>, ptr %p2, align 1
  %v2 = load <8 x float>, ptr %q2, align 1
  %f2 = call <8 x float> @llvm.fma.v8f32(<8 x float> %u2, <8 x float> %v2, <8 x float> %s2)
  %j3 = add i64 %off, 24
  %p3 = getelementptr float, ptr %a, i64 %j3
  %q3 = getelementptr float, ptr %b, i64 %j3
  %u3 = load <8 x float>, ptr %p3, align 1
  %v3 = load <8 x float>, ptr %q3, align 1
  %f3 = call <8 x float> @llvm.fma.v8f32(<8 x float> %u3, <8 x float> %v3, <8 x float> %s3)
  %next = add i64 %i, 1
  br label %loop
reduce:
  %even = fadd <8 x float> %s0, %s2
  %odd = fadd <8 x float> %s1, %s3
  %sum = fadd <8 x float> %even, %odd
  %lo = shufflevector <8 x float> %sum, <8 x float> zeroinitializer, <4 x i32> <i32 0, i32 1, i32 2, i32 3>
  %hi = shufflevector <8 x float> %sum, <8 x float> zeroinitializer, <4 x i32> <i32 4, i32 5, i32 6, i32 7>
  %half = fadd <4 x float> %lo, %hi
  %l = shufflevector <4 x float> %half, <4 x float> zeroinitializer, <2 x i32> <i32 0, i32 2>
  %r = shufflevector <4 x float> %half, <4 x float> zeroinitializer, <2 x i32> <i32 1, i32 3>
  %pairs = fadd <2 x float> %l, %r
  %one = extractelement <2 x float> %pairs, i32 0
  %two = extractelement <2 x float> %pairs, i32 1
  %res = fadd float %one, %two
  %bits = bitcast float %res to i32
  %out = zext i32 %bits to i64
  ret i64 %out
}

declare i64 @llvm.ctpop.i64(i64)
define internal i64 @rt_popcount64(i64 %x) alwaysinline {
entry:
  %count = call i64 @llvm.ctpop.i64(i64 %x)
  ret i64 %count
}

define internal i64 @simd_u8x32_match(i64 %x, i64 %y) alwaysinline {
entry:
  %p = inttoptr i64 %x to ptr
  %q = inttoptr i64 %y to ptr
  %a = load <32 x i8>, ptr %p, align 1
  %b = load <32 x i8>, ptr %q, align 1
  %same = icmp eq <32 x i8> %a, %b
  %mask = bitcast <32 x i1> %same to i32
  %out = zext i32 %mask to i64
  ret i64 %out
}

define internal i64 @simd_u8x32_eq_mask(i64 %x, i64 %byte) alwaysinline {
entry:
  %p = inttoptr i64 %x to ptr
  %a = load <32 x i8>, ptr %p, align 1
  %val = trunc i64 %byte to i8
  %s = insertelement <32 x i8> zeroinitializer, i8 %val, i32 0
  %b = shufflevector <32 x i8> %s, <32 x i8> zeroinitializer, <32 x i32> zeroinitializer
  %same = icmp eq <32 x i8> %a, %b
  %mask = bitcast <32 x i1> %same to i32
  %out = zext i32 %mask to i64
  ret i64 %out
}

define internal i64 @simd_u8x16_eq_mask(i64 %ptr, i64 %byte_val) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <16 x i8>, ptr %p, align 1, !tbaa !17
  %b = trunc i64 %byte_val to i8
  %s0 = insertelement <16 x i8> zeroinitializer, i8 %b, i32 0
  %splat = shufflevector <16 x i8> %s0, <16 x i8> zeroinitializer, <16 x i32> zeroinitializer
  %cmp = icmp eq <16 x i8> %v, %splat
  %mask16 = bitcast <16 x i1> %cmp to i16
  %r = zext i16 %mask16 to i64
  ret i64 %r
}

; Deterministic IEEE-754 f64x4 (<4 x double>) SIMD primitives (V6-GLOBAL-BENCH)
define internal double @__arvel_f64x4_tree_sum(<4 x double> %v) alwaysinline {
entry:
  %v0 = extractelement <4 x double> %v, i32 0
  %v1 = extractelement <4 x double> %v, i32 1
  %v2 = extractelement <4 x double> %v, i32 2
  %v3 = extractelement <4 x double> %v, i32 3
  %s01 = fadd double %v0, %v1
  %s23 = fadd double %v2, %v3
  %sum = fadd double %s01, %s23
  ret double %sum
}
define internal i64 @simd_f64x4_load(i64 %src, i64 %off, i64 %dst_v) alwaysinline {
entry:
  %sp = inttoptr i64 %src to ptr
  %ep = getelementptr inbounds double, ptr %sp, i64 %off
  %v = load <4 x double>, ptr %ep, align 8, !tbaa !17
  %dp = inttoptr i64 %dst_v to ptr
  store <4 x double> %v, ptr %dp, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f64x4_store(i64 %dst, i64 %off, i64 %src_v) alwaysinline {
entry:
  %sp = inttoptr i64 %src_v to ptr
  %v = load <4 x double>, ptr %sp, align 8, !tbaa !17
  %dp = inttoptr i64 %dst to ptr
  %ep = getelementptr inbounds double, ptr %dp, i64 %off
  store <4 x double> %v, ptr %ep, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f64x4_splat(i64 %bits, i64 %dst_v) alwaysinline {
entry:
  %f = bitcast i64 %bits to double
  %v0 = insertelement <4 x double> zeroinitializer, double %f, i32 0
  %v = shufflevector <4 x double> %v0, <4 x double> zeroinitializer, <4 x i32> zeroinitializer
  %dp = inttoptr i64 %dst_v to ptr
  store <4 x double> %v, ptr %dp, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f64x4_add(i64 %a, i64 %b, i64 %dst) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %bp = inttoptr i64 %b to ptr
  %va = load <4 x double>, ptr %ap, align 8, !tbaa !17
  %vb = load <4 x double>, ptr %bp, align 8, !tbaa !17
  %vr = fadd <4 x double> %va, %vb
  %dp = inttoptr i64 %dst to ptr
  store <4 x double> %vr, ptr %dp, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f64x4_sub(i64 %a, i64 %b, i64 %dst) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %bp = inttoptr i64 %b to ptr
  %va = load <4 x double>, ptr %ap, align 8, !tbaa !17
  %vb = load <4 x double>, ptr %bp, align 8, !tbaa !17
  %vr = fsub <4 x double> %va, %vb
  %dp = inttoptr i64 %dst to ptr
  store <4 x double> %vr, ptr %dp, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f64x4_mul(i64 %a, i64 %b, i64 %dst) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %bp = inttoptr i64 %b to ptr
  %va = load <4 x double>, ptr %ap, align 8, !tbaa !17
  %vb = load <4 x double>, ptr %bp, align 8, !tbaa !17
  %vr = fmul <4 x double> %va, %vb
  %dp = inttoptr i64 %dst to ptr
  store <4 x double> %vr, ptr %dp, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f64x4_fma(i64 %a, i64 %b, i64 %c, i64 %dst) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %bp = inttoptr i64 %b to ptr
  %cp = inttoptr i64 %c to ptr
  %va = load <4 x double>, ptr %ap, align 8, !tbaa !17
  %vb = load <4 x double>, ptr %bp, align 8, !tbaa !17
  %vc = load <4 x double>, ptr %cp, align 8, !tbaa !17
  %vr = call <4 x double> @llvm.fma.v4f64(<4 x double> %va, <4 x double> %vb, <4 x double> %vc)
  %dp = inttoptr i64 %dst to ptr
  store <4 x double> %vr, ptr %dp, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @simd_f64x4_reduce_add(i64 %a) alwaysinline {
entry:
  %ap = inttoptr i64 %a to ptr
  %va = load <4 x double>, ptr %ap, align 8, !tbaa !17
  %s = call double @__arvel_f64x4_tree_sum(<4 x double> %va)
  %r = bitcast double %s to i64
  ret i64 %r
}
define internal i64 @simd_f64x4_dot_fma(i64 %a_ptr, i64 %b_ptr, i64 %n) alwaysinline {
entry:
  %ap = inttoptr i64 %a_ptr to ptr
  %bp = inttoptr i64 %b_ptr to ptr
  %n8 = and i64 %n, -8
  %n4 = and i64 %n, -4
  br label %loop8
loop8:
  %i8 = phi i64 [ 0, %entry ], [ %i8_next, %body8 ]
  %acc0 = phi <4 x double> [ zeroinitializer, %entry ], [ %acc0_next, %body8 ]
  %acc1 = phi <4 x double> [ zeroinitializer, %entry ], [ %acc1_next, %body8 ]
  %c8 = icmp slt i64 %i8, %n8
  br i1 %c8, label %body8, label %after8
body8:
  %pa0 = getelementptr inbounds double, ptr %ap, i64 %i8
  %pb0 = getelementptr inbounds double, ptr %bp, i64 %i8
  %va0 = load <4 x double>, ptr %pa0, align 8, !tbaa !17
  %vb0 = load <4 x double>, ptr %pb0, align 8, !tbaa !17
  %acc0_next = call <4 x double> @llvm.fma.v4f64(<4 x double> %va0, <4 x double> %vb0, <4 x double> %acc0)
  %i8_4 = add nuw nsw i64 %i8, 4
  %pa1 = getelementptr inbounds double, ptr %ap, i64 %i8_4
  %pb1 = getelementptr inbounds double, ptr %bp, i64 %i8_4
  %va1 = load <4 x double>, ptr %pa1, align 8, !tbaa !17
  %vb1 = load <4 x double>, ptr %pb1, align 8, !tbaa !17
  %acc1_next = call <4 x double> @llvm.fma.v4f64(<4 x double> %va1, <4 x double> %vb1, <4 x double> %acc1)
  %i8_next = add nuw nsw i64 %i8, 8
  br label %loop8
after8:
  %acc_m = fadd <4 x double> %acc0, %acc1
  %c4 = icmp slt i64 %i8, %n4
  br i1 %c4, label %body4, label %reduce
body4:
  %pa2 = getelementptr inbounds double, ptr %ap, i64 %i8
  %pb2 = getelementptr inbounds double, ptr %bp, i64 %i8
  %va2 = load <4 x double>, ptr %pa2, align 8, !tbaa !17
  %vb2 = load <4 x double>, ptr %pb2, align 8, !tbaa !17
  %acc4 = call <4 x double> @llvm.fma.v4f64(<4 x double> %va2, <4 x double> %vb2, <4 x double> %acc_m)
  %i4_end = add nuw nsw i64 %i8, 4
  br label %reduce
reduce:
  %acc_fin = phi <4 x double> [ %acc_m, %after8 ], [ %acc4, %body4 ]
  %i_tail0 = phi i64 [ %i8, %after8 ], [ %i4_end, %body4 ]
  %sum0 = call double @__arvel_f64x4_tree_sum(<4 x double> %acc_fin)
  br label %tail
tail:
  %it = phi i64 [ %i_tail0, %reduce ], [ %it_next, %tail_body ]
  %st = phi double [ %sum0, %reduce ], [ %st_next, %tail_body ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tail_body, label %done
tail_body:
  %pat = getelementptr inbounds double, ptr %ap, i64 %it
  %pbt = getelementptr inbounds double, ptr %bp, i64 %it
  %fat = load double, ptr %pat, align 8, !tbaa !17
  %fbt = load double, ptr %pbt, align 8, !tbaa !17
  %st_next = call double @llvm.fma.f64(double %fat, double %fbt, double %st)
  %it_next = add nuw nsw i64 %it, 1
  br label %tail
done:
  %r = bitcast double %st to i64
  ret i64 %r
}
define internal i64 @simd_f64x4_dot_nofma(i64 %a_ptr, i64 %b_ptr, i64 %n) alwaysinline {
entry:
  %ap = inttoptr i64 %a_ptr to ptr
  %bp = inttoptr i64 %b_ptr to ptr
  %n8 = and i64 %n, -8
  %n4 = and i64 %n, -4
  br label %loop8
loop8:
  %i8 = phi i64 [ 0, %entry ], [ %i8_next, %body8 ]
  %acc0 = phi <4 x double> [ zeroinitializer, %entry ], [ %acc0_next, %body8 ]
  %acc1 = phi <4 x double> [ zeroinitializer, %entry ], [ %acc1_next, %body8 ]
  %c8 = icmp slt i64 %i8, %n8
  br i1 %c8, label %body8, label %after8
body8:
  %pa0 = getelementptr inbounds double, ptr %ap, i64 %i8
  %pb0 = getelementptr inbounds double, ptr %bp, i64 %i8
  %va0 = load <4 x double>, ptr %pa0, align 8, !tbaa !17
  %vb0 = load <4 x double>, ptr %pb0, align 8, !tbaa !17
  %p0 = fmul <4 x double> %va0, %vb0
  %acc0_next = fadd <4 x double> %acc0, %p0
  %i8_4 = add nuw nsw i64 %i8, 4
  %pa1 = getelementptr inbounds double, ptr %ap, i64 %i8_4
  %pb1 = getelementptr inbounds double, ptr %bp, i64 %i8_4
  %va1 = load <4 x double>, ptr %pa1, align 8, !tbaa !17
  %vb1 = load <4 x double>, ptr %pb1, align 8, !tbaa !17
  %p1 = fmul <4 x double> %va1, %vb1
  %acc1_next = fadd <4 x double> %acc1, %p1
  %i8_next = add nuw nsw i64 %i8, 8
  br label %loop8
after8:
  %acc_m = fadd <4 x double> %acc0, %acc1
  %c4 = icmp slt i64 %i8, %n4
  br i1 %c4, label %body4, label %reduce
body4:
  %pa2 = getelementptr inbounds double, ptr %ap, i64 %i8
  %pb2 = getelementptr inbounds double, ptr %bp, i64 %i8
  %va2 = load <4 x double>, ptr %pa2, align 8, !tbaa !17
  %vb2 = load <4 x double>, ptr %pb2, align 8, !tbaa !17
  %p2 = fmul <4 x double> %va2, %vb2
  %acc4 = fadd <4 x double> %acc_m, %p2
  %i4_end = add nuw nsw i64 %i8, 4
  br label %reduce
reduce:
  %acc_fin = phi <4 x double> [ %acc_m, %after8 ], [ %acc4, %body4 ]
  %i_tail0 = phi i64 [ %i8, %after8 ], [ %i4_end, %body4 ]
  %sum0 = call double @__arvel_f64x4_tree_sum(<4 x double> %acc_fin)
  br label %tail
tail:
  %it = phi i64 [ %i_tail0, %reduce ], [ %it_next, %tail_body ]
  %st = phi double [ %sum0, %reduce ], [ %st_next, %tail_body ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tail_body, label %done
tail_body:
  %pat = getelementptr inbounds double, ptr %ap, i64 %it
  %pbt = getelementptr inbounds double, ptr %bp, i64 %it
  %fat = load double, ptr %pat, align 8, !tbaa !17
  %fbt = load double, ptr %pbt, align 8, !tbaa !17
  %pt = fmul double %fat, %fbt
  %st_next = fadd double %st, %pt
  %it_next = add nuw nsw i64 %it, 1
  br label %tail
done:
  %r = bitcast double %st to i64
  ret i64 %r
}
; Vectorized columnar selection-mask & masked-dot SIMD primitives (V7-BATCH-2)
define internal i64 @simd_i64x4_range_mask(i64 %col_ptr, i64 %lo, i64 %hi, i64 %mask_ptr, i64 %n) alwaysinline {
entry:
  %cp = inttoptr i64 %col_ptr to ptr
  %mp = inttoptr i64 %mask_ptr to ptr
  %n4 = and i64 %n, -4
  %lo0 = insertelement <4 x i64> zeroinitializer, i64 %lo, i32 0
  %vlo = shufflevector <4 x i64> %lo0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  %hi0 = insertelement <4 x i64> zeroinitializer, i64 %hi, i32 0
  %vhi = shufflevector <4 x i64> %hi0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  br label %loop4
loop4:
  %i = phi i64 [ 0, %entry ], [ %inext, %body4 ]
  %c4 = icmp slt i64 %i, %n4
  br i1 %c4, label %body4, label %tail
body4:
  %ep = getelementptr inbounds i64, ptr %cp, i64 %i
  %v = load <4 x i64>, ptr %ep, align 8, !tbaa !17
  %ge = icmp sge <4 x i64> %v, %vlo
  %lt = icmp slt <4 x i64> %v, %vhi
  %m = and <4 x i1> %ge, %lt
  %mb = zext <4 x i1> %m to <4 x i8>
  %mep = getelementptr inbounds i8, ptr %mp, i64 %i
  store <4 x i8> %mb, ptr %mep, align 4, !tbaa !17
  %inext = add nuw nsw i64 %i, 4
  br label %loop4
tail:
  %it = phi i64 [ %i, %loop4 ], [ %itn, %tbody ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tbody, label %done
tbody:
  %tep = getelementptr inbounds i64, ptr %cp, i64 %it
  %tv = load i64, ptr %tep, align 8, !tbaa !17
  %tge = icmp sge i64 %tv, %lo
  %tlt = icmp slt i64 %tv, %hi
  %tm = and i1 %tge, %tlt
  %tb = zext i1 %tm to i8
  %tmep = getelementptr inbounds i8, ptr %mp, i64 %it
  store i8 %tb, ptr %tmep, align 1, !tbaa !17
  %itn = add nuw nsw i64 %it, 1
  br label %tail
done:
  ret i64 0
}
define internal i64 @simd_i64x4_eq_mask(i64 %col_ptr, i64 %val, i64 %mask_ptr, i64 %n) alwaysinline {
entry:
  %cp = inttoptr i64 %col_ptr to ptr
  %mp = inttoptr i64 %mask_ptr to ptr
  %n4 = and i64 %n, -4
  %v0 = insertelement <4 x i64> zeroinitializer, i64 %val, i32 0
  %vv = shufflevector <4 x i64> %v0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  br label %loop4
loop4:
  %i = phi i64 [ 0, %entry ], [ %inext, %body4 ]
  %c4 = icmp slt i64 %i, %n4
  br i1 %c4, label %body4, label %tail
body4:
  %ep = getelementptr inbounds i64, ptr %cp, i64 %i
  %v = load <4 x i64>, ptr %ep, align 8, !tbaa !17
  %eq = icmp eq <4 x i64> %v, %vv
  %mb = zext <4 x i1> %eq to <4 x i8>
  %mep = getelementptr inbounds i8, ptr %mp, i64 %i
  store <4 x i8> %mb, ptr %mep, align 4, !tbaa !17
  %inext = add nuw nsw i64 %i, 4
  br label %loop4
tail:
  %it = phi i64 [ %i, %loop4 ], [ %itn, %tbody ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tbody, label %done
tbody:
  %tep = getelementptr inbounds i64, ptr %cp, i64 %it
  %tv = load i64, ptr %tep, align 8, !tbaa !17
  %teq = icmp eq i64 %tv, %val
  %tb = zext i1 %teq to i8
  %tmep = getelementptr inbounds i8, ptr %mp, i64 %it
  store i8 %tb, ptr %tmep, align 1, !tbaa !17
  %itn = add nuw nsw i64 %it, 1
  br label %tail
done:
  ret i64 0
}
define internal i64 @simd_i64x4_and_eq_mask(i64 %col_ptr, i64 %val, i64 %mask_ptr, i64 %n) alwaysinline {
entry:
  %cp = inttoptr i64 %col_ptr to ptr
  %mp = inttoptr i64 %mask_ptr to ptr
  %n4 = and i64 %n, -4
  %v0 = insertelement <4 x i64> zeroinitializer, i64 %val, i32 0
  %vv = shufflevector <4 x i64> %v0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  br label %loop4
loop4:
  %i = phi i64 [ 0, %entry ], [ %inext, %body4 ]
  %c4 = icmp slt i64 %i, %n4
  br i1 %c4, label %body4, label %tail
body4:
  %ep = getelementptr inbounds i64, ptr %cp, i64 %i
  %v = load <4 x i64>, ptr %ep, align 8, !tbaa !17
  %eq = icmp eq <4 x i64> %v, %vv
  %mb = zext <4 x i1> %eq to <4 x i8>
  %mep = getelementptr inbounds i8, ptr %mp, i64 %i
  %old = load <4 x i8>, ptr %mep, align 4, !tbaa !17
  %res = and <4 x i8> %old, %mb
  store <4 x i8> %res, ptr %mep, align 4, !tbaa !17
  %inext = add nuw nsw i64 %i, 4
  br label %loop4
tail:
  %it = phi i64 [ %i, %loop4 ], [ %itn, %tbody ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tbody, label %done
tbody:
  %tep = getelementptr inbounds i64, ptr %cp, i64 %it
  %tv = load i64, ptr %tep, align 8, !tbaa !17
  %teq = icmp eq i64 %tv, %val
  %tb = zext i1 %teq to i8
  %tmep = getelementptr inbounds i8, ptr %mp, i64 %it
  %told = load i8, ptr %tmep, align 1, !tbaa !17
  %tres = and i8 %told, %tb
  store i8 %tres, ptr %tmep, align 1, !tbaa !17
  %itn = add nuw nsw i64 %it, 1
  br label %tail
done:
  ret i64 0
}
define internal i64 @simd_i64x4_and_ge_mask(i64 %col_ptr, i64 %lo, i64 %mask_ptr, i64 %n) alwaysinline {
entry:
  %cp = inttoptr i64 %col_ptr to ptr
  %mp = inttoptr i64 %mask_ptr to ptr
  %n4 = and i64 %n, -4
  %v0 = insertelement <4 x i64> zeroinitializer, i64 %lo, i32 0
  %vv = shufflevector <4 x i64> %v0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  br label %loop4
loop4:
  %i = phi i64 [ 0, %entry ], [ %inext, %body4 ]
  %c4 = icmp slt i64 %i, %n4
  br i1 %c4, label %body4, label %tail
body4:
  %ep = getelementptr inbounds i64, ptr %cp, i64 %i
  %v = load <4 x i64>, ptr %ep, align 8, !tbaa !17
  %ge = icmp sge <4 x i64> %v, %vv
  %mb = zext <4 x i1> %ge to <4 x i8>
  %mep = getelementptr inbounds i8, ptr %mp, i64 %i
  %old = load <4 x i8>, ptr %mep, align 4, !tbaa !17
  %res = and <4 x i8> %old, %mb
  store <4 x i8> %res, ptr %mep, align 4, !tbaa !17
  %inext = add nuw nsw i64 %i, 4
  br label %loop4
tail:
  %it = phi i64 [ %i, %loop4 ], [ %itn, %tbody ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tbody, label %done
tbody:
  %tep = getelementptr inbounds i64, ptr %cp, i64 %it
  %tv = load i64, ptr %tep, align 8, !tbaa !17
  %tge = icmp sge i64 %tv, %lo
  %tb = zext i1 %tge to i8
  %tmep = getelementptr inbounds i8, ptr %mp, i64 %it
  %told = load i8, ptr %tmep, align 1, !tbaa !17
  %tres = and i8 %told, %tb
  store i8 %tres, ptr %tmep, align 1, !tbaa !17
  %itn = add nuw nsw i64 %it, 1
  br label %tail
done:
  ret i64 0
}
define internal i64 @simd_mask_pack_indices(i64 %mask_ptr, i64 %base_idx, i64 %n, i64 %out_ptr) alwaysinline {
entry:
  %mp = inttoptr i64 %mask_ptr to ptr
  %op = inttoptr i64 %out_ptr to ptr
  %n8 = and i64 %n, -8
  br label %loop8
loop8:
  %i = phi i64 [ 0, %entry ], [ %inext, %cont8 ]
  %cnt = phi i64 [ 0, %entry ], [ %cnt_after, %cont8 ]
  %c8 = icmp slt i64 %i, %n8
  br i1 %c8, label %check8, label %tail
check8:
  %wp = getelementptr inbounds i8, ptr %mp, i64 %i
  %w = load i64, ptr %wp, align 1, !tbaa !17
  %zero = icmp eq i64 %w, 0
  br i1 %zero, label %cont8, label %scan8
scan8:
  %k = phi i64 [ 0, %check8 ], [ %kn, %scan8_next ]
  %sc = phi i64 [ %cnt, %check8 ], [ %sc_n, %scan8_next ]
  %ik = add nuw nsw i64 %i, %k
  %bp = getelementptr inbounds i8, ptr %mp, i64 %ik
  %bv = load i8, ptr %bp, align 1, !tbaa !17
  %hit = icmp ne i8 %bv, 0
  br i1 %hit, label %emit8, label %scan8_next
emit8:
  %idx_val = add nsw i64 %base_idx, %ik
  %dp = getelementptr inbounds i64, ptr %op, i64 %sc
  store i64 %idx_val, ptr %dp, align 8, !tbaa !17
  %sc_inc = add nuw nsw i64 %sc, 1
  br label %scan8_next
scan8_next:
  %sc_n = phi i64 [ %sc, %scan8 ], [ %sc_inc, %emit8 ]
  %kn = add nuw nsw i64 %k, 1
  %kc = icmp slt i64 %kn, 8
  br i1 %kc, label %scan8, label %cont8
cont8:
  %cnt_after = phi i64 [ %cnt, %check8 ], [ %sc_n, %scan8_next ]
  %inext = add nuw nsw i64 %i, 8
  br label %loop8
tail:
  %it = phi i64 [ %i, %loop8 ], [ %itn, %tail_next ]
  %tc = phi i64 [ %cnt, %loop8 ], [ %tc_n, %tail_next ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tbody, label %done
tbody:
  %tbp = getelementptr inbounds i8, ptr %mp, i64 %it
  %tbv = load i8, ptr %tbp, align 1, !tbaa !17
  %thit = icmp ne i8 %tbv, 0
  br i1 %thit, label %temit, label %tail_next
temit:
  %tidx = add nsw i64 %base_idx, %it
  %tdp = getelementptr inbounds i64, ptr %op, i64 %tc
  store i64 %tidx, ptr %tdp, align 8, !tbaa !17
  %tc_inc = add nuw nsw i64 %tc, 1
  br label %tail_next
tail_next:
  %tc_n = phi i64 [ %tc, %tbody ], [ %tc_inc, %temit ]
  %itn = add nuw nsw i64 %it, 1
  br label %tail
done:
  ret i64 %tc
}
; ---- V9-APEX-DOMINANCE Pillar 1: First-Class SIMD Bitmask Extraction, Masked FMA & Prefetch ----
define internal i64 @simd_i64x4_eq_bitmask(i64 %ptr, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <4 x i64>, ptr %p, align 8, !invariant.load !0, !tbaa !17
  %v0 = insertelement <4 x i64> zeroinitializer, i64 %val, i32 0
  %vv = shufflevector <4 x i64> %v0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  %c = icmp eq <4 x i64> %v, %vv
  %m = bitcast <4 x i1> %c to i4
  %r = zext i4 %m to i64
  ret i64 %r
}
define internal i64 @simd_soa_i64x4_eq_bitmask(i64 %ptr, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <4 x i64>, ptr %p, align 32, !invariant.load !0, !tbaa !17
  %v0 = insertelement <4 x i64> zeroinitializer, i64 %val, i32 0
  %vv = shufflevector <4 x i64> %v0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  %c = icmp eq <4 x i64> %v, %vv
  %m = bitcast <4 x i1> %c to i4
  %r = zext i4 %m to i64
  ret i64 %r
}
define internal i64 @simd_i64x4_ge_bitmask(i64 %ptr, i64 %lo) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <4 x i64>, ptr %p, align 8, !invariant.load !0, !tbaa !17
  %v0 = insertelement <4 x i64> zeroinitializer, i64 %lo, i32 0
  %vv = shufflevector <4 x i64> %v0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  %c = icmp sge <4 x i64> %v, %vv
  %m = bitcast <4 x i1> %c to i4
  %r = zext i4 %m to i64
  ret i64 %r
}
define internal i64 @simd_i64x4_lt_bitmask(i64 %ptr, i64 %hi) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <4 x i64>, ptr %p, align 8, !invariant.load !0, !tbaa !17
  %v0 = insertelement <4 x i64> zeroinitializer, i64 %hi, i32 0
  %vv = shufflevector <4 x i64> %v0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  %c = icmp slt <4 x i64> %v, %vv
  %m = bitcast <4 x i1> %c to i4
  %r = zext i4 %m to i64
  ret i64 %r
}
define internal i64 @simd_f64x4_ge_bitmask(i64 %ptr, i64 %lo_bits) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <4 x double>, ptr %p, align 8, !invariant.load !0, !tbaa !17
  %lo = bitcast i64 %lo_bits to double
  %v0 = insertelement <4 x double> zeroinitializer, double %lo, i32 0
  %vv = shufflevector <4 x double> %v0, <4 x double> zeroinitializer, <4 x i32> zeroinitializer
  %c = fcmp oge <4 x double> %v, %vv
  %m = bitcast <4 x i1> %c to i4
  %r = zext i4 %m to i64
  ret i64 %r
}
define internal i64 @simd_f64x4_le_bitmask(i64 %ptr, i64 %hi_bits) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <4 x double>, ptr %p, align 8, !invariant.load !0, !tbaa !17
  %hi = bitcast i64 %hi_bits to double
  %v0 = insertelement <4 x double> zeroinitializer, double %hi, i32 0
  %vv = shufflevector <4 x double> %v0, <4 x double> zeroinitializer, <4 x i32> zeroinitializer
  %c = fcmp ole <4 x double> %v, %vv
  %m = bitcast <4 x i1> %c to i4
  %r = zext i4 %m to i64
  ret i64 %r
}
define internal i64 @simd_f64x4_lt_bitmask(i64 %ptr, i64 %hi_bits) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <4 x double>, ptr %p, align 8, !invariant.load !0, !tbaa !17
  %hi = bitcast i64 %hi_bits to double
  %v0 = insertelement <4 x double> zeroinitializer, double %hi, i32 0
  %vv = shufflevector <4 x double> %v0, <4 x double> zeroinitializer, <4 x i32> zeroinitializer
  %c = fcmp olt <4 x double> %v, %vv
  %m = bitcast <4 x i1> %c to i4
  %r = zext i4 %m to i64
  ret i64 %r
}
define internal i64 @simd_i32x8_eq_bitmask(i64 %ptr, i64 %val) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <8 x i32>, ptr %p, align 4, !invariant.load !0, !tbaa !17
  %v32 = trunc i64 %val to i32
  %v0 = insertelement <8 x i32> zeroinitializer, i32 %v32, i32 0
  %vv = shufflevector <8 x i32> %v0, <8 x i32> zeroinitializer, <8 x i32> zeroinitializer
  %c = icmp eq <8 x i32> %v, %vv
  %m = bitcast <8 x i1> %c to i8
  %r = zext i8 %m to i64
  ret i64 %r
}
define internal i64 @simd_i32x8_ge_bitmask(i64 %ptr, i64 %lo) alwaysinline {
entry:
  %p = inttoptr i64 %ptr to ptr
  %v = load <8 x i32>, ptr %p, align 4, !invariant.load !0, !tbaa !17
  %v32 = trunc i64 %lo to i32
  %v0 = insertelement <8 x i32> zeroinitializer, i32 %v32, i32 0
  %vv = shufflevector <8 x i32> %v0, <8 x i32> zeroinitializer, <8 x i32> zeroinitializer
  %c = icmp sge <8 x i32> %v, %vv
  %m = bitcast <8 x i1> %c to i8
  %r = zext i8 %m to i64
  ret i64 %r
}
define internal i64 @simd_f64x4_masked_fma_acc(i64 %a_ptr, i64 %b_ptr, i64 %bitmask, i64 %acc_ptr) alwaysinline {
entry:
  %ap = inttoptr i64 %a_ptr to ptr
  %bp = inttoptr i64 %b_ptr to ptr
  %cp = inttoptr i64 %acc_ptr to ptr
  %m4 = trunc i64 %bitmask to i4
  %mask = bitcast i4 %m4 to <4 x i1>
  %va = load <4 x double>, ptr %ap, align 8, !invariant.load !0, !tbaa !17
  %vb = load <4 x double>, ptr %bp, align 8, !invariant.load !0, !tbaa !17
  %vc = load <4 x double>, ptr %cp, align 8, !tbaa !17
  %prod = fmul <4 x double> %va, %vb
  %sum = fadd <4 x double> %vc, %prod
  %res = select <4 x i1> %mask, <4 x double> %sum, <4 x double> %vc
  store <4 x double> %res, ptr %cp, align 8, !tbaa !17
  ret i64 0
}
define internal i64 @simd_ctz64(i64 %x) alwaysinline {
entry:
  %r = call i64 @llvm.cttz.i64(i64 %x, i1 false)
  ret i64 %r
}
define internal i64 @simd_prefetch_read(i64 %ptr) alwaysinline {
entry:
  %ok = icmp ne i64 %ptr, 0
  br i1 %ok, label %do_pf, label %done
do_pf:
  %p = inttoptr i64 %ptr to ptr
  call void @llvm.prefetch.p0(ptr %p, i32 0, i32 3, i32 1)
  br label %done
done:
  ret i64 0
}
define internal i64 @simd_i64x4_and_lt_mask(i64 %col_ptr, i64 %hi, i64 %mask_ptr, i64 %n) alwaysinline {
entry:
  %cp = inttoptr i64 %col_ptr to ptr
  %mp = inttoptr i64 %mask_ptr to ptr
  %n4 = and i64 %n, -4
  %hi0 = insertelement <4 x i64> zeroinitializer, i64 %hi, i32 0
  %vhi = shufflevector <4 x i64> %hi0, <4 x i64> zeroinitializer, <4 x i32> zeroinitializer
  br label %loop4
loop4:
  %i = phi i64 [ 0, %entry ], [ %inext, %body4 ]
  %c4 = icmp slt i64 %i, %n4
  br i1 %c4, label %body4, label %tail
body4:
  %ep = getelementptr inbounds i64, ptr %cp, i64 %i
  %v = load <4 x i64>, ptr %ep, align 8, !tbaa !17
  %lt = icmp slt <4 x i64> %v, %vhi
  %mb = zext <4 x i1> %lt to <4 x i8>
  %mep = getelementptr inbounds i8, ptr %mp, i64 %i
  %old = load <4 x i8>, ptr %mep, align 4, !tbaa !17
  %res = and <4 x i8> %old, %mb
  store <4 x i8> %res, ptr %mep, align 4, !tbaa !17
  %inext = add nuw nsw i64 %i, 4
  br label %loop4
tail:
  %it = phi i64 [ %i, %loop4 ], [ %itn, %tbody ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tbody, label %done
tbody:
  %tep = getelementptr inbounds i64, ptr %cp, i64 %it
  %tv = load i64, ptr %tep, align 8, !tbaa !17
  %tlt = icmp slt i64 %tv, %hi
  %tb = zext i1 %tlt to i8
  %tmep = getelementptr inbounds i8, ptr %mp, i64 %it
  %told = load i8, ptr %tmep, align 1, !tbaa !17
  %tres = and i8 %told, %tb
  store i8 %tres, ptr %tmep, align 1, !tbaa !17
  %itn = add nuw nsw i64 %it, 1
  br label %tail
done:
  ret i64 0
}
define internal i64 @simd_f64x4_and_range_mask(i64 %col_ptr, i64 %lo_bits, i64 %hi_bits, i64 %mask_ptr, i64 %n) alwaysinline {
entry:
  %cp = inttoptr i64 %col_ptr to ptr
  %mp = inttoptr i64 %mask_ptr to ptr
  %lo = bitcast i64 %lo_bits to double
  %hi = bitcast i64 %hi_bits to double
  %n4 = and i64 %n, -4
  %lo0 = insertelement <4 x double> zeroinitializer, double %lo, i32 0
  %vlo = shufflevector <4 x double> %lo0, <4 x double> zeroinitializer, <4 x i32> zeroinitializer
  %hi0 = insertelement <4 x double> zeroinitializer, double %hi, i32 0
  %vhi = shufflevector <4 x double> %hi0, <4 x double> zeroinitializer, <4 x i32> zeroinitializer
  br label %loop4
loop4:
  %i = phi i64 [ 0, %entry ], [ %inext, %body4 ]
  %c4 = icmp slt i64 %i, %n4
  br i1 %c4, label %body4, label %tail
body4:
  %ep = getelementptr inbounds double, ptr %cp, i64 %i
  %v = load <4 x double>, ptr %ep, align 8, !tbaa !17
  %ge = fcmp oge <4 x double> %v, %vlo
  %le = fcmp ole <4 x double> %v, %vhi
  %m = and <4 x i1> %ge, %le
  %mb = zext <4 x i1> %m to <4 x i8>
  %mep = getelementptr inbounds i8, ptr %mp, i64 %i
  %old = load <4 x i8>, ptr %mep, align 4, !tbaa !17
  %res = and <4 x i8> %old, %mb
  store <4 x i8> %res, ptr %mep, align 4, !tbaa !17
  %inext = add nuw nsw i64 %i, 4
  br label %loop4
tail:
  %it = phi i64 [ %i, %loop4 ], [ %itn, %tbody ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tbody, label %done
tbody:
  %tep = getelementptr inbounds double, ptr %cp, i64 %it
  %tv = load double, ptr %tep, align 8, !tbaa !17
  %tge = fcmp oge double %tv, %lo
  %tle = fcmp ole double %tv, %hi
  %tm = and i1 %tge, %tle
  %tb = zext i1 %tm to i8
  %tmep = getelementptr inbounds i8, ptr %mp, i64 %it
  %told = load i8, ptr %tmep, align 1, !tbaa !17
  %tres = and i8 %told, %tb
  store i8 %tres, ptr %tmep, align 1, !tbaa !17
  %itn = add nuw nsw i64 %it, 1
  br label %tail
done:
  ret i64 0
}
define internal i64 @simd_f64x4_masked_dot(i64 %a_ptr, i64 %b_ptr, i64 %mask_ptr, i64 %n) alwaysinline {
entry:
  %ap = inttoptr i64 %a_ptr to ptr
  %bp = inttoptr i64 %b_ptr to ptr
  %mp = inttoptr i64 %mask_ptr to ptr
  %n4 = and i64 %n, -4
  br label %loop4
loop4:
  %i = phi i64 [ 0, %entry ], [ %inext, %body4 ]
  %acc = phi <4 x double> [ zeroinitializer, %entry ], [ %acc_next, %body4 ]
  %c4 = icmp slt i64 %i, %n4
  br i1 %c4, label %body4, label %reduce
body4:
  %mep = getelementptr inbounds i8, ptr %mp, i64 %i
  %mv = load <4 x i8>, ptr %mep, align 4, !tbaa !17
  %mcond = icmp ne <4 x i8> %mv, zeroinitializer
  %pa = getelementptr inbounds double, ptr %ap, i64 %i
  %pb = getelementptr inbounds double, ptr %bp, i64 %i
  %va = load <4 x double>, ptr %pa, align 8, !tbaa !17
  %vb = load <4 x double>, ptr %pb, align 8, !tbaa !17
  %prod = fmul <4 x double> %va, %vb
  %mprod = select <4 x i1> %mcond, <4 x double> %prod, <4 x double> zeroinitializer
  %acc_next = fadd <4 x double> %acc, %mprod
  %inext = add nuw nsw i64 %i, 4
  br label %loop4
reduce:
  %sum0 = call double @__arvel_f64x4_tree_sum(<4 x double> %acc)
  br label %tail
tail:
  %it = phi i64 [ %i, %reduce ], [ %itn, %tbody ]
  %st = phi double [ %sum0, %reduce ], [ %st_next, %tbody ]
  %ct = icmp slt i64 %it, %n
  br i1 %ct, label %tbody, label %done
tbody:
  %tmep = getelementptr inbounds i8, ptr %mp, i64 %it
  %tb = load i8, ptr %tmep, align 1, !tbaa !17
  %tcond = icmp ne i8 %tb, 0
  %tpa = getelementptr inbounds double, ptr %ap, i64 %it
  %tpb = getelementptr inbounds double, ptr %bp, i64 %it
  %tva = load double, ptr %tpa, align 8, !tbaa !17
  %tvb = load double, ptr %tpb, align 8, !tbaa !17
  %tprod = fmul double %tva, %tvb
  %tadd = select i1 %tcond, double %tprod, double 0.0
  %st_next = fadd double %st, %tadd
  %itn = add nuw nsw i64 %it, 1
  br label %tail
done:
  %r = bitcast double %st to i64
  ret i64 %r
}
; Frozen/read-only Slice[T] views (16B {ptr, len} with !invariant.load + cold bounds traps)
define internal i64 @rt_slice_len(i64 %s) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  ret i64 %len
}
define internal i64 @rt_slice_data(i64 %s) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %r = ptrtoint ptr %d to i64
  ret i64 %r
}
define internal i64 @rt_slice_get_f64(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds double, ptr %d, i64 %idx
  %v = load i64, ptr %ep, align 8, !tbaa !17, !invariant.load !0
  ret i64 %v
}
define internal i64 @rt_slice_get_f64_unchecked(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds double, ptr %d, i64 %idx
  %v = load i64, ptr %ep, align 8, !tbaa !17, !invariant.load !0
  ret i64 %v
}
define internal i64 @rt_slice_get_f32(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds float, ptr %d, i64 %idx
  %v = load i32, ptr %ep, align 4, !tbaa !17, !invariant.load !0
  %r = zext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_slice_get_f32_unchecked(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds float, ptr %d, i64 %idx
  %v = load i32, ptr %ep, align 4, !tbaa !17, !invariant.load !0
  %r = zext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_slice_get_i64(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i64, ptr %d, i64 %idx
  %v = load i64, ptr %ep, align 8, !tbaa !17, !invariant.load !0
  ret i64 %v
}
define internal i64 @rt_slice_get_i64_unchecked(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i64, ptr %d, i64 %idx
  %v = load i64, ptr %ep, align 8, !tbaa !17, !invariant.load !0
  ret i64 %v
}
define internal i64 @rt_slice_get_i32(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i32, ptr %d, i64 %idx
  %v = load i32, ptr %ep, align 4, !tbaa !17, !invariant.load !0
  %r = sext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_slice_get_i32_unchecked(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i32, ptr %d, i64 %idx
  %v = load i32, ptr %ep, align 4, !tbaa !17, !invariant.load !0
  %r = sext i32 %v to i64
  ret i64 %r
}
define internal i64 @rt_slice_get_u8(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %lp = getelementptr inbounds i8, ptr %p, i64 8
  %len = load i64, ptr %lp, align 8, !tbaa !14
  %oob = icmp uge i64 %idx, %len
  br i1 %oob, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i8, ptr %d, i64 %idx
  %v = load i8, ptr %ep, align 1, !tbaa !17, !invariant.load !0
  %r = zext i8 %v to i64
  ret i64 %r
}
define internal i64 @rt_slice_get_u8_unchecked(i64 %s, i64 %idx) alwaysinline {
entry:
  %p = inttoptr i64 %s to ptr
  %d = load ptr, ptr %p, align 8, !tbaa !14
  %ep = getelementptr inbounds i8, ptr %d, i64 %idx
  %v = load i8, ptr %ep, align 1, !tbaa !17, !invariant.load !0
  %r = zext i8 %v to i64
  ret i64 %r
}

; ---- Pillar 3 (V5): 64-bit SWAR Scanning (`rt_ctz64`, `rt_load_u64_le`, `rt_swar_has_byte_u64`) ----
define internal i64 @rt_ctz64(i64 %x) alwaysinline {
entry:
  %r = call i64 @llvm.cttz.i64(i64 %x, i1 false)
  ret i64 %r
}
define internal i64 @rt_load_u64_le(i64 %addr) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %v = load i64, ptr %p, align 1, !tbaa !17
  ret i64 %v
}
define internal i64 @rt_swar_has_byte_u64(i64 %word, i64 %byte_val) alwaysinline {
entry:
  %b = and i64 %byte_val, 255
  %rep = mul i64 %b, 72340172838076673
  %x = xor i64 %word, %rep
  %m = sub i64 %x, 72340172838076673
  %nx = xor i64 %x, -1
  %a1 = and i64 %m, %nx
  %r = and i64 %a1, -9187201950435737472
  ret i64 %r
}

!0 = !{}
!8 = !{!"branch_weights", i32 1, i32 2000}
!9 = !{!"branch_weights", i32 2000, i32 1}
!10 = !{!"arvel_tbaa_root"}
!11 = !{!"arvel_buf_hdr", !10, i64 0}
!12 = !{!"arvel_arena_hdr", !10, i64 0}
!13 = !{!"arvel_arena_meta", !10, i64 0}
!14 = !{!11, !11, i64 0}
!15 = !{!12, !12, i64 0}
!16 = !{!13, !13, i64 0}
!18 = !{!"arvel_payload", !10, i64 0}
!17 = !{!18, !18, i64 0}
"#);
    let wide_scan = matches!(target_cpu, "x86-64-v3" | "x86-64-v4");
    let mut auto_pair = false;
    let mut auto_sum = false;
    let mut auto_bits = false;
    let mut auto_prefix = false;
    let mut auto_dot = false;
    let plans: Vec<_> = module.functions.iter().map(|f| {
        if wide_scan && loop_scans && debug_source_file.is_none() {
            loop_scan::analyze(f)
        } else if cfg!(target_arch = "x86_64") && target_cpu == "baseline" && loop_scans && debug_source_file.is_none() {
            let reduction = loop_scan::signed_sum(f).or_else(|| loop_scan::reduction(f).filter(|r|
                matches!(r, Reduction::Ordered { .. } | Reduction::Mixed { .. })));
            loop_scan::Plan { reduction, ..Default::default() }
        } else {
            loop_scan::Plan::default()
        }
    }).collect();
    for plan in &plans {
        match plan.reduction {
            Some(Reduction::Ordered { .. } | Reduction::Mixed { .. }) => auto_pair = true,
            Some(Reduction::SignedSum(..)) => auto_sum = true,
            Some(Reduction::Bits(..)) => auto_bits = true,
            Some(Reduction::Prefix(..)) => auto_prefix = true,
            Some(Reduction::Dot { .. }) => auto_dot = true,
            None => {}
        }
    }
    if auto_pair { ir.push_str(include_str!("sum_pair.ll")); }
    if auto_sum { ir.push_str(include_str!("sum_i32.ll")); }
    if auto_prefix { ir.push_str(include_str!("prefix_simd.ll")); }
    if auto_dot { ir.push_str(include_str!("ordered_dot.ll")); }
    if auto_bits { ir.push_str(include_str!("popcount_tail.ll")); }
    if module.functions.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.insts).any(|inst| {
        matches!(&inst.op, CanonOp::Call { callee, .. } if matches!(slice_intrinsic(callee), Some((SliceOp::Borrow, _))))
    }) {
        ir.push_str(include_str!("byte_slice.ll"));
        ir.push('\n');
        if wide_scan {
            ir.push_str(include_str!("byte_count_simd.ll"));
            ir.push('\n');
        }
    }
    let mut q4_dot = false;
    let mut q4_panel = false;
    for inst in module.functions.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.insts) {
        if let CanonOp::Call { callee, args } = &inst.op {
            let arity = match callee.as_str() {
                "simd_q4_q8_dot_blocks" => { q4_dot = true; 3 }
                "simd_q4_panel8" => { q4_panel = true; 4 }
                _ => continue,
            };
            if !wide_scan || arch.is_some() || !cfg!(target_arch = "x86_64") || args.len() != arity {
                return Err(format!("{callee} requires x86-64-v3/v4 and {arity} arguments"));
            }
        }
    }
    if q4_dot || q4_panel {
        // Both kernels use the AVX2 multiply-add declarations in q4_dot.
        ir.push_str(include_str!("q4_dot.ll"));
    }
    if q4_panel {
        ir.push_str(include_str!("q4_panel.ll"));
    }
    // Avoid adding the unrolled tree to unrelated compilation units.
    if auto_bits || module.functions.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.insts).any(|inst| {
        matches!(&inst.op, CanonOp::Call { callee, .. } if callee == "simd_popcount512_blocks")
    }) {
        emit_block_popcount(&mut ir);
    }
    let has_hw_fma = matches!(target_cpu, "x86-64-v3" | "x86-64-v4" | "native");
    let dot_target = if has_hw_fma { "@simd_f64x4_dot_fma" } else { "@simd_f64x4_dot_nofma" };
    writeln!(
        ir,
        "define internal i64 @simd_f64x4_dot(i64 %a_ptr, i64 %b_ptr, i64 %n) alwaysinline {{\nentry:\n  %r = call i64 {dot_target}(i64 %a_ptr, i64 %b_ptr, i64 %n)\n  ret i64 %r\n}}"
    )
    .unwrap();
    writeln!(ir, "declare {{ i64, i1 }} @llvm.sadd.with.overflow.i64(i64, i64)").unwrap();
    writeln!(ir, "declare {{ i64, i1 }} @llvm.ssub.with.overflow.i64(i64, i64)").unwrap();
    writeln!(ir, "declare {{ i64, i1 }} @llvm.smul.with.overflow.i64(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @llvm.sadd.sat.i64(i64, i64)").unwrap();
    writeln!(ir, "declare i64 @llvm.ssub.sat.i64(i64, i64)").unwrap();
    writeln!(ir, "declare double @llvm.fma.f64(double, double, double)").unwrap();
    writeln!(ir, "declare double @llvm.sqrt.f64(double)").unwrap();
    writeln!(ir, "declare float @llvm.fma.f32(float, float, float)").unwrap();
    writeln!(ir, "declare float @llvm.sqrt.f32(float)").unwrap();
    writeln!(ir, "declare double @llvm.minnum.f64(double, double)").unwrap();
    writeln!(ir, "declare double @llvm.maxnum.f64(double, double)").unwrap();
    writeln!(ir, "declare void @llvm.memcpy.p0.p0.i64(ptr noalias nocapture writeonly, ptr noalias nocapture readonly, i64, i1 immarg)").unwrap();
    if debug_source_file.is_some() {
        writeln!(ir, "declare void @llvm.dbg.declare(metadata, metadata, metadata)").unwrap();
    }
    writeln!(ir).unwrap();

    for (ename, eparams, eret) in &module.extern_decls {
        let pstr: Vec<&str> = eparams.iter().map(|t| t.llvm_name()).collect();
        writeln!(ir, "declare {} @{}({})", eret.llvm_name(), ename, pstr.join(", ")).unwrap();
    }
    if !module.extern_decls.is_empty() {
        writeln!(ir).unwrap();
    }

    // Emit `.rodata` global string constants for `CanonOp::ConstStr`
    let mut emitted_strs = std::collections::HashSet::new();
    for f in &module.functions {
        for b in &f.blocks {
            for inst in &b.insts {
                if let CanonOp::ConstStr { sym_name, bytes } = &inst.op
                    && emitted_strs.insert(sym_name.clone())
                {
                    let mut esc = String::with_capacity(bytes.len() * 2 + 4);
                    for &ch in bytes {
                        if (0x20..=0x7e).contains(&ch) && ch != b'"' && ch != b'\\' {
                            esc.push(ch as char);
                        } else {
                            write!(esc, "\\{:02X}", ch).unwrap();
                        }
                    }
                    esc.push_str("\\00");
                    let n = bytes.len() + 1;
                    writeln!(
                        ir,
                        "@\"{sym_name}\" = private unnamed_addr constant [{n} x i8] c\"{esc}\", align 1"
                    )
                    .unwrap();
                }
            }
        }
    }
    if !emitted_strs.is_empty() {
        writeln!(ir).unwrap();
    }

    let mut dbg_nodes = String::new();
    let mut next_md: u32 = 20;
    for (fi, f) in module.functions.iter().enumerate() {
        let sp_id = if debug_source_file.is_some() {
            let sp = next_md;
            let loc = next_md + 1;
            next_md += 2;
            let min_line = f
                .blocks
                .iter()
                .flat_map(|b| b.insts.iter())
                .filter_map(|inst| match &inst.op {
                    CanonOp::DbgDeclare { line, .. } if *line > 0 => Some(*line),
                    _ => None,
                })
                .min()
                .unwrap_or((fi as u32) * 10 + 1);
            writeln!(
                dbg_nodes,
                "!{sp} = distinct !DISubprogram(name: \"{}\", scope: !4, file: !4, line: {min_line}, type: !5, scopeLine: {min_line}, spFlags: DISPFlagDefinition, unit: !1)",
                f.name
            )
            .unwrap();
            writeln!(dbg_nodes, "!{loc} = !DILocation(line: {min_line}, column: 1, scope: !{sp})").unwrap();
            Some((sp, loc))
        } else {
            None
        };
        emit_fn(&mut ir, f, sp_id, &mut dbg_nodes, &mut next_md, FnTarget { wide_scan, arch }, &plans[fi])?;
        writeln!(ir).unwrap();
    }

    if let Some(src_file) = debug_source_file {
        let escaped = src_file.replace('\\', "/").replace('"', "\\\"");
        writeln!(ir, "!llvm.dbg.cu = !{{!1}}").unwrap();
        writeln!(ir, "!llvm.module.flags = !{{!2, !3}}").unwrap();
        writeln!(ir, "!1 = distinct !DICompileUnit(language: DW_LANG_C99, file: !4, producer: \"arvel v3\", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)").unwrap();
        writeln!(ir, "!2 = !{{i32 7, !\"Dwarf Version\", i32 5}}").unwrap();
        writeln!(ir, "!3 = !{{i32 2, !\"Debug Info Version\", i32 3}}").unwrap();
        writeln!(ir, "!4 = !DIFile(filename: \"{escaped}\", directory: \".\")").unwrap();
        writeln!(ir, "!5 = !DISubroutineType(types: !6)").unwrap();
        writeln!(ir, "!6 = !{{!7}}").unwrap();
        writeln!(ir, "!7 = !DIBasicType(name: \"i64\", size: 64, encoding: DW_ATE_signed)").unwrap();
        ir.push_str(&dbg_nodes);
    }

    if arch == Some(BareTarget::Thumbv7m) && module.functions.iter()
        .flat_map(|f| &f.blocks).flat_map(|b| &b.insts).any(|inst| {
            matches!(&inst.op, CanonOp::Call { callee, .. }
                if matches!(callee.as_str(), "rt_shared_add64" | "rt_shared_read64"))
        }) {
        return Err("thumbv7m lacks native 64-bit shared atomics".into());
    }
    Ok(ir)
}

fn llvm_ordering(o: AtomicOrdering) -> &'static str {
    match o {
        AtomicOrdering::Relaxed => "monotonic",
        AtomicOrdering::Acquire => "acquire",
        AtomicOrdering::Release => "release",
        AtomicOrdering::AcqRel => "acq_rel",
        AtomicOrdering::SeqCst => "seq_cst",
        AtomicOrdering::UnorderedForbidden => unreachable!("verified"),
    }
}

struct FnTarget {
    wide_scan: bool,
    arch: Option<BareTarget>,
}

fn emit_fn(
    ir: &mut String,
    f: &CanonFn,
    dbg_sp_loc: Option<(u32, u32)>,
    dbg_nodes: &mut String,
    next_md: &mut u32,
    target: FnTarget,
    plan: &loop_scan::Plan,
) -> Result<(), String> {
    let FnTarget { wide_scan, arch } = target;
    let freestanding = arch.is_some();
    let unwind = if freestanding { " nounwind" } else { "" };
    let params_str: Vec<String> = f
        .params
        .iter()
        .enumerate()
        .map(|(i, (_, ty))| match ty {
            // Static Law of Exclusivity (INV-01): disjoint `inout`/`let`/`sret` pointers never alias!
            CanonTy::Ptr => format!("ptr noalias noundef %arg{i}"),
            _ => format!("{} noundef %arg{i}", ty.llvm_name()),
        })
        .collect();
    let linkage = if f.is_exported { "" } else { "internal " };
    let dbg_attr = match dbg_sp_loc {
        Some((sp, _)) => format!(" !dbg !{sp}"),
        None => String::new(),
    };
    let mut cur_loc_id = dbg_sp_loc.map(|(_, loc)| loc);
    let mut loc_suffix = match cur_loc_id {
        Some(loc) => format!(", !dbg !{loc}"),
        None => String::new(),
    };
    writeln!(
        ir,
        "define {linkage}{} @{}({}){unwind}{dbg_attr} {{",
        f.ret_ty.llvm_name(),
        f.name,
        params_str.join(", ")
    )
    .unwrap();

    let mut tmp_counter = 0u32;
    let mut next_tmp = || {
        let t = tmp_counter;
        tmp_counter += 1;
        t
    };

    // Map each ValId to its CanonTy for typed call/store/load emission
    let mut val_tys = std::collections::HashMap::new();
    let mut slice_lengths = std::collections::HashMap::new();
    let mut dbg_slot_map = std::collections::HashMap::new();
    let mut dbg_slot_count = 0u32;
    for b in &f.blocks {
        for inst in &b.insts {
            val_tys.insert(inst.id, inst.ty);
            if let CanonOp::Call { callee, args } = &inst.op
                && matches!(slice_intrinsic(callee), Some((SliceOp::Borrow, _)))
            {
                slice_lengths.insert(inst.id, args[1]);
            }
            if dbg_sp_loc.is_some() && matches!(inst.op, CanonOp::DbgDeclare { .. }) {
                dbg_slot_map.insert(inst.id, dbg_slot_count);
                dbg_slot_count += 1;
            }
        }
    }

    let mut body_buf = String::with_capacity(1024);
    let mut final_labels: std::collections::HashMap<u32, String> = std::collections::HashMap::new();

    for (bi, b) in f.blocks.iter().enumerate() {
        if bi > 0 && matches!(plan.reduction, Some(Reduction::Prefix(..) | Reduction::SignedSum(..))) { break; }
        let mut cur_label = format!("bb{}", b.id);
        writeln!(body_buf, "{cur_label}:").unwrap();
        if bi == 0 {
            if dbg_slot_count > 0 {
                for s in 0..dbg_slot_count {
                    writeln!(body_buf, "  %dbg_{s} = alloca i64, align 8").unwrap();
                }
            }
            // Hoist all `Alloca` instructions into the entry block so loops never grow the stack
            // and LLVM SROA/mem2reg can promote stack aggregates into registers!
            for ab in &f.blocks {
                for ainst in &ab.insts {
                    if let CanonOp::Alloca { size_bytes, align_bytes } = &ainst.op {
                        let sz = (*size_bytes).max(1);
                        let al = (*align_bytes).max(1);
                        writeln!(body_buf, "  %v{} = alloca [{sz} x i8], align {al}", ainst.id).unwrap();
                    }
                }
            }
        }
        let mut pending_count = None;
        let mut pending_borrow = None;
        for (pos, inst) in b.insts.iter().enumerate() {
            let v = inst.id;
            let ty = inst.ty.llvm_name();
            match &inst.op {
                CanonOp::ConstI64(c) => {
                    writeln!(body_buf, "  %v{v} = add {ty} 0, {c}").unwrap();
                }
                CanonOp::ConstF64(c) => {
                    if inst.ty == CanonTy::F32 {
                        let bits = (*c as f32).to_bits();
                        writeln!(body_buf, "  %v{v} = bitcast i32 {bits} to float").unwrap();
                    } else {
                        let bits = c.to_bits();
                        writeln!(body_buf, "  %v{v} = bitcast i64 {bits} to double").unwrap();
                    }
                }
                CanonOp::ConstBool(c) => {
                    writeln!(body_buf, "  %v{v} = or i1 false, {}", if *c { "true" } else { "false" }).unwrap();
                }
                CanonOp::Param(idx) => {
                    match inst.ty {
                        CanonTy::Ptr => writeln!(body_buf, "  %v{v} = getelementptr i8, ptr %arg{idx}, i64 0").unwrap(),
                        CanonTy::F64 => writeln!(body_buf, "  %v{v} = fadd double %arg{idx}, -0.0").unwrap(),
                        CanonTy::F32 => writeln!(body_buf, "  %v{v} = fadd float %arg{idx}, -0.0").unwrap(),
                        CanonTy::Bool => writeln!(body_buf, "  %v{v} = or i1 %arg{idx}, false").unwrap(),
                        _ => writeln!(body_buf, "  %v{v} = add {ty} %arg{idx}, 0").unwrap(),
                    }
                }
                CanonOp::Add { lhs, rhs, .. } if plan.increments.contains(&v) => {
                    writeln!(body_buf, "  %v{v} = add i64 %v{lhs}, %v{rhs}").unwrap();
                }
                CanonOp::Add { mode, lhs, rhs } => emit_checked_int_op(&mut body_buf, v, "sadd", "add", *mode, *lhs, *rhs, &mut next_tmp, &mut cur_label),
                CanonOp::Sub { mode, lhs, rhs } => emit_checked_int_op(&mut body_buf, v, "ssub", "sub", *mode, *lhs, *rhs, &mut next_tmp, &mut cur_label),
                CanonOp::Mul { mode, lhs, rhs } => emit_checked_int_op(&mut body_buf, v, "smul", "mul", *mode, *lhs, *rhs, &mut next_tmp, &mut cur_label),
                CanonOp::SDivTrap { lhs, rhs } => {
                    let t0 = next_tmp();
                    let t1 = next_tmp();
                    let t2 = next_tmp();
                    let t3 = next_tmp();
                    writeln!(body_buf, "  %t{t0} = icmp eq i64 %v{rhs}, 0").unwrap();
                    writeln!(body_buf, "  br i1 %t{t0}, label %divz_{t0}, label %divok1_{t0}, !prof !8").unwrap();
                    writeln!(body_buf, "divz_{t0}:").unwrap();
                    writeln!(body_buf, "  call void @arvel_trap_div_zero()").unwrap();
                    writeln!(body_buf, "  unreachable").unwrap();
                    writeln!(body_buf, "divok1_{t0}:").unwrap();
                    writeln!(body_buf, "  %t{t1} = icmp eq i64 %v{lhs}, -9223372036854775808").unwrap();
                    writeln!(body_buf, "  %t{t2} = icmp eq i64 %v{rhs}, -1").unwrap();
                    writeln!(body_buf, "  %t{t3} = and i1 %t{t1}, %t{t2}").unwrap();
                    writeln!(body_buf, "  br i1 %t{t3}, label %divovf_{t0}, label %divok2_{t0}, !prof !8").unwrap();
                    writeln!(body_buf, "divovf_{t0}:").unwrap();
                    writeln!(body_buf, "  call void @arvel_trap_overflow()").unwrap();
                    writeln!(body_buf, "  unreachable").unwrap();
                    writeln!(body_buf, "divok2_{t0}:").unwrap();
                    cur_label = format!("divok2_{t0}");
                    writeln!(body_buf, "  %v{v} = sdiv i64 %v{lhs}, %v{rhs}").unwrap();
                }
                CanonOp::SRemTrap { lhs, rhs } => {
                    let t0 = next_tmp();
                    writeln!(body_buf, "  %t{t0} = icmp eq i64 %v{rhs}, 0").unwrap();
                    writeln!(body_buf, "  br i1 %t{t0}, label %remz_{t0}, label %remok_{t0}, !prof !8").unwrap();
                    writeln!(body_buf, "remz_{t0}:").unwrap();
                    writeln!(body_buf, "  call void @arvel_trap_div_zero()").unwrap();
                    writeln!(body_buf, "  unreachable").unwrap();
                    writeln!(body_buf, "remok_{t0}:").unwrap();
                    cur_label = format!("remok_{t0}");
                    writeln!(body_buf, "  %v{v} = srem i64 %v{lhs}, %v{rhs}").unwrap();
                }
                CanonOp::BitAnd { lhs, rhs } => writeln!(body_buf, "  %v{v} = and i64 %v{lhs}, %v{rhs}").unwrap(),
                CanonOp::BitOr { lhs, rhs } => writeln!(body_buf, "  %v{v} = or i64 %v{lhs}, %v{rhs}").unwrap(),
                CanonOp::BitXor { lhs, rhs } => writeln!(body_buf, "  %v{v} = xor i64 %v{lhs}, %v{rhs}").unwrap(),
                CanonOp::ShlWrap { lhs, rhs } => {
                    let t = next_tmp();
                    writeln!(body_buf, "  %t{t} = and i64 %v{rhs}, 63").unwrap();
                    writeln!(body_buf, "  %v{v} = shl i64 %v{lhs}, %t{t}").unwrap();
                }
                CanonOp::AShrWrap { lhs, rhs } => {
                    let t = next_tmp();
                    writeln!(body_buf, "  %t{t} = and i64 %v{rhs}, 63").unwrap();
                    writeln!(body_buf, "  %v{v} = ashr i64 %v{lhs}, %t{t}").unwrap();
                }
                CanonOp::FAdd { lhs, rhs, .. } => writeln!(body_buf, "  %v{v} = fadd {ty} %v{lhs}, %v{rhs}").unwrap(),
                CanonOp::FSub { lhs, rhs, .. } => writeln!(body_buf, "  %v{v} = fsub {ty} %v{lhs}, %v{rhs}").unwrap(),
                CanonOp::FMul { lhs, rhs, .. } => writeln!(body_buf, "  %v{v} = fmul {ty} %v{lhs}, %v{rhs}").unwrap(),
                CanonOp::FDiv { lhs, rhs, .. } => writeln!(body_buf, "  %v{v} = fdiv {ty} %v{lhs}, %v{rhs}").unwrap(),
                CanonOp::Fma { a, b, c, .. } => {
                    let intr = if inst.ty == CanonTy::F32 { "@llvm.fma.f32" } else { "@llvm.fma.f64" };
                    writeln!(body_buf, "  %v{v} = call {ty} {intr}({ty} %v{a}, {ty} %v{b}, {ty} %v{c})").unwrap();
                }
                CanonOp::FMin { lhs, rhs, .. } => {
                    writeln!(body_buf, "  %v{v} = call double @llvm.minnum.f64(double %v{lhs}, double %v{rhs})").unwrap();
                }
                CanonOp::FMax { lhs, rhs, .. } => {
                    writeln!(body_buf, "  %v{v} = call double @llvm.maxnum.f64(double %v{lhs}, double %v{rhs})").unwrap();
                }
                CanonOp::CanonNan { src } => {
                    let t0 = next_tmp();
                    let t1 = next_tmp();
                    writeln!(body_buf, "  %t{t0} = fcmp uno double %v{src}, %v{src}").unwrap();
                    writeln!(body_buf, "  %t{t1} = bitcast i64 9221120237041090560 to double").unwrap();
                    writeln!(body_buf, "  %v{v} = select i1 %t{t0}, double %t{t1}, double %v{src}").unwrap();
                }
                CanonOp::FSqrt { src } => {
                    let intr = if inst.ty == CanonTy::F32 { "@llvm.sqrt.f32" } else { "@llvm.sqrt.f64" };
                    writeln!(body_buf, "  %v{v} = call {ty} {intr}({ty} %v{src})").unwrap();
                }
                CanonOp::FNeg { src } => {
                    writeln!(body_buf, "  %v{v} = fneg {ty} %v{src}").unwrap();
                }
                CanonOp::Sitofp { src } => {
                    writeln!(body_buf, "  %v{v} = sitofp i64 %v{src} to {ty}").unwrap();
                }
                CanonOp::Fptosi { src } => {
                    let sty = val_tys.get(src).copied().unwrap_or(CanonTy::F64);
                    writeln!(body_buf, "  %v{v} = fptosi {} %v{src} to i64", sty.llvm_name()).unwrap();
                }
                CanonOp::FpExt { src } => {
                    writeln!(body_buf, "  %v{v} = fpext float %v{src} to double").unwrap();
                }
                CanonOp::FpTrunc { src } => {
                    writeln!(body_buf, "  %v{v} = fptrunc double %v{src} to float").unwrap();
                }
                CanonOp::BitcastToI64 { src } => {
                    let sty = val_tys.get(src).copied().unwrap_or(CanonTy::F64);
                    if sty == CanonTy::F32 {
                        let t0 = next_tmp();
                        writeln!(body_buf, "  %t{t0} = bitcast float %v{src} to i32").unwrap();
                        writeln!(body_buf, "  %v{v} = zext i32 %t{t0} to i64").unwrap();
                    } else {
                        writeln!(body_buf, "  %v{v} = bitcast double %v{src} to i64").unwrap();
                    }
                }
                CanonOp::BitcastFromI64 { src } => {
                    if inst.ty == CanonTy::F32 {
                        let t0 = next_tmp();
                        writeln!(body_buf, "  %t{t0} = trunc i64 %v{src} to i32").unwrap();
                        writeln!(body_buf, "  %v{v} = bitcast i32 %t{t0} to float").unwrap();
                    } else {
                        writeln!(body_buf, "  %v{v} = bitcast i64 %v{src} to double").unwrap();
                    }
                }
                CanonOp::ICmp { pred, lhs, rhs } => {
                    let p = match pred {
                        CmpPred::Eq => "eq",
                        CmpPred::Ne => "ne",
                        CmpPred::Slt => "slt",
                        CmpPred::Sle => "sle",
                        CmpPred::Sgt => "sgt",
                        CmpPred::Sge => "sge",
                        CmpPred::Ult => "ult",
                        CmpPred::Ule => "ule",
                        CmpPred::Ugt => "ugt",
                        CmpPred::Uge => "uge",
                        _ => "eq",
                    };
                    writeln!(body_buf, "  %v{v} = icmp {p} i64 %v{lhs}, %v{rhs}").unwrap();
                }
                CanonOp::FCmp { pred, lhs, rhs } => {
                    let p = match pred {
                        CmpPred::Oeq => "oeq",
                        CmpPred::One => "one",
                        CmpPred::Olt => "olt",
                        CmpPred::Ole => "ole",
                        CmpPred::Ogt => "ogt",
                        CmpPred::Oge => "oge",
                        _ => "oeq",
                    };
                    let fty = val_tys.get(lhs).copied().unwrap_or(CanonTy::F64);
                    writeln!(body_buf, "  %v{v} = fcmp {p} {} %v{lhs}, %v{rhs}", fty.llvm_name()).unwrap();
                }
                CanonOp::Alloca { .. } => {
                    // Already hoisted to entry block `bb0` for zero stack growth & full SROA/mem2reg
                }
                CanonOp::Load { ptr } => {
                    writeln!(body_buf, "  %v{v} = load {ty}, ptr %v{ptr}, align {}", inst.ty.align_bytes()).unwrap();
                }
                CanonOp::Store { ptr, val } => {
                    let vty = val_tys.get(val).copied().unwrap_or(CanonTy::I64);
                    writeln!(body_buf, "  store {} %v{val}, ptr %v{ptr}, align {}", vty.llvm_name(), vty.align_bytes()).unwrap();
                }
                CanonOp::FieldAddr { base, byte_offset } => {
                    writeln!(body_buf, "  %v{v} = getelementptr inbounds i8, ptr %v{base}, i64 {byte_offset}").unwrap();
                }
                CanonOp::FreezeZeroInit { .. } => {
                    writeln!(body_buf, "  %v{v} = add i64 0, 0").unwrap();
                }
                CanonOp::PtrToInt { ptr } => {
                    writeln!(body_buf, "  %v{v} = ptrtoint ptr %v{ptr} to i64").unwrap();
                }
                CanonOp::IntToPtr { val } => {
                    writeln!(body_buf, "  %v{v} = inttoptr i64 %v{val} to ptr").unwrap();
                }
                CanonOp::ConstStr { sym_name, .. } => {
                    writeln!(body_buf, "  %v{v} = ptrtoint ptr @\"{sym_name}\" to i64").unwrap();
                }
                CanonOp::FnAddr { sym_name } => {
                    writeln!(body_buf, "  %v{v} = ptrtoint ptr @{sym_name} to i64").unwrap();
                }
                CanonOp::DbgDeclare { name, line, param_idx, val } => {
                    if let (Some((sp, _)), Some(&slot)) = (dbg_sp_loc, dbg_slot_map.get(&v)) {
                        let lv_md = *next_md;
                        let loc_md = *next_md + 1;
                        let next_loc_md = *next_md + 2;
                        *next_md += 3;
                        let esc_name = name.replace('"', "\\\"");
                        let arg_clause = if *param_idx > 0 {
                            format!(", arg: {param_idx}")
                        } else {
                            String::new()
                        };
                        writeln!(
                            dbg_nodes,
                            "!{lv_md} = !DILocalVariable(name: \"{esc_name}\"{arg_clause}, scope: !{sp}, file: !4, line: {line}, type: !7)"
                        )
                        .unwrap();
                        writeln!(
                            dbg_nodes,
                            "!{loc_md} = !DILocation(line: {line}, column: 1, scope: !{sp})"
                        )
                        .unwrap();
                        writeln!(
                            dbg_nodes,
                            "!{next_loc_md} = !DILocation(line: {}, column: 1, scope: !{sp})",
                            line + 1
                        )
                        .unwrap();
                        writeln!(
                            body_buf,
                            "  call void @llvm.dbg.declare(metadata ptr %dbg_{slot}, metadata !{lv_md}, metadata !DIExpression()), !dbg !{loc_md}"
                        )
                        .unwrap();
                        let vty = val_tys.get(val).copied().unwrap_or(CanonTy::I64);
                        if vty == CanonTy::I64 {
                            writeln!(
                                body_buf,
                                "  store i64 %v{val}, ptr %dbg_{slot}, align 8, !dbg !{loc_md}"
                            )
                            .unwrap();
                        }
                        cur_loc_id = Some(next_loc_md);
                        loc_suffix = format!(", !dbg !{next_loc_md}");
                    }
                    let _ = cur_loc_id;
                }
                CanonOp::AtomicLoad { ptr, ordering } => {
                    writeln!(body_buf, "  %v{v} = load atomic {ty}, ptr %v{ptr} {}, align {}", llvm_ordering(*ordering), inst.ty.align_bytes()).unwrap();
                }
                CanonOp::AtomicStore { ptr, val, ordering } => {
                    let vty = val_tys.get(val).copied().unwrap_or(CanonTy::I64);
                    writeln!(body_buf, "  store atomic {} %v{val}, ptr %v{ptr} {}, align {}", vty.llvm_name(), llvm_ordering(*ordering), vty.align_bytes()).unwrap();
                }
                CanonOp::Fence { ordering } => {
                    writeln!(body_buf, "  fence {}", llvm_ordering(*ordering)).unwrap();
                }
                CanonOp::ArenaNew { elem_size, initial_cap, tag } => {
                    writeln!(body_buf, "  %v{v} = call ptr @arvel_arena_new(i32 {elem_size}, i32 {initial_cap}, i8 {tag})").unwrap();
                }
                CanonOp::ArenaDrop { arena } => {
                    writeln!(body_buf, "  call void @arvel_arena_drop(ptr %v{arena})").unwrap();
                }
                CanonOp::ArenaInsert { arena, elem_ptr } => {
                    writeln!(body_buf, "  %v{v} = call i64 @arvel_arena_insert(ptr %v{arena}, ptr %v{elem_ptr})").unwrap();
                }
                CanonOp::ArenaRemove { arena, handle, out_ptr } => {
                    writeln!(body_buf, "  %v{v} = call i1 @arvel_arena_remove(ptr %v{arena}, i64 %v{handle}, ptr %v{out_ptr})").unwrap();
                }
                CanonOp::ArenaContains { arena, handle } => {
                    writeln!(body_buf, "  %v{v} = call i1 @arvel_arena_contains(ptr %v{arena}, i64 %v{handle})").unwrap();
                }
                CanonOp::ArenaGetChecked { arena, handle } => {
                    writeln!(body_buf, "  %v{v} = call ptr @arvel_arena_get_checked(ptr %v{arena}, i64 %v{handle})").unwrap();
                }
                CanonOp::ArenaPin { arena, handle } => {
                    writeln!(body_buf, "  %v{v} = call i32 @arvel_arena_pin(ptr %v{arena}, i64 %v{handle})").unwrap();
                }
                CanonOp::ArenaGetPinned { arena, pinned } => {
                    writeln!(body_buf, "  %v{v} = call ptr @arvel_arena_get_pinned(ptr %v{arena}, i32 %v{pinned})").unwrap();
                }
                CanonOp::Call { callee, args } if matches!(slice_intrinsic(callee), Some((SliceOp::Borrow, _))) => {
                    let width = slice_intrinsic(callee).unwrap().1.size_bytes();
                    if let Some(first) = pending_borrow.take() {
                        writeln!(body_buf, "  ; arvel-scan {}: shared range check for adjacent borrows", f.name).unwrap();
                        writeln!(body_buf, "  %v{v} = call i64 @arvel.slice.pair(i64 %v{first}, i64 %v{}, i64 %v{}, i64 {width})", args[0], args[1]).unwrap();
                    } else if plan.reduction.is_some()
                        && let Some(next) = b.insts[pos + 1..].iter().find(|i|
                            !matches!(i.op, CanonOp::DbgDeclare { .. }) || dbg_sp_loc.is_some())
                        && let CanonOp::Call { callee: other, args: rhs } = &next.op
                        && other == callee && rhs[1] == args[1]
                    {
                        // Nothing can observe the first handle before the second check.
                        writeln!(body_buf, "  %v{v} = add i64 %v{}, 0", args[0]).unwrap();
                        pending_borrow = Some(v);
                    } else {
                        writeln!(body_buf, "  %v{v} = call i64 @arvel.slice.borrow(i64 %v{}, i64 %v{}, i64 {width})", args[0], args[1]).unwrap();
                    }
                }
                CanonOp::Call { callee, args } if matches!(slice_intrinsic(callee), Some((SliceOp::Len, _))) => {
                    let n = slice_lengths[&args[0]];
                    writeln!(body_buf, "  %v{v} = add i64 %v{n}, 0").unwrap();
                }
                CanonOp::Call { callee, args } if callee == "rt_bytes_word" || (callee == "rt_bytes_get" && !plan.reads.contains(&v)) => {
                    let (s, idx) = (args[0], args[1]);
                    let n = slice_lengths[&s];
                    let wide = callee == "rt_bytes_word";
                    writeln!(body_buf, "  %v{v} = call i64 @arvel.slice.read(i64 %v{s}, i64 %v{n}, i64 %v{idx}, i1 {wide})").unwrap();
                }
                CanonOp::Call { callee, args } if matches!(slice_intrinsic(callee), Some((SliceOp::Get, _))) => {
                    let kind = slice_intrinsic(callee).unwrap().1;
                    let (s, idx) = (args[0], args[1]);
                    let n = slice_lengths[&s];
                    if plan.reads.contains(&v) {
                        writeln!(body_buf, "  ; arvel-scan {} %v{v}: unit-stride read proven in bounds", f.name).unwrap();
                        writeln!(body_buf, "  %base{v} = inttoptr i64 %v{s} to ptr").unwrap();
                        writeln!(body_buf, "  %at{v} = getelementptr {}, ptr %base{v}, i64 %v{idx}", kind.llvm_name()).unwrap();
                    } else {
                        writeln!(body_buf, "  %at{v} = call ptr @arvel.slice.at(i64 %v{s}, i64 %v{n}, i64 %v{idx}, i64 {})", kind.size_bytes()).unwrap();
                    }
                    if callee == "rt_bytes_get" {
                        writeln!(body_buf, "  %byte{v} = load i8, ptr %at{v}, align 1").unwrap();
                        writeln!(body_buf, "  %v{v} = zext i8 %byte{v} to i64").unwrap();
                    } else if kind == CanonTy::I32 {
                        writeln!(body_buf, "  %narrow{v} = load i32, ptr %at{v}, align 1").unwrap();
                        writeln!(body_buf, "  %v{v} = sext i32 %narrow{v} to i64").unwrap();
                    } else {
                        writeln!(body_buf, "  %v{v} = load {ty}, ptr %at{v}, align 1").unwrap();
                    }
                }
                CanonOp::Call { callee, args } if callee == "rt_bytes_count" => {
                    let (s, key) = (args[0], args[1]);
                    let n = slice_lengths[&s];
                    // Only sink a read past literal constants. Never cross a
                    // call, store, branch, trap, debug use or dependency.
                    if pending_count.is_none() {
                        let next = b.insts[pos + 1..].iter().find(|i| {
                            !(matches!(i.op, CanonOp::ConstI64(_))
                                || (dbg_sp_loc.is_none() && matches!(i.op, CanonOp::DbgDeclare { .. })))
                        });
                        let reason = match next.map(|i| &i.op) {
                            Some(CanonOp::Call { callee, args }) if callee == "rt_bytes_count" => {
                                if args[0] != s {
                                    "different byte slices"
                                } else if args[1] == v {
                                    "second count depends on the first"
                                } else {
                                    pending_count = Some((v, key));
                                    continue;
                                }
                            }
                            Some(CanonOp::Call { .. } | CanonOp::Store { .. }) => "intervening call or store",
                            Some(CanonOp::DbgDeclare { .. }) => "debug variable needs the result",
                            _ => "no adjacent independent count",
                        };
                        writeln!(body_buf, "  ; arvel-scan {} %v{v}: separate scan ({reason})", f.name).unwrap();
                    }
                    let (first, a) = pending_count.take().unwrap_or((v, key));
                    if first != v {
                        writeln!(body_buf, "  ; arvel-scan {} %v{first} and %v{v}: fused two counts into one loop", f.name).unwrap();
                    }
                    let kernel = if wide_scan { "count32" } else { "count2" };
                    if wide_scan {
                        writeln!(body_buf, "  ; arvel-scan {} %v{v}: 32-byte SIMD blocks with a bounded tail", f.name).unwrap();
                    }
                    writeln!(body_buf, "  %scan{v} = call {{i64, i64}} @arvel.slice.{kernel}(i64 %v{s}, i64 %v{n}, i64 %v{a}, i64 %v{key})").unwrap();
                    writeln!(body_buf, "  %v{first} = extractvalue {{i64, i64}} %scan{v}, 0").unwrap();
                    if first != v {
                        writeln!(body_buf, "  %v{v} = extractvalue {{i64, i64}} %scan{v}, 1").unwrap();
                    }
                }
                CanonOp::Call { callee, args } if callee == "rt_asm_i64" => {
                    let expr = bare_asm::expression(arch, f, args)?;
                    writeln!(body_buf, "  %v{v} = call i64 {expr}").unwrap();
                }
                CanonOp::Call { callee, args } if callee.starts_with("arvel.packed.") => {
                    let kind = callee.rsplit('.').next().unwrap();
                    let bits = match kind {
                        "i8" | "u8" => 8,
                        "i16" | "u16" => 16,
                        "i32" | "u32" => 32,
                        "i64" | "u64" => 64,
                        _ => return Err(format!("unsupported packed type {kind}")),
                    };
                    writeln!(body_buf, "  %field{v} = inttoptr i64 %v{} to ptr", args[0]).unwrap();
                    if let [_, value] = args.as_slice() {
                        if bits < 64 {
                            writeln!(body_buf, "  %n{v} = trunc i64 %v{value} to i{bits}").unwrap();
                            writeln!(body_buf, "  store i{bits} %n{v}, ptr %field{v}, align 1").unwrap();
                        } else {
                            writeln!(body_buf, "  store i64 %v{value}, ptr %field{v}, align 1").unwrap();
                        }
                        writeln!(body_buf, "  %v{v} = add i64 0, 0").unwrap();
                    } else if bits < 64 {
                        let extend = if kind.starts_with('i') { "sext" } else { "zext" };
                        writeln!(body_buf, "  %n{v} = load i{bits}, ptr %field{v}, align 1").unwrap();
                        writeln!(body_buf, "  %v{v} = {extend} i{bits} %n{v} to i64").unwrap();
                    } else {
                        writeln!(body_buf, "  %v{v} = load i64, ptr %field{v}, align 1").unwrap();
                    }
                }
                CanonOp::Call { callee, args } => {
                    let astr: Vec<String> = args
                        .iter()
                        .map(|a| {
                            let aty = val_tys.get(a).copied().unwrap_or(CanonTy::I64);
                            format!("{} %v{a}", aty.llvm_name())
                        })
                        .collect();
                    if inst.ty == CanonTy::Void {
                        writeln!(body_buf, "  call void @{callee}({}){loc_suffix}", astr.join(", ")).unwrap();
                    } else {
                        writeln!(body_buf, "  %v{v} = call {ty} @{callee}({}){loc_suffix}", astr.join(", ")).unwrap();
                    }
                }
                CanonOp::Phi { incoming } => {
                    let inc: Vec<String> = incoming
                        .iter()
                        .map(|(pb, vi)| {
                            if let Some(Reduction::Bits(_, _, idx) | Reduction::Dot { idx, .. } | Reduction::Ordered { idx, .. } | Reduction::Mixed { idx, .. }) = plan.reduction
                                && *pb == f.blocks[0].id {
                                let seed = if idx == v { "start" } else { "sum" };
                                return format!("[ %vector_{seed}, %__PRED_BB{pb}__ ]");
                            }
                            format!("[ %v{vi}, %__PRED_BB{pb}__ ]")
                        })
                        .collect();
                    writeln!(body_buf, "  %v{v} = phi {ty} {}", inc.join(", ")).unwrap();
                }
                CanonOp::Br { target } => {
                    if bi == 0 {
                        match plan.reduction {
                            Some(Reduction::Mixed { x, y, n, .. }) => {
                                writeln!(body_buf, "  ; arvel-scan {}: vectorized mixed i32/i64 sum", f.name).unwrap();
                                writeln!(body_buf, "  %vector_start = and i64 %v{n}, -4").unwrap();
                                writeln!(body_buf, "  %vector_sum = call i64 @arvel.mixed.sum(i64 %v{x}, i64 %v{y}, i64 %vector_start)").unwrap();
                            }
                            Some(Reduction::Ordered { x, n, start, .. }) => {
                                writeln!(body_buf, "  ; arvel-scan {}: vector loads with ordered f32 sum", f.name).unwrap();
                                writeln!(body_buf, "  %vector_start = and i64 %v{n}, -4").unwrap();
                                writeln!(body_buf, "  %vector_sum = call float @arvel.ordered.sum(i64 %v{x}, i64 %vector_start, float %v{start})").unwrap();
                            }
                            Some(Reduction::Dot { x, y, n, start, .. }) => {
                                writeln!(body_buf, "  ; arvel-scan {}: vectorized f32 products with ordered additions", f.name).unwrap();
                                writeln!(body_buf, "  %vector_start = and i64 %v{n}, -4").unwrap();
                                writeln!(body_buf, "  %vector_sum = call float @arvel.ordered.dot(i64 %v{x}, i64 %v{y}, i64 %vector_start, float %v{start})").unwrap();
                            }
                            Some(Reduction::Bits(src, n, _)) => {
                                writeln!(body_buf, "  ; arvel-scan {}: vectorized byte popcount reduction", f.name).unwrap();
                                writeln!(body_buf, "  %blocks = lshr i64 %v{n}, 9").unwrap();
                                writeln!(body_buf, "  %block_end = and i64 %v{n}, -512").unwrap();
                                writeln!(body_buf, "  %vector_start = and i64 %v{n}, -8").unwrap();
                                writeln!(body_buf, "  %block_sum = call i64 @simd_popcount512_blocks(i64 %v{src}, i64 %blocks)").unwrap();
                                writeln!(body_buf, "  %vector_sum = call i64 @arvel.popcount.words(i64 %v{src}, i64 %block_end, i64 %vector_start, i64 %block_sum)").unwrap();
                            }
                            Some(Reduction::SignedSum(src, n)) => {
                                writeln!(body_buf, "  ; arvel-scan {}: signed i32 wrapping reduction", f.name).unwrap();
                                writeln!(body_buf, "  %src = inttoptr i64 %v{src} to ptr").unwrap();
                                writeln!(body_buf, "  %total = call i64 @arvel.sum.i32(ptr %src, i64 %v{n})").unwrap();
                                writeln!(body_buf, "  ret i64 %total").unwrap();
                                continue;
                            }
                            Some(Reduction::Prefix(x, y, n)) => {
                                writeln!(body_buf, "  ; arvel-scan {}: vectorized first mismatch", f.name).unwrap();
                                writeln!(body_buf, "  %prefix = call i64 @arvel.prefix(i64 %v{x}, i64 %v{y}, i64 %v{n})").unwrap();
                                writeln!(body_buf, "  ret i64 %prefix").unwrap();
                                continue;
                            }
                            None => {}
                        }
                    }
                    writeln!(body_buf, "  br label %bb{target}").unwrap();
                }
                CanonOp::CondBr { cond, then_blk, else_blk } => {
                    writeln!(body_buf, "  br i1 %v{cond}, label %bb{then_blk}, label %bb{else_blk}").unwrap();
                }
                CanonOp::Ret { val } => match val {
                    Some(rv) => writeln!(body_buf, "  ret {} %v{rv}{loc_suffix}", f.ret_ty.llvm_name()).unwrap(),
                    None => writeln!(body_buf, "  ret void{loc_suffix}").unwrap(),
                },
                CanonOp::TrapOverflow => {
                    writeln!(body_buf, "  call void @arvel_trap_overflow()").unwrap();
                    writeln!(body_buf, "  unreachable").unwrap();
                }
                CanonOp::TrapDivZero => {
                    writeln!(body_buf, "  call void @arvel_trap_div_zero()").unwrap();
                    writeln!(body_buf, "  unreachable").unwrap();
                }
                CanonOp::TrapArenaStale => {
                    writeln!(body_buf, "  call void @arvel_trap_arena_stale()").unwrap();
                    writeln!(body_buf, "  unreachable").unwrap();
                }
                CanonOp::TrapUnreachable => {
                    writeln!(body_buf, "  call void @arvel_trap_unreachable()").unwrap();
                    writeln!(body_buf, "  unreachable").unwrap();
                }
                CanonOp::UndefForbidden | CanonOp::PoisonForbidden => {
                    unreachable!("rejected by verify_canon_module")
                }
            }
        }
        final_labels.insert(b.id, cur_label);
    }
    for (bid, lbl) in &final_labels {
        body_buf = body_buf.replace(&format!("__PRED_BB{bid}__"), lbl);
    }
    ir.push_str(&body_buf);
    writeln!(ir, "}}").unwrap();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_checked_int_op<F: FnMut() -> u32>(
    ir: &mut String,
    v: u32,
    ovf_intr: &str,
    plain_op: &str,
    mode: ArithMode,
    lhs: u32,
    rhs: u32,
    next_tmp: &mut F,
    cur_label: &mut String,
) {
    match mode {
        ArithMode::Wrap => {
            // Explicitly ZERO `nsw`/`nuw`!
            writeln!(ir, "  %v{v} = {plain_op} i64 %v{lhs}, %v{rhs}").unwrap();
        }
        ArithMode::ProvenNoOverflow => {
            // Statically proven non-overflowing signed & unsigned (Pillar 1A range proof)
            writeln!(ir, "  %v{v} = {plain_op} nsw nuw i64 %v{lhs}, %v{rhs}").unwrap();
        }
        ArithMode::ProvenNoSignedOverflow => {
            // Statically proven non-overflowing signed (Pillar 1A range proof)
            writeln!(ir, "  %v{v} = {plain_op} nsw i64 %v{lhs}, %v{rhs}").unwrap();
        }
        ArithMode::Sat => {
            if ovf_intr == "sadd" || ovf_intr == "ssub" {
                writeln!(ir, "  %v{v} = call i64 @llvm.{ovf_intr}.sat.i64(i64 %v{lhs}, i64 %v{rhs})").unwrap();
            } else {
                // Saturating signed mul via overflow intrinsic + sign select
                let t0 = next_tmp();
                let t1 = next_tmp();
                let t2 = next_tmp();
                let t3 = next_tmp();
                let t4 = next_tmp();
                let t5 = next_tmp();
                writeln!(ir, "  %t{t0} = call {{ i64, i1 }} @llvm.smul.with.overflow.i64(i64 %v{lhs}, i64 %v{rhs})").unwrap();
                writeln!(ir, "  %t{t1} = extractvalue {{ i64, i1 }} %t{t0}, 0").unwrap();
                writeln!(ir, "  %t{t2} = extractvalue {{ i64, i1 }} %t{t0}, 1").unwrap();
                writeln!(ir, "  %t{t3} = xor i64 %v{lhs}, %v{rhs}").unwrap();
                writeln!(ir, "  %t{t4} = icmp slt i64 %t{t3}, 0").unwrap();
                writeln!(ir, "  %t{t5} = select i1 %t{t4}, i64 -9223372036854775808, i64 9223372036854775807").unwrap();
                writeln!(ir, "  %v{v} = select i1 %t{t2}, i64 %t{t5}, i64 %t{t1}").unwrap();
            }
        }
        ArithMode::Trap => {
            let t0 = next_tmp();
            let t1 = next_tmp();
            writeln!(ir, "  %t{t0} = call {{ i64, i1 }} @llvm.{ovf_intr}.with.overflow.i64(i64 %v{lhs}, i64 %v{rhs})").unwrap();
            writeln!(ir, "  %t{t1} = extractvalue {{ i64, i1 }} %t{t0}, 1").unwrap();
            writeln!(ir, "  br i1 %t{t1}, label %ovf_{t0}, label %ok_{t0}, !prof !8").unwrap();
            writeln!(ir, "ovf_{t0}:").unwrap();
            writeln!(ir, "  call void @arvel_trap_overflow()").unwrap();
            writeln!(ir, "  unreachable").unwrap();
            writeln!(ir, "ok_{t0}:").unwrap();
            *cur_label = format!("ok_{t0}");
            writeln!(ir, "  %v{v} = extractvalue {{ i64, i1 }} %t{t0}, 0").unwrap();
        }
        ArithMode::UntaggedForbidden => unreachable!("rejected by verifier"),
    }
}
