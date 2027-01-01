//! Dual-Tier Native Object Codegen Driver consuming ONE Single Legalized LLVM IR (`INV-11`).

use crate::llvm_ir::emit_with_loop_scans;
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
pub enum Pgo {
    Generate,
    Use(PathBuf),
}

#[derive(Clone, Copy, Debug)]
pub enum MachineSchedule {
    TopDown,
    BottomUp,
}

#[derive(Clone, Debug)]
pub struct CodegenConfig {
    /// Request Clang's target-specific frame measurements for this object.
    pub stack_usage: bool,
    pub pgo: Option<Pgo>,
    pub no_loop_scans: bool,
    pub schedule: Option<MachineSchedule>,
    pub tier: CodegenTier,
    pub opt_level: u8, // 0 for Tier1Dev, 2 or 3 for Tier2Release
    pub split_dwarf: bool,
    pub emit_debug_lines: bool,
    pub debug_source_file: Option<String>,
    /// Optional target CPU / microarchitecture (`baseline`, `x86-64-v3`, `native`).
    pub target_cpu: Option<String>,
    /// Emit Position-Independent Code (`-fPIC` on ELF/Mach-O) for shared/static libraries.
    pub pic: bool,
}

impl CodegenConfig {
    pub fn dev() -> Self {
        Self {
            stack_usage: false,
            pgo: None,
            no_loop_scans: false,
            schedule: None,
            tier: CodegenTier::Tier1Dev,
            opt_level: 0,
            split_dwarf: cfg!(target_os = "linux"),
            emit_debug_lines: true,
            debug_source_file: None,
            target_cpu: None,
            pic: false,
        }
    }

    pub fn dev_debug(source_file: impl Into<String>) -> Self {
        Self {
            stack_usage: false,
            pgo: None,
            no_loop_scans: false,
            schedule: None,
            tier: CodegenTier::Tier1Dev,
            opt_level: 0,
            split_dwarf: cfg!(target_os = "linux"),
            emit_debug_lines: true,
            debug_source_file: Some(source_file.into()),
            target_cpu: None,
            pic: false,
        }
    }

