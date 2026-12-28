//! Parallel System Linker Drivers (`INV-12`, Spec 04 Section 4).
//!
//! Zero custom `MappedFile`/DWARF5 linker in V0 (`P-14`).
//! Dispatches to `mold` (Linux), `lld-link` (Windows), `ld-prime` (macOS), with a clean
//! `WildDriver` seam ready for V1 incremental linking.

use arvel_llvm_bridge::detect_clang;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LinkProfile {
    Instrumented,
    /// Dev profile: Split DWARF (`-gsplit-dwarf` on ELF) + component dynamic linking support.
    Dev,
    /// Release profile: static/ThinLTO optimized executable.
    Release,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum LinkKind {
    #[default]
    Executable,
    SharedLib,
    StaticLib,
}

#[derive(Clone, Debug)]
pub struct LinkRequest {
    pub objects: Vec<PathBuf>,
    pub output_exe: PathBuf,
    pub profile: LinkProfile,
    pub split_dwarf: bool,
    pub dynamic_components: Vec<PathBuf>,
    pub kind: LinkKind,
    pub exported_symbols: Vec<String>,
}

fn detect_archiver() -> Option<PathBuf> {
    for cand in ["llvm-ar", "ar"] {
        if let Ok(out) = Command::new(cand).arg("--version").output()
            && out.status.success()
        {
            return Some(PathBuf::from(cand));
        }
    }
    let win_default = PathBuf::from(r"C:\Program Files\LLVM\bin\llvm-ar.exe");
    if win_default.exists() {
        return Some(win_default);
    }
    None
}

fn archive_static_lib(req: &LinkRequest) -> Result<LinkReport, String> {
    let ar = detect_archiver().ok_or_else(|| "llvm-ar / ar not found for staticlib".to_owned())?;
    if let Some(parent) = req.output_exe.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let _ = std::fs::remove_file(&req.output_exe);
    let t0 = Instant::now();
    let mut cmd = Command::new(&ar);
    cmd.arg("rcs").arg(&req.output_exe);
    for obj in &req.objects {
        cmd.arg(obj);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("failed to spawn archiver {}: {e}", ar.display()))?;
    let link_ms = t0.elapsed().as_secs_f64() * 1000.0;
    if !out.status.success() {
        return Err(format!(
            "staticlib archive failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let exe_bytes = std::fs::metadata(&req.output_exe).map(|m| m.len()).unwrap_or(0);
    Ok(LinkReport {
        driver_name: "llvm-ar",
        output_exe: req.output_exe.clone(),
        link_ms,
        exe_bytes,
    })
}

#[derive(Clone, Debug)]
pub struct LinkReport {
    pub driver_name: &'static str,
    pub output_exe: PathBuf,
    pub link_ms: f64,
    pub exe_bytes: u64,
}

pub trait LinkerDriver {
    fn name(&self) -> &'static str;
    fn link(&self, req: &LinkRequest) -> Result<LinkReport, String>;
}

/// Linux parallel linker (`mold` + Split DWARF).
pub struct MoldDriver;

impl LinkerDriver for MoldDriver {
    fn name(&self) -> &'static str {
        "mold"
    }

    fn link(&self, req: &LinkRequest) -> Result<LinkReport, String> {
        if req.kind == LinkKind::StaticLib {
            return archive_static_lib(req);
        }
        let clang = detect_clang().ok_or_else(|| "clang driver not found for mold".to_owned())?;
        if let Some(parent) = req.output_exe.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
        }
        let t0 = Instant::now();
        let mut cmd = Command::new(clang);
        cmd.arg("-fuse-ld=mold");
        if req.profile == LinkProfile::Instrumented {
            cmd.arg("-fprofile-generate");
            if let Some(dir) = std::env::var_os("ARVEL_CLANG_RESOURCE_DIR") {
                cmd.arg("-resource-dir").arg(dir);
            }
        }
        if req.kind == LinkKind::SharedLib {
            cmd.arg("-shared");
        } else if req.split_dwarf {
            cmd.arg("-Wl,--gdb-index");
        }
        for obj in &req.objects {
            cmd.arg(obj);
        }
        for dyn_lib in &req.dynamic_components {
            cmd.arg(dyn_lib);
        }
        cmd.arg("-lm");
        cmd.arg("-pthread");
        cmd.arg("-o").arg(&req.output_exe);
        let out = cmd
            .output()
            .map_err(|e| format!("failed to spawn mold via clang: {e}"))?;
        let link_ms = t0.elapsed().as_secs_f64() * 1000.0;
        if !out.status.success() {
            return Err(format!(
                "mold link failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let exe_bytes = std::fs::metadata(&req.output_exe).map(|m| m.len()).unwrap_or(0);
        Ok(LinkReport {
            driver_name: self.name(),
            output_exe: req.output_exe.clone(),
            link_ms,
            exe_bytes,
        })
    }
}

/// Windows parallel linker (`lld-link` via `clang -fuse-ld=lld` for automatic MSVC/UCRT SDK discovery).
pub struct LldLinkDriver;

impl LinkerDriver for LldLinkDriver {
    fn name(&self) -> &'static str {
        "lld-link"
    }

    fn link(&self, req: &LinkRequest) -> Result<LinkReport, String> {
        if req.kind == LinkKind::StaticLib {
            return archive_static_lib(req);
        }
        let clang = detect_clang().ok_or_else(|| "clang driver not found for lld-link".to_owned())?;
        if let Some(parent) = req.output_exe.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
        }
        let t0 = Instant::now();
        let mut cmd = Command::new(clang);
        cmd.arg("-fuse-ld=lld");
        if req.kind == LinkKind::SharedLib {
            cmd.arg("-shared");
            for sym in &req.exported_symbols {
                cmd.arg(format!("-Wl,/EXPORT:{sym}"));
            }
        } else if req.profile == LinkProfile::Dev {
            cmd.arg("-Wl,/DEBUG:NONE");
        }
        for obj in &req.objects {
            cmd.arg(obj);
        }
        for dyn_lib in &req.dynamic_components {
            cmd.arg(dyn_lib);
        }
        cmd.arg("-lws2_32");
        cmd.arg("-o").arg(&req.output_exe);
        let out = cmd
            .output()
            .map_err(|e| format!("failed to spawn lld-link via clang: {e}"))?;
        let link_ms = t0.elapsed().as_secs_f64() * 1000.0;
        if !out.status.success() {
            return Err(format!(
                "lld-link failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let exe_bytes = std::fs::metadata(&req.output_exe).map(|m| m.len()).unwrap_or(0);
        Ok(LinkReport {
            driver_name: self.name(),
            output_exe: req.output_exe.clone(),
            link_ms,
            exe_bytes,
        })
    }
}

/// macOS parallel linker (`ld-prime`).
pub struct LdPrimeDriver;

impl LinkerDriver for LdPrimeDriver {
    fn name(&self) -> &'static str {
        "ld-prime"
    }

    fn link(&self, req: &LinkRequest) -> Result<LinkReport, String> {
        if req.kind == LinkKind::StaticLib {
            return archive_static_lib(req);
        }
        let clang = detect_clang().ok_or_else(|| "clang driver not found for ld-prime".to_owned())?;
        if let Some(parent) = req.output_exe.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
        }
        let t0 = Instant::now();
        let mut cmd = Command::new(clang);
        cmd.arg("-Wl,-ld_new");
        if req.kind == LinkKind::SharedLib {
            cmd.arg("-dynamiclib");
        }
        for obj in &req.objects {
            cmd.arg(obj);
        }
        cmd.arg("-lm");
        cmd.arg("-pthread");
        cmd.arg("-o").arg(&req.output_exe);
        let out = cmd
            .output()
            .map_err(|e| format!("failed to spawn ld-prime: {e}"))?;
        let link_ms = t0.elapsed().as_secs_f64() * 1000.0;
        if !out.status.success() {
            return Err(format!(
                "ld-prime link failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let exe_bytes = std::fs::metadata(&req.output_exe).map(|m| m.len()).unwrap_or(0);
        Ok(LinkReport {
            driver_name: self.name(),
            output_exe: req.output_exe.clone(),
            link_ms,
            exe_bytes,
        })
    }
}

/// V1 incremental linker seam (`wild` — tracked for V1 per `INV-12`).
pub struct WildDriver;

impl LinkerDriver for WildDriver {
    fn name(&self) -> &'static str {
        "wild"
    }

    fn link(&self, _req: &LinkRequest) -> Result<LinkReport, String> {
        Err("wild incremental linker is tracked for V1 (use MoldDriver/LldLinkDriver/LdPrimeDriver in V0)".into())
    }
}

/// Select the default platform linker driver (`mold` on Linux, `lld-link` on Windows, `ld-prime` on macOS).
pub fn host_linker() -> Box<dyn LinkerDriver> {
    #[cfg(target_os = "windows")]
    {
        Box::new(LldLinkDriver)
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(MoldDriver)
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(LdPrimeDriver)
    }
}

/// Measure `.text` section size of an executable or object file using `llvm-objdump` if available.
pub fn measure_text_section_bytes(binary: &Path) -> Option<u64> {
    let objdump = if Path::new(r"C:\Program Files\LLVM\bin\llvm-objdump.exe").exists() {
        PathBuf::from(r"C:\Program Files\LLVM\bin\llvm-objdump.exe")
    } else {
        PathBuf::from("llvm-objdump")
    };
    let out = Command::new(objdump).arg("-h").arg(binary).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 3 && (cols[1] == ".text" || cols[1] == "__text") {
            return u64::from_str_radix(cols[2], 16).ok();
        }
    }
    None
}
