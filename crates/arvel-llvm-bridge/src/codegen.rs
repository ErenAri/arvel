//! Dual-Tier Native Object Codegen Driver consuming ONE Single Legalized LLVM IR (`INV-11`).

use crate::llvm_ir::emit_llvm_ir_with_debug;
use arvel_abi::CanonModule;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CodegenTier {
    /// Tier-1 Dev: TPDE-LLVM (Linux ELF in-memory) or LLVM `-O0` FastISel (Windows/macOS/full `-g`).
    Tier1Dev,
    /// Tier-2 Release: LLVM `-O2`/`-O3` (+ ThinLTO).
    Tier2Release,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BackendDriverKind {
    /// In-memory C++20 TPDE-LLVM bridge (Linux ELF with `ARVEL_ENABLE_TPDE`).
    InMemoryTpdeLlvm,
    /// In-memory C++20 LLVM PassBuilder/FastISel bridge (`LLVMConfig.cmake`).
    InMemoryLlvmCpp,
    /// Automatic `clang -x ir` subprocess driver behind the exact same legalized LLVM IR.
    ClangLlvmIrDriver,
}

#[derive(Clone, Debug)]
pub struct CodegenConfig {
    pub tier: CodegenTier,
    pub opt_level: u8, // 0 for Tier1Dev, 2 or 3 for Tier2Release
    pub split_dwarf: bool,
    pub emit_debug_lines: bool,
    pub debug_source_file: Option<String>,
}

impl CodegenConfig {
    pub fn dev() -> Self {
        Self {
            tier: CodegenTier::Tier1Dev,
            opt_level: 0,
            split_dwarf: cfg!(target_os = "linux"),
            emit_debug_lines: true,
            debug_source_file: None,
        }
    }

    pub fn dev_debug(source_file: impl Into<String>) -> Self {
        Self {
            tier: CodegenTier::Tier1Dev,
            opt_level: 0,
            split_dwarf: cfg!(target_os = "linux"),
            emit_debug_lines: true,
            debug_source_file: Some(source_file.into()),
        }
    }

    pub fn release() -> Self {
        Self {
            tier: CodegenTier::Tier2Release,
            opt_level: 3,
            split_dwarf: false,
            emit_debug_lines: false,
            debug_source_file: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CodegenResult {
    pub obj_path: PathBuf,
    pub ll_path: PathBuf,
    pub driver: BackendDriverKind,
    pub codegen_ms: f64,
    pub obj_bytes: u64,
}

/// Locate `clang` on `$PATH` or standard Windows LLVM install path.
pub fn detect_clang() -> Option<PathBuf> {
    if let Ok(out) = Command::new("clang").arg("--version").output()
        && out.status.success()
    {
        return Some(PathBuf::from("clang"));
    }
    let win_default = PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe");
    if win_default.exists() {
        return Some(win_default);
    }
    None
}

/// Compile `runtime/arvel_rt.c` into a cached native object file (`arvel_rt.obj` / `arvel_rt.o`).
pub fn compile_runtime_obj(runtime_c_path: &Path, out_obj: &Path, tier: CodegenTier) -> Result<PathBuf, String> {
    let clang = detect_clang().ok_or_else(|| "clang not found on host".to_owned())?;
    if let Some(parent) = out_obj.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let opt = match tier {
        CodegenTier::Tier1Dev => "-O0",
        CodegenTier::Tier2Release => "-O3",
    };
    let out = Command::new(&clang)
        .args(["-std=c11", opt, "-c"])
        .arg(runtime_c_path)
        .arg("-o")
        .arg(out_obj)
        .output()
        .map_err(|e| format!("failed to spawn clang for runtime: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "clang runtime build failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(out_obj.to_path_buf())
}

/// Emit legalized LLVM IR and compile a `CanonModule` to a native `.obj`/`.o` file.
pub fn compile_canon_module_to_obj(
    module: &CanonModule,
    out_dir: &Path,
    cfg: &CodegenConfig,
) -> Result<CodegenResult, String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("create_dir_all failed: {e}"))?;
    let ir_text = emit_llvm_ir_with_debug(module, cfg.debug_source_file.as_deref())?;
    let ll_path = out_dir.join(format!("{}.ll", module.name));
    let ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let obj_path = out_dir.join(format!("{}.{ext}", module.name));
    fs::write(&ll_path, &ir_text).map_err(|e| format!("write .ll failed: {e}"))?;

    let clang = detect_clang().ok_or_else(|| "clang not found on host".to_owned())?;
    let t0 = Instant::now();
    let mut cmd = Command::new(&clang);
    cmd.args(["-x", "ir", "-c"]);
    match cfg.tier {
        CodegenTier::Tier1Dev => {
            cmd.arg("-O0");
        }
        CodegenTier::Tier2Release => {
            if cfg.opt_level >= 3 {
                cmd.arg("-O3");
            } else {
                cmd.arg("-O2");
            }
        }
    }
    if cfg.debug_source_file.is_some() {
        if cfg!(target_os = "linux") {
            cmd.arg("-g").arg("-gdwarf-5");
            if cfg.split_dwarf {
                cmd.arg("-gsplit-dwarf");
            }
        } else {
            cmd.arg("-g");
        }
    } else if cfg.split_dwarf && cfg!(target_os = "linux") {
        cmd.arg("-gsplit-dwarf");
    }
    // Strict IEEE-754: disable implicit FMA contraction
    cmd.arg("-ffp-contract=off");
    cmd.arg("-Wno-override-module");
    cmd.arg(&ll_path);
    cmd.arg("-o");
    cmd.arg(&obj_path);

    let output = cmd
        .output()
        .map_err(|e| format!("failed to run clang on {}: {e}", ll_path.display()))?;
    let codegen_ms = t0.elapsed().as_secs_f64() * 1000.0;

    if !output.status.success() {
        return Err(format!(
            "clang LLVM IR compilation failed for {}:\n{}",
            module.name,
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let obj_bytes = fs::metadata(&obj_path).map(|m| m.len()).unwrap_or(0);
    Ok(CodegenResult {
        obj_path,
        ll_path,
        driver: BackendDriverKind::ClangLlvmIrDriver,
        codegen_ms,
        obj_bytes,
    })
}