    pub fn release() -> Self {
        Self {
            stack_usage: false,
            pgo: None,
            no_loop_scans: false,
            schedule: None,
            tier: CodegenTier::Tier2Release,
            opt_level: 3,
            split_dwarf: false,
            emit_debug_lines: false,
            debug_source_file: None,
            target_cpu: None,
            pic: false,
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

/// Locate `clang-22` or `clang` on `$PATH` or standard Windows LLVM install path.
pub fn detect_clang() -> Option<PathBuf> {
    for candidate in ["clang-22", "clang"] {
        if let Ok(out) = Command::new(candidate).arg("--version").output()
            && out.status.success()
        {
            return Some(PathBuf::from(candidate));
        }
    }
    let win_default = PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe");
    if win_default.exists() {
        return Some(win_default);
    }
    None
}

fn fnv1a_update(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Compute a deterministic content hash key for `runtime/*.c` + `runtime/*.h` + clang version + tier.
pub fn runtime_cache_key(runtime_c_path: &Path, tier: CodegenTier) -> Result<String, String> {
    runtime_cache_key_for_cpu(runtime_c_path, tier, None)
}

/// Compute a deterministic content hash key including target CPU (`baseline`, `x86-64-v3`, `native`).
pub fn runtime_cache_key_for_cpu(
    runtime_c_path: &Path,
    tier: CodegenTier,
    target_cpu: Option<&str>,
) -> Result<String, String> {
    let clang = detect_clang().ok_or_else(|| "clang not found on host".to_owned())?;
    let opt = match tier {
        CodegenTier::Tier1Dev => "O0",
        CodegenTier::Tier2Release => "O3",
    };
    let cpu_tag = target_cpu.unwrap_or("baseline");
    let ver_line = Command::new(&clang)
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().map(str::to_owned))
        .unwrap_or_else(|| "unknown-clang".to_owned());

    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    for meta in [std::env::consts::OS, std::env::consts::ARCH, opt, cpu_tag, &ver_line] {
        h1 = fnv1a_update(h1, meta.as_bytes());
        h2 = fnv1a_update(h2, meta.as_bytes());
        h1 = fnv1a_update(h1, b"\0");
        h2 = fnv1a_update(h2, b"\xff");
    }

    // Hash all `.c` and `.h` files in the runtime directory sorted by filename so any header/source edit invalidates cache.
    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(dir) = runtime_c_path.parent()
        && let Ok(rd) = fs::read_dir(dir)
    {
        for entry in rd.flatten() {
            let p = entry.path();
            if let Some(ext) = p.extension().and_then(|e| e.to_str())
                && (ext == "c" || ext == "h")
            {
                files.push(p);
            }
        }
    }
    if files.is_empty() {
        files.push(runtime_c_path.to_path_buf());
    }
    files.sort();
    for p in files {
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            h1 = fnv1a_update(h1, name.as_bytes());
            h2 = fnv1a_update(h2, name.as_bytes());
        }
        let bytes = fs::read(&p).map_err(|e| format!("failed to read {}: {e}", p.display()))?;
        h1 = fnv1a_update(h1, &bytes);
        h2 = fnv1a_update(h2, &bytes);
    }
    let clean_cpu = cpu_tag.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    Ok(format!("{opt}_{clean_cpu}_{h1:016x}{h2:016x}"))
}

/// Compile `runtime/arvel_rt.c` into a content-addressed cached native object file (`libarvel_rt_<key>.o`/`.obj`).
pub fn compile_runtime_obj(runtime_c_path: &Path, out_obj: &Path, tier: CodegenTier) -> Result<PathBuf, String> {
    compile_runtime_obj_for_cpu(runtime_c_path, out_obj, tier, None)
}

/// Compile `runtime/arvel_rt.c` with explicit optional `--target-cpu` ISA isolation.
pub fn compile_runtime_obj_for_cpu(
    runtime_c_path: &Path,
    out_obj: &Path,
    tier: CodegenTier,
    target_cpu: Option<&str>,
) -> Result<PathBuf, String> {
    let clang = detect_clang().ok_or_else(|| "clang not found on host".to_owned())?;
    if let Some(parent) = out_obj.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let opt = match tier {
        CodegenTier::Tier1Dev => "-O0",
        CodegenTier::Tier2Release => "-O3",
    };
    let march_flag = target_cpu.filter(|c| !c.is_empty() && *c != "baseline").map(|c| format!("-march={c}"));

    let disable_cache = std::env::var_os("ARVEL_RT_NO_CACHE")
        .map(|v| v == "1" || v == "true")
        .unwrap_or(false);

    if !disable_cache
        && let Ok(key) = runtime_cache_key_for_cpu(runtime_c_path, tier, target_cpu)
    {
        let cache_dir = match std::env::var_os("ARVEL_RT_CACHE_DIR") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => std::env::temp_dir().join("arvel_rt_cache"),
        };
        let ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
        let cached_obj = cache_dir.join(format!("libarvel_rt_{key}.{ext}"));
        if cached_obj.exists() {
            if out_obj != cached_obj {
                fs::copy(&cached_obj, out_obj)
                    .map_err(|e| format!("copy cached runtime obj failed: {e}"))?;
            }
            return Ok(out_obj.to_path_buf());
        }
        if fs::create_dir_all(&cache_dir).is_ok() {
            let tmp_obj = cache_dir.join(format!(
                "libarvel_rt_{key}.tmp.{}.{ext}",
                std::process::id()
            ));
            let mut cmd = Command::new(&clang);
            cmd.args(["-std=c11", opt]);
            if !cfg!(target_os = "windows") {
                cmd.arg("-fPIC");
            }
            if let Some(ref mf) = march_flag {
                cmd.arg(mf);
            }
            let out = cmd
                .arg("-c")
                .arg(runtime_c_path)
                .arg("-o")
                .arg(&tmp_obj)
                .output()
                .map_err(|e| format!("failed to spawn clang for runtime: {e}"))?;
            if !out.status.success() {
                let _ = fs::remove_file(&tmp_obj);
                return Err(format!(
                    "clang runtime build failed:\n{}",
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            // Atomic publish into cache (ignore AlreadyExists race from parallel builders).
            if fs::rename(&tmp_obj, &cached_obj).is_err() {
                if !cached_obj.exists() {
                    let _ = fs::copy(&tmp_obj, &cached_obj);
                }
                let _ = fs::remove_file(&tmp_obj);
            }
            if out_obj != cached_obj {
                fs::copy(&cached_obj, out_obj)
                    .map_err(|e| format!("copy cached runtime obj failed: {e}"))?;
            }
            return Ok(out_obj.to_path_buf());
        }
    }

    let mut cmd = Command::new(&clang);
    cmd.args(["-std=c11", opt]);
    if !cfg!(target_os = "windows") {
        cmd.arg("-fPIC");
    }
    if let Some(ref mf) = march_flag {
        cmd.arg(mf);
    }
    let out = cmd
        .arg("-c")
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
    let ir_text = emit_with_loop_scans(
        module,
        cfg.debug_source_file.as_deref(),
        cfg.target_cpu.as_deref().unwrap_or("baseline"),
        !cfg.no_loop_scans,
    )?;
    let ll_path = out_dir.join(format!("{}.ll", module.name));
    let ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let obj_path = out_dir.join(format!("{}.{ext}", module.name));
    fs::write(&ll_path, &ir_text).map_err(|e| format!("write .ll failed: {e}"))?;

    let clang = detect_clang().ok_or_else(|| "clang not found on host".to_owned())?;
    let t0 = Instant::now();
    let mut cmd = Command::new(&clang);
    cmd.args(["-x", "ir", "-c"]);
    if let Some(direction) = cfg.schedule {
        cmd.arg("-mllvm").arg(match direction {
            MachineSchedule::TopDown => "-misched-topdown",
            MachineSchedule::BottomUp => "-misched-bottomup",
        });
    }
    if cfg.stack_usage {
        let records = obj_path.with_extension("opt.yaml");
        for file in [obj_path.with_extension("su"), records.clone()] {
            if let Err(err) = fs::remove_file(file)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!("cannot clear previous resource measurements: {err}"));
            }
        }
        let mut record_arg = std::ffi::OsString::from("-foptimization-record-file=");
        record_arg.push(records);
        cmd.args(["-fstack-usage", "-fsave-optimization-record",
            "-foptimization-record-passes=regalloc|loop-vectorize|slp-vectorizer"]).arg(record_arg);
    }
    match &cfg.pgo {
        Some(Pgo::Generate) => {
            cmd.arg("-fprofile-generate");
        }
        Some(Pgo::Use(path)) => {
            let mut arg = std::ffi::OsString::from("-fprofile-use=");
            arg.push(path);
            // IR-level PGO reports missing functions and CFG drift through
            // LLVM's backend diagnostics, independently of frontend PGO.
            cmd.arg(arg)
                .args(["-mllvm", "-pgo-warn-missing-function"])
                .args(["-mllvm", "-no-pgo-warn-mismatch=false"])
                .arg("-Werror=backend-plugin")
                .arg("-Werror=profile-instr-out-of-date")
                .arg("-Werror=profile-instr-unprofiled");
        }
        None => {}
    }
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
    if cfg.pic && !cfg!(target_os = "windows") {
        cmd.arg("-fPIC");
    }
    if let Some(ref cpu) = cfg.target_cpu
        && !cpu.is_empty()
        && cpu != "baseline"
    {
        cmd.arg(format!("-march={cpu}"));
    }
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
