//! Unified ARVEL CLI (`parse`, `check`, `build`, `run`, `test`, `new`, `init`, `fmt`, `doc`, `daemon`).

mod c_header;
mod contracts;
mod daemon;
mod pipeline;

use arvel_base::FileId;
use arvel_link::LinkKind;
use arvel_llvm_bridge::{CodegenTier, Pgo};
use arvel_query::Durability;
use arvel_sema::{SourceInput, Workspace};
use arvel_syntax::FileKind;
use arvel_zir::lower_files_parallel;
use arvel_llvm_bridge::llvm_ir::BareTarget;
use pipeline::{BuildOptions, run_build_pipeline};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

fn find_std_dir() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("ARVEL_STD_DIR") {
        let p = PathBuf::from(env_dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    for cand in [PathBuf::from("std"), PathBuf::from("../std"), PathBuf::from("../../std")] {
        if cand.join("vec").join("vec.arvel.api").exists() {
            return Some(cand);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for up in [
            dir,
            dir.parent().unwrap_or(dir),
            dir.parent().and_then(|p| p.parent()).unwrap_or(dir),
        ] {
            let cand = up.join("std");
            if cand.join("vec").join("vec.arvel.api").exists() {
                return Some(cand);
            }
        }
    }
    None
}

/// Automatically resolve `import std::<mod>::...;` transitively while preserving `.arvel.api`/`.arvel.impl` separation.
fn auto_resolve_std_modules(
    loaded: &mut Vec<(FileId, PathBuf, String, FileKind, String)>,
    total_lines: &mut usize,
) {
    let Some(std_root) = find_std_dir() else {
        return;
    };
    let mut resolved = std::collections::HashSet::new();
    let mut scan_idx = 0usize;
    while scan_idx < loaded.len() {
        let txt = loaded[scan_idx].4.clone();
        scan_idx += 1;
        for line in txt.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("import std::") {
                let mod_name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if mod_name.is_empty() || !resolved.insert(mod_name.clone()) {
                    continue;
                }
                let mod_dir = std_root.join(&mod_name);
                for (ext, kind) in [
                    (format!("{mod_name}.arvel.api"), FileKind::Api),
                    (format!("{mod_name}.arvel.impl"), FileKind::Impl),
                ] {
                    let fpath = mod_dir.join(ext);
                    if let Ok(src) = fs::read_to_string(&fpath) {
                        *total_lines += src.lines().count();
                        let fid = FileId::new(loaded.len() as u32);
                        loaded.push((fid, fpath, format!("std::{mod_name}"), kind, src));
                    }
                }
            }
        }
    }
}

fn collect_arvel_files(root: &Path, out: &mut Vec<PathBuf>) {
    if root.is_file() {
        out.push(root.to_path_buf());
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            collect_arvel_files(&p, out);
        } else if let Some(name) = p.file_name().and_then(|s| s.to_str())
            && (name.ends_with(".arvel.api") || name.ends_with(".arvel.impl"))
        {
            out.push(p);
        }
    }
}

fn infer_package_name(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .ok()
        .and_then(|rel| rel.components().next())
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("app")
        .to_owned()
}

fn print_usage() {
    eprintln!("arvel {}", env!("CARGO_PKG_VERSION"));
    eprintln!("Usage:");
    eprintln!("  arvel --version");
    eprintln!("  arvel new    <name> [--lib]");
    eprintln!("  arvel init   [--lib]");
    eprintln!("  arvel fmt    [dir-or-file] [--check]");
    eprintln!("  arvel doc    [dir-or-file] [--out <dir>]");
    eprintln!("  arvel daemon <start|stop|status> [dir]");
    eprintln!("  arvel parse  [dir-or-file] [--timings] [--threads N]");
    eprintln!("  arvel check  [dir-or-file] [--daemon] [--locked] [--timings] [--incremental-stats] [--bench-edit] [--threads N]");
    eprintln!("  arvel build <dir> --release --freestanding=<riscv64|aarch64|thumbv7m> --out <file.o>");
    eprintln!("  arvel build  [dir-or-file] [--release] [--lib [--no-alloc] [--no-block] [--effect-root <export>...]] [--resource-report <dir>] [--explain-scans] [--no-loop-scans] [--machine-schedule=top-down|bottom-up] [--crate-type=cdylib|staticlib] [--emit-c-header <path.h>] [--emit-llvm-dir <dir>] [--locked] [--tier1|--tier2] [-g] [--timings] [--out <exe>] [--threads N]");
    eprintln!("  arvel run    [dir-or-file] [--release] [--locked] [--tier1|--tier2] [--timings]");
    eprintln!("  Linux release builds: --profile-generate or --profile-use <merged.profdata>");
    eprintln!("  arvel test   [dir-or-file] [--release] [--locked]");
}

