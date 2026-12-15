//! Unified ARVEL CLI (V0 M1–M4: `parse`, `check`, `build`, `run`, `test`).

mod pipeline;

use arvel_base::FileId;
use arvel_llvm_bridge::CodegenTier;
use arvel_query::Durability;
use arvel_sema::{SourceInput, Workspace};
use arvel_syntax::FileKind;
use arvel_zir::lower_files_parallel;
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

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        eprintln!("Usage:");
        eprintln!("  arvel parse <dir-or-file> [--timings] [--threads N]");
        eprintln!("  arvel check <dir-or-file> [--timings] [--incremental-stats] [--bench-edit] [--threads N]");
        eprintln!("  arvel build <dir-or-file> [--release] [--tier1|--tier2] [--timings] [--incremental-stats] [--bench-edit] [--out <exe>] [--threads N]");
        eprintln!("  arvel run   <dir-or-file> [--release] [--tier1|--tier2] [--timings]");
        eprintln!("  arvel test  <dir-or-file> [--release]");
        return ExitCode::SUCCESS;
    }

    let cmd = args[0].as_str();
    let mut target: Option<PathBuf> = None;
    let mut out_exe: Option<PathBuf> = None;
    let mut timings = false;
    let mut inc_stats = false;
    let mut bench_edit = false;
    let mut release = false;
    let mut debug_info = false;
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
            "--release" => release = true,
            "-g" | "--debug-info" => debug_info = true,
            "--error-format=json" => error_format = arvel_diag::ErrorFormat::Json,
            "--error-format=human" => error_format = arvel_diag::ErrorFormat::Human,
            "--color=always" => color_mode = arvel_diag::ColorMode::Always,
            "--color=never" => color_mode = arvel_diag::ColorMode::Never,
            "--color=auto" => color_mode = arvel_diag::ColorMode::Auto,
            "--tier1" => tier_override = Some(CodegenTier::Tier1Dev),
            "--tier2" => tier_override = Some(CodegenTier::Tier2Release),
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

    if let Some(n) = threads {
        let _ = rayon::ThreadPoolBuilder::new().num_threads(n).build_global();
    }

    let Some(root) = target else {
        eprintln!("error: missing target directory or file");
        return ExitCode::FAILURE;
    };

    let mut paths = Vec::new();
    collect_arvel_files(&root, &mut paths);
    if paths.is_empty() {
        eprintln!("error: no .arvel.api or .arvel.impl files found under {}", root.display());
        return ExitCode::FAILURE;
    }

    let t_read = Instant::now();
    let mut loaded: Vec<(FileId, PathBuf, String, FileKind, String)> = Vec::with_capacity(paths.len());
    let mut total_lines = 0usize;
    for (idx, p) in paths.into_iter().enumerate() {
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
        let pkg = infer_package_name(&root, &p);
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
            let opts = BuildOptions {
                tier,
                release,
                debug_info,
                timings,
                inc_stats,
                bench_edit,
                out_exe,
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