fn resolve_target_root(target: Option<PathBuf>) -> Result<(PathBuf, Option<PathBuf>), String> {
    if let Some(p) = target {
        if p.is_dir() && p.join("arvel.toml").is_file() {
            return Ok((p.clone(), Some(p.join("arvel.toml"))));
        }
        return Ok((p, None));
    }
    let cwd = env::current_dir().map_err(|e| format!("failed to get cwd: {e}"))?;
    if let Some(manifest) = arvel_pkg::discover_manifest(&cwd) {
        let root = manifest.parent().unwrap_or(&cwd).to_path_buf();
        return Ok((root, Some(manifest)));
    }
    Err("missing target directory or file (and no arvel.toml found in current or parent directories)".to_owned())
}

fn main() -> ExitCode {
    std::thread::Builder::new()
        .name("arvel-main".to_owned())
        .stack_size(16 * 1024 * 1024)
        .spawn(run_cli)
        .expect("failed to spawn arvel-main thread")
        .join()
        .unwrap_or(ExitCode::FAILURE)
}

fn run_cli() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_usage();
        return ExitCode::SUCCESS;
    }
    if args[0] == "--version" || args[0] == "-V" || args[0] == "version" {
        println!("arvel {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    let cmd = args[0].as_str();

    // Handle `arvel new <name> [--lib]`
    if cmd == "new" {
        let mut name: Option<String> = None;
        let mut is_lib = false;
        for a in args.iter().skip(1) {
            match a.as_str() {
                "--lib" => is_lib = true,
                other if !other.starts_with('-') => name = Some(other.to_owned()),
                other => {
                    eprintln!("unknown flag for new: {other}");
                    return ExitCode::FAILURE;
                }
            }
        }
        let Some(pkg_name) = name else {
            eprintln!("error: usage: arvel new <name> [--lib]");
            return ExitCode::FAILURE;
        };
        let parent = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        match arvel_pkg::scaffold_new(&parent, &pkg_name, is_lib) {
            Ok(created) => {
                println!(
                    "Created {} package `{}` at {}",
                    if is_lib { "library" } else { "binary" },
                    pkg_name,
                    created.display()
                );
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    // Handle `arvel init [--lib]`
    if cmd == "init" {
        let mut is_lib = false;
        let mut dir: Option<PathBuf> = None;
        for a in args.iter().skip(1) {
            match a.as_str() {
                "--lib" => is_lib = true,
                other if !other.starts_with('-') => dir = Some(PathBuf::from(other)),
                other => {
                    eprintln!("unknown flag for init: {other}");
                    return ExitCode::FAILURE;
                }
            }
        }
        let target_dir = dir.unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let pkg_name = target_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("app")
            .to_owned();
        match arvel_pkg::init_in_dir(&target_dir, &pkg_name, is_lib) {
            Ok(()) => {
                println!("Initialized ARVEL package in {}", target_dir.display());
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    // Handle `arvel daemon <start|stop|status|serve>`
    if cmd == "daemon" {
        let sub = args.get(1).map(|s| s.as_str()).unwrap_or("status");
        return daemon::run_daemon_cmd(sub);
    }

    let mut target: Option<PathBuf> = None;
    let mut out_exe: Option<PathBuf> = None;
    let mut target_cpu: Option<String> = None;
    let mut freestanding = None;
    let mut is_lib_build = false;
    let mut crate_type: Option<LinkKind> = None;
    let mut emit_c_header: Option<PathBuf> = None;
    let mut emit_llvm_dir: Option<PathBuf> = None;
    let mut timings = false;
    let mut inc_stats = false;
    let mut bench_edit = false;
    let mut pgo = None;
    let mut no_alloc = false;
    let mut no_block = false;
    let mut effect_roots = Vec::new();
    let mut resource_report = None;
    let mut explain_scans = false;
    let mut schedule = None;
    let mut no_loop_scans = false;
    let mut release = false;
    let mut debug_info = false;
    let mut check_only = false;
    let mut locked = false;
    let mut use_daemon = false;
    let mut error_format = arvel_diag::ErrorFormat::Human;
    let mut color_mode = arvel_diag::ColorMode::Auto;
    let mut tier_override: Option<CodegenTier> = None;
    let mut threads: Option<usize> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--timings" => timings = true,
            "--incremental-stats" => inc_stats = true,
            "--bench-edit" => bench_edit = true,
            "--freestanding=riscv64" | "--freestanding=aarch64" | "--freestanding=thumbv7m" => {
                if freestanding.is_some() {
                    eprintln!("choose only one freestanding target");
                    return ExitCode::FAILURE;
                }
                freestanding = Some(if args[i] == "--freestanding=riscv64" {
                    BareTarget::Riscv64
                } else if args[i] == "--freestanding=thumbv7m" {
                    BareTarget::Thumbv7m
                } else {
                    BareTarget::Aarch64
                });
            }
            "--no-alloc" => no_alloc = true,
            "--profile-generate" | "--profile-use" => {
                if pgo.is_some() {
                    eprintln!("choose only one of --profile-generate or --profile-use <file>");
                    return ExitCode::FAILURE;
                }
                pgo = Some(if args[i] == "--profile-generate" {
                    Pgo::Generate
                } else {
                    i += 1;
                    let Some(path) = args.get(i).map(PathBuf::from).filter(|p| p.is_file()) else {
                        eprintln!("--profile-use requires an existing merged .profdata file");
                        return ExitCode::FAILURE;
                    };
                    Pgo::Use(path)
                });
            }
            "--no-block" => no_block = true,
            "--resource-report" => {
                i += 1;
                let Some(dir) = args.get(i).filter(|s| !s.is_empty() && !s.starts_with('-')) else {
                    eprintln!("--resource-report needs an output directory");
                    return ExitCode::FAILURE;
                };
                if resource_report.replace(PathBuf::from(dir)).is_some() {
                    eprintln!("only one --resource-report directory is allowed");
                    return ExitCode::FAILURE;
                }
            }
            "--effect-root" => {
                i += 1;
                let Some(name) = args.get(i).filter(|s| !s.is_empty() && !s.starts_with('-')) else {
                    eprintln!("--effect-root needs an exported function name");
                    return ExitCode::FAILURE;
                };
                effect_roots.push(name.clone());
            }
            "--explain-scans" => explain_scans = true,
            "--machine-schedule=top-down" => schedule = Some(arvel_llvm_bridge::codegen::MachineSchedule::TopDown),
            "--machine-schedule=bottom-up" => schedule = Some(arvel_llvm_bridge::codegen::MachineSchedule::BottomUp),
            "--no-loop-scans" => no_loop_scans = true,
            "--emit-llvm-dir" => {
                i += 1;
                let Some(path) = args.get(i).filter(|s| !s.is_empty() && !s.starts_with('-')) else {
                    eprintln!("--emit-llvm-dir needs an output directory");
                    return ExitCode::FAILURE;
                };
                emit_llvm_dir = Some(PathBuf::from(path));
            }
            "--release" => release = true,
            "--check" => check_only = true,
            "--locked" => locked = true,
            "--daemon" => use_daemon = true,
            "-g" | "--debug-info" => debug_info = true,
            "--error-format=json" => error_format = arvel_diag::ErrorFormat::Json,
            "--error-format=human" => error_format = arvel_diag::ErrorFormat::Human,
            "--color=always" => color_mode = arvel_diag::ColorMode::Always,
            "--color=never" => color_mode = arvel_diag::ColorMode::Never,
            "--color=auto" => color_mode = arvel_diag::ColorMode::Auto,
            "--tier1" => tier_override = Some(CodegenTier::Tier1Dev),
            "--tier2" => tier_override = Some(CodegenTier::Tier2Release),
            "--lib" => is_lib_build = true,
            "--crate-type" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    match v.as_str() {
                        "cdylib" => {
                            is_lib_build = true;
                            crate_type = Some(LinkKind::SharedLib);
                        }
                        "staticlib" => {
                            is_lib_build = true;
                            crate_type = Some(LinkKind::StaticLib);
                        }
                        "bin" => {
                            is_lib_build = false;
                            crate_type = Some(LinkKind::Executable);
                        }
                        other => {
                            eprintln!("unknown --crate-type value: {other} (expected cdylib|staticlib|bin)");
                            return ExitCode::FAILURE;
                        }
                    }
                }
            }
            s if s.starts_with("--crate-type=") => {
                let v = s.trim_start_matches("--crate-type=");
                match v {
                    "cdylib" => {
                        is_lib_build = true;
                        crate_type = Some(LinkKind::SharedLib);
                    }
                    "staticlib" => {
                        is_lib_build = true;
                        crate_type = Some(LinkKind::StaticLib);
                    }
                    "bin" => {
                        is_lib_build = false;
                        crate_type = Some(LinkKind::Executable);
                    }
                    other => {
                        eprintln!("unknown --crate-type value: {other} (expected cdylib|staticlib|bin)");
                        return ExitCode::FAILURE;
                    }
                }
            }
            "--emit-c-header" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    emit_c_header = Some(PathBuf::from(v));
                }
            }
            s if s.starts_with("--emit-c-header=") => {
                emit_c_header = Some(PathBuf::from(s.trim_start_matches("--emit-c-header=")));
            }
            "--target-cpu" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    target_cpu = Some(v.clone());
                }
            }
            s if s.starts_with("--target-cpu=") => {
                target_cpu = Some(s.trim_start_matches("--target-cpu=").to_owned());
            }
            "--out" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    out_exe = Some(PathBuf::from(v));
                }
            }
            "--threads" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    threads = v.parse().ok();
                }
            }
            other if !other.starts_with('-') => target = Some(PathBuf::from(other)),
            other => {
                eprintln!("unknown flag: {other}");
                return ExitCode::FAILURE;
            }
        }
        i += 1;
    }

    if schedule.is_some() && (cmd != "build" || !release || debug_info || bench_edit
        || tier_override == Some(CodegenTier::Tier1Dev) || freestanding.is_some() || check_only)
    {
        eprintln!("--machine-schedule requires a native release build");
        return ExitCode::FAILURE;
    }
    if freestanding.is_some() {
        if cmd != "build" || !release || tier_override == Some(CodegenTier::Tier1Dev)
            || bench_edit || debug_info || target_cpu.is_some() || pgo.is_some()
            || resource_report.is_some() || crate_type.is_some() || out_exe.is_none()
            || emit_c_header.is_some() || explain_scans || check_only
        {
            eprintln!("--freestanding requires build --release --out <file.o> without host-only options");
            return ExitCode::FAILURE;
        }
        is_lib_build = true;
    }
    if pgo.is_some() && (!cfg!(target_os = "linux") || cmd != "build" || !release
        || debug_info || bench_edit || tier_override == Some(CodegenTier::Tier1Dev)
        || crate_type == Some(LinkKind::StaticLib))
    {
        eprintln!("PGO requires a Linux release executable or shared library build without debug or edit mode");
        return ExitCode::FAILURE;
    }
    if (emit_llvm_dir.is_some() || explain_scans || no_loop_scans) && (cmd != "build" || bench_edit) {
        eprintln!("--emit-llvm-dir, --explain-scans and --no-loop-scans require build without --bench-edit");
        return ExitCode::FAILURE;
    }
    if resource_report.is_some() && (cmd != "build" || bench_edit) {
        eprintln!("--resource-report requires build without --bench-edit");
        return ExitCode::FAILURE;
    }
    if !effect_roots.is_empty() && !(no_alloc || no_block) {
        eprintln!("--effect-root requires --no-alloc or --no-block");
        return ExitCode::FAILURE;
    }
    if (no_alloc || no_block) && (cmd != "build" || !is_lib_build || bench_edit) {
        eprintln!("--no-alloc and --no-block require build --lib without --bench-edit");
        return ExitCode::FAILURE;
    }
    if let Some(n) = threads {
        let _ = rayon::ThreadPoolBuilder::new().num_threads(n).build_global();
    }

    // Handle `arvel fmt [dir-or-file] [--check]`
    if cmd == "fmt" {
        let (root, _) = match resolve_target_root(target) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        };
        let mut files = Vec::new();
        collect_arvel_files(&root, &mut files);
        if files.is_empty() {
            eprintln!("error: no .arvel.api or .arvel.impl files found under {}", root.display());
            return ExitCode::FAILURE;
        }
        let mut unformatted = 0usize;
        let mut formatted_count = 0usize;
        for f in &files {
            let src = match fs::read_to_string(f) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error reading {}: {e}", f.display());
                    return ExitCode::FAILURE;
                }
            };
            if !arvel_fmt::is_formatted(&src) {
                let formatted = arvel_fmt::format_source(&src);
                if check_only {
                    unformatted += 1;
                    eprintln!(
                        "unformatted: {} ({})",
                        f.display(),
                        arvel_fmt::diff_summary(&f.to_string_lossy(), &src, &formatted)
                    );
                } else {
                    if let Err(e) = fs::write(f, &formatted) {
                        eprintln!("error writing {}: {e}", f.display());
                        return ExitCode::FAILURE;
                    }
                    formatted_count += 1;
                }
            }
        }
        if check_only {
            if unformatted > 0 {
                eprintln!("arvel fmt --check: {unformatted}/{} file(s) need formatting", files.len());
                return ExitCode::FAILURE;
            }
            println!("arvel fmt --check: all {} file(s) formatted cleanly", files.len());
            return ExitCode::SUCCESS;
        }
        println!("arvel fmt: formatted {formatted_count}/{} file(s)", files.len());
        return ExitCode::SUCCESS;
    }

    // Handle `arvel doc [dir-or-file] [--out <dir>]` (strictly `.arvel.api`-only per RL-1)
    if cmd == "doc" {
        let (root, _) = match resolve_target_root(target) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        };
        let out_dir = out_exe.unwrap_or_else(|| {
            if root.is_dir() {
                root.join("target").join("doc")
            } else {
                PathBuf::from("target").join("doc")
            }
        });
        match arvel_doc::generate_docs(&root, &out_dir) {
            Ok(report) => {
                println!(
                    "arvel doc: generated {} module(s), {} item(s) (impl_files_read={}) -> {}",
                    report.modules_documented,
                    report.items_documented,
                    report.files_read_impl,
                    report.out_dir.display()
                );
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    let (root, manifest_opt) = match resolve_target_root(target) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    // Fast path: `arvel check --daemon [dir]`
    if cmd == "check" && use_daemon {
        return daemon::check_via_daemon(&root);
    }

    // Pillar 4 (RL-1): Generate C99/C++20 `.h` strictly from `.arvel.api` files (`impl_files_read=0`)
    if cmd == "build"
        && let Some(ref hdr_path) = emit_c_header
    {
        match c_header::generate_c_header_from_api_only(&root, hdr_path) {
            Ok(rep) => {
                println!(
                    "arvel emit-c-header: generated {} (api_files_read={}, impl_files_read={}, structs={}, fns={})",
                    rep.out_path.display(),
                    rep.api_files_read,
                    rep.impl_files_read,
                    rep.structs_emitted,
                    rep.fns_emitted
                );
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    let mut paths_with_pkg: Vec<(PathBuf, String)> = Vec::new();
    if let Some(manifest_path) = manifest_opt {
        let ws = match arvel_pkg::resolve_workspace(&manifest_path) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("error resolving workspace: {e}");
                return ExitCode::FAILURE;
            }
        };
        if let Err(e) = arvel_pkg::sync_or_verify_lockfile(&ws, locked) {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
        for pkg in &ws.packages {
            for f in &pkg.source_files {
                paths_with_pkg.push((f.clone(), pkg.name.clone()));
            }
        }
    } else {
        let mut paths = Vec::new();
        collect_arvel_files(&root, &mut paths);
        for p in paths {
            let pkg = infer_package_name(&root, &p);
            paths_with_pkg.push((p, pkg));
        }
    }

    if paths_with_pkg.is_empty() {
        eprintln!("error: no .arvel.api or .arvel.impl files found under {}", root.display());
        return ExitCode::FAILURE;
    }

    let t_read = Instant::now();
    let mut loaded: Vec<(FileId, PathBuf, String, FileKind, String)> = Vec::with_capacity(paths_with_pkg.len());
    let mut total_lines = 0usize;
    for (idx, (p, pkg)) in paths_with_pkg.into_iter().enumerate() {
        let text = match fs::read_to_string(&p) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error reading {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        };
        total_lines += text.lines().count();
        let kind = if p.to_string_lossy().ends_with(".arvel.api") {
            FileKind::Api
        } else {
            FileKind::Impl
        };
        loaded.push((FileId::new(idx as u32), p, pkg, kind, text));
    }
    auto_resolve_std_modules(&mut loaded, &mut total_lines);
    let read_ms = t_read.elapsed().as_secs_f64() * 1000.0;

    match cmd {
        "parse" => {
            let files_for_zir: Vec<(FileId, String)> = loaded
                .iter()
                .map(|(fid, _, _, _, txt)| (*fid, txt.clone()))
                .collect();
            let t0 = Instant::now();
            let results = lower_files_parallel(&files_for_zir);
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let total_tokens: usize = results.iter().map(|(p, _)| p.ast.tokens.len()).sum();
            let total_nodes: usize = results.iter().map(|(p, _)| p.ast.node_count()).sum();
            let total_zir: usize = results.iter().map(|(_, z)| z.tags.len()).sum();
            let errors: usize = results
                .iter()
                .map(|(p, _)| p.diags.items().iter().filter(|d| d.is_error()).count())
                .sum();

            if timings {
                let loc_per_sec = if elapsed_ms > 0.0 {
                    (total_lines as f64) / (elapsed_ms / 1000.0)
                } else {
                    0.0
                };
                println!(
                    "arvel parse: files={} loc={} tokens={} ast_nodes={} zir_insts={} errors={} read_ms={:.2} parse_zir_ms={:.2} throughput={:.0} LOC/s",
                    loaded.len(),
                    total_lines,
                    total_tokens,
                    total_nodes,
                    total_zir,
                    errors,
                    read_ms,
                    elapsed_ms,
                    loc_per_sec
                );
            } else {
                println!(
                    "parsed {} files ({} LOC), {} errors",
                    loaded.len(),
                    total_lines,
                    errors
                );
            }
            if errors > 0 {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        "check" => {
            let mut ws = Workspace::new();
            let mut first_impl_fid: Option<(FileId, String)> = None;
            let mut diag_sm = arvel_diag::SourceMap::new();
            for (fid, p, pkg, kind, txt) in loaded {
                diag_sm.add_file(fid, p.to_string_lossy(), txt.clone());
                if kind == FileKind::Impl && first_impl_fid.is_none() {
                    first_impl_fid = Some((fid, txt.clone()));
                }
                let dur = if kind == FileKind::Api {
                    Durability::Medium
                } else {
                    Durability::Low
                };
                ws.set_file(SourceInput {
                    file: fid,
                    package: pkg,
                    path: p.to_string_lossy().into_owned(),
                    kind,
                    durability: dur,
                    text: txt,
                });
            }

            let t0 = Instant::now();
            let report = ws.check();
            let clean_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let err_count = report.diags.items().iter().filter(|d| d.is_error()).count();

            if timings || inc_stats {
                println!(
                    "arvel check (clean): files={} loc={} bodies_checked={} errors={} read_ms={:.2} check_ms={:.2}",
                    report.total_files,
                    total_lines,
                    report.total_bodies_checked,
                    err_count,
                    read_ms,
                    clean_ms
                );
            }
            if inc_stats {
                let s = &report.stats;
                println!(
                    "  units(clean): ParseZir={} Layout={} Type={} Value={} ModuleApiHash={} SpecBodyHash={} Body={} Backdated={} CacheHits={}",
                    s.parse_zir,
                    s.layout,
                    s.ty,
                    s.value,
                    s.module_api_hash,
                    s.spec_body_hash,
                    s.body,
                    s.backdated,
                    s.cache_hits
                );
            }

            // Optional in-process 1-line `.arvel.impl` Body edit incremental benchmark!
            if bench_edit
                && let Some((fid, orig_txt)) = first_impl_fid
            {
                let edited = orig_txt.replacen(" + 1", " + 2", 1);
                let mutated = if edited == orig_txt {
                    format!("{orig_txt}\n// edit\n")
                } else {
                    edited
                };
                let t_inc = Instant::now();
                ws.update_file_text(fid, mutated);
                let inc_report = ws.check();
                let inc_ms = t_inc.elapsed().as_secs_f64() * 1000.0;
                let s = &inc_report.stats;
                println!(
                    "arvel check (1-line .arvel.impl Body edit): check_ms={:.2} bodies_rechecked={} Layout={} Type={} Value={} ModuleApiHash={} Body={} Backdated={} CacheHits={}",
                    inc_ms,
                    inc_report.total_bodies_checked,
                    s.layout,
                    s.ty,
                    s.value,
                    s.module_api_hash,
                    s.body,
                    s.backdated,
                    s.cache_hits
                );
            }

            if err_count > 0 {
                for d in report.diags.items().iter().take(20) {
                    let rd = arvel_diag::RichDiagnostic::from_diag(d.clone());
                    eprintln!("{}", arvel_diag::render(&rd, &diag_sm, error_format, color_mode));
                }
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        "build" | "run" | "test" => {
            let tier = tier_override.unwrap_or(if release && !debug_info {
                CodegenTier::Tier2Release
            } else {
                CodegenTier::Tier1Dev
            });
            let lib_kind = if is_lib_build {
                Some(crate_type.unwrap_or(LinkKind::SharedLib))
            } else {
                None
            };
            let opts = BuildOptions {
                freestanding,
                pgo,
                tier,
                release,
                debug_info,
                timings,
                inc_stats,
                bench_edit,
                no_alloc,
                no_block,
                effect_roots,
                resource_report,
                explain_scans,
                no_loop_scans,
                schedule,
                emit_llvm_dir,
                out_exe,
                target_cpu,
                lib_kind,
            };
            match run_build_pipeline(loaded, total_lines, read_ms, &opts) {
                Ok(summary) => {
                    if cmd == "run" || cmd == "test" {
                        let status = Command::new(&summary.exe_path).status();
                        match status {
                            Ok(st) if st.success() => ExitCode::SUCCESS,
                            Ok(st) => ExitCode::from(st.code().unwrap_or(1) as u8),
                            Err(e) => {
                                eprintln!("failed to run {}: {e}", summary.exe_path.display());
                                ExitCode::FAILURE
                            }
                        }
                    } else {
                        ExitCode::SUCCESS
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            eprintln!("unknown subcommand: {other}");
            ExitCode::FAILURE
        }
    }
}
