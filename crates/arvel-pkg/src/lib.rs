//! ARVEL Package & Workspace Manager (`arvel.toml` / `arvel.lock` + `arvel new` / `arvel init`).
//!
//! Strictly preserves `.arvel.api` / `.arvel.impl` package firewalls (`RL-1`) and produces
//! deterministic, BLAKE3-verified `arvel.lock` lockfiles.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageMeta {
    pub name: String,
    pub version: String,
    pub edition: String,
}

impl Default for PackageMeta {
    fn default() -> Self {
        Self {
            name: "app".into(),
            version: "0.1.0".into(),
            edition: "2026".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepSpec {
    pub name: String,
    pub path: PathBuf,
    pub expected_blake3: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ProfileConfig {
    pub opt_level: u8,
    pub debug: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Manifest {
    pub package: Option<PackageMeta>,
    pub workspace_members: Vec<String>,
    pub dependencies: BTreeMap<String, DepSpec>,
    pub profile_dev: ProfileConfig,
    pub profile_release: ProfileConfig,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockPackage {
    pub name: String,
    pub version: String,
    pub rel_path: String,
    pub blake3: String,
    pub file_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lockfile {
    pub version: u32,
    pub packages: Vec<LockPackage>,
}

#[derive(Clone, Debug)]
pub struct ResolvedPackage {
    pub name: String,
    pub version: String,
    pub root_dir: PathBuf,
    pub source_files: Vec<PathBuf>,
    pub blake3: String,
}

#[derive(Clone, Debug)]
pub struct ResolvedWorkspace {
    pub root_dir: PathBuf,
    pub manifest: Manifest,
    pub packages: Vec<ResolvedPackage>,
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\''))) {
        t[1..t.len() - 1].to_owned()
    } else {
        t.to_owned()
    }
}

/// Parse an `arvel.toml` manifest string without heavy external dependencies.
pub fn parse_manifest(src: &str) -> Result<Manifest, String> {
    let mut m = Manifest {
        profile_dev: ProfileConfig { opt_level: 0, debug: true },
        profile_release: ProfileConfig { opt_level: 3, debug: false },
        ..Default::default()
    };
    let mut section = String::new();
    let mut in_members_array = false;

    for (line_idx, raw) in src.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if in_members_array {
            let trimmed = line.trim_end_matches(']');
            for item in trimmed.split(',') {
                let v = unquote(item.trim());
                if !v.is_empty() {
                    m.workspace_members.push(v);
                }
            }
            if line.contains(']') {
                in_members_array = false;
            }
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_owned();
            if section == "package" && m.package.is_none() {
                m.package = Some(PackageMeta::default());
            }
            continue;
        }
        let Some((k_raw, v_raw)) = line.split_once('=') else {
            return Err(format!("arvel.toml:{}: expected `key = value`", line_idx + 1));
        };
        let key = k_raw.trim();
        let val = v_raw.trim();
        match section.as_str() {
            "package" => {
                let pkg = m.package.get_or_insert_with(PackageMeta::default);
                match key {
                    "name" => pkg.name = unquote(val),
                    "version" => pkg.version = unquote(val),
                    "edition" => pkg.edition = unquote(val),
                    _ => {}
                }
            }
            "workspace" => {
                if key == "members" {
                    let inner = val.trim_start_matches('[');
                    let closed = inner.contains(']');
                    let body = inner.trim_end_matches(']');
                    for item in body.split(',') {
                        let v = unquote(item.trim());
                        if !v.is_empty() {
                            m.workspace_members.push(v);
                        }
                    }
                    if !closed {
                        in_members_array = true;
                    }
                }
            }
            "dependencies" => {
                if val.starts_with('{') && val.ends_with('}') {
                    let inner = &val[1..val.len() - 1];
                    let mut dep_path = None;
                    let mut dep_hash = None;
                    for pair in inner.split(',') {
                        if let Some((pk, pv)) = pair.split_once('=') {
                            match pk.trim() {
                                "path" => dep_path = Some(PathBuf::from(unquote(pv))),
                                "blake3" => dep_hash = Some(unquote(pv)),
                                _ => {}
                            }
                        }
                    }
                    let path = dep_path.ok_or_else(|| {
                        format!("arvel.toml:{}: dependency `{key}` requires `path = \"...\"`", line_idx + 1)
                    })?;
                    m.dependencies.insert(
                        key.to_owned(),
                        DepSpec {
                            name: key.to_owned(),
                            path,
                            expected_blake3: dep_hash,
                        },
                    );
                } else {
                    m.dependencies.insert(
                        key.to_owned(),
                        DepSpec {
                            name: key.to_owned(),
                            path: PathBuf::from(unquote(val)),
                            expected_blake3: None,
                        },
                    );
                }
            }
            "profile.dev" => match key {
                "opt-level" | "opt_level" => m.profile_dev.opt_level = val.parse().unwrap_or(0),
                "debug" => m.profile_dev.debug = val == "true",
                _ => {}
            },
            "profile.release" => match key {
                "opt-level" | "opt_level" => m.profile_release.opt_level = val.parse().unwrap_or(3),
                "debug" => m.profile_release.debug = val == "true",
                _ => {}
            },
            _ => {}
        }
    }
    Ok(m)
}

/// Walk up from `start_dir` looking for `arvel.toml`.
pub fn discover_manifest(start_dir: &Path) -> Option<PathBuf> {
    let mut cur = if start_dir.is_file() {
        start_dir.parent()?.to_path_buf()
    } else {
        start_dir.to_path_buf()
    };
    loop {
        let cand = cur.join("arvel.toml");
        if cand.is_file() {
            return Some(cand);
        }
        if !cur.pop() {
            return None;
        }
    }
}

fn collect_pkg_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if matches!(name, "target" | ".git" | "node_modules") {
                continue;
            }
            collect_pkg_sources(&p, out);
        } else if let Some(s) = p.to_str()
            && (s.ends_with(".arvel.api") || s.ends_with(".arvel.impl"))
        {
            out.push(p);
        }
    }
}

/// Compute a deterministic BLAKE3 digest over a package's sorted `.arvel.api` + `.arvel.impl` files.
pub fn compute_package_blake3(pkg_root: &Path, files: &[PathBuf]) -> Result<String, String> {
    let mut sorted: Vec<&PathBuf> = files.iter().collect();
    sorted.sort();
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"ARVEL_PKG_V1\0");
    for f in sorted {
        let rel = f
            .strip_prefix(pkg_root)
            .unwrap_or(f)
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = fs::read(f).map_err(|e| format!("read {}: {e}", f.display()))?;
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn resolve_single_pkg(
    pkg_dir: &Path,
    visited: &mut BTreeSet<PathBuf>,
    out: &mut Vec<ResolvedPackage>,
) -> Result<(), String> {
    let canon = fs::canonicalize(pkg_dir).unwrap_or_else(|_| pkg_dir.to_path_buf());
    if !visited.insert(canon.clone()) {
        return Ok(());
    }
    let manifest_path = pkg_dir.join("arvel.toml");
    let manifest = if manifest_path.is_file() {
        let src = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
        parse_manifest(&src)?
    } else {
        Manifest::default()
    };

    // Resolve dependencies first (topological order)
    for dep in manifest.dependencies.values() {
        let dep_dir = pkg_dir.join(&dep.path);
        if !dep_dir.exists() {
            return Err(format!(
                "dependency `{}` path does not exist: {}",
                dep.name,
                dep_dir.display()
            ));
        }
        resolve_single_pkg(&dep_dir, visited, out)?;
        if let Some(expected) = &dep.expected_blake3 {
            let dep_canon = fs::canonicalize(&dep_dir).unwrap_or_else(|_| dep_dir.clone());
            if let Some(rp) = out.iter().find(|p| {
                fs::canonicalize(&p.root_dir).unwrap_or_else(|_| p.root_dir.clone()) == dep_canon
            }) && rp.blake3 != *expected
            {
                return Err(format!(
                    "dependency `{}` BLAKE3 mismatch: expected {expected}, got {}",
                    dep.name, rp.blake3
                ));
            }
        }
    }

    // Resolve workspace members
    for member in &manifest.workspace_members {
        let mdir = pkg_dir.join(member);
        if !mdir.exists() {
            return Err(format!("workspace member does not exist: {}", mdir.display()));
        }
        resolve_single_pkg(&mdir, visited, out)?;
    }

    // Collect this package's own `.arvel.api`/`.arvel.impl` files if `[package]` is present
    if let Some(meta) = manifest.package {
        let mut files = Vec::new();
        let src_dir = pkg_dir.join("src");
        if src_dir.is_dir() {
            collect_pkg_sources(&src_dir, &mut files);
        } else {
            collect_pkg_sources(pkg_dir, &mut files);
        }
        let blake3 = compute_package_blake3(pkg_dir, &files)?;
        out.push(ResolvedPackage {
            name: meta.name,
            version: meta.version,
            root_dir: pkg_dir.to_path_buf(),
            source_files: files,
            blake3,
        });
    }
    Ok(())
}

/// Resolve a workspace or package rooted at `manifest_path` (`arvel.toml`).
pub fn resolve_workspace(manifest_path: &Path) -> Result<ResolvedWorkspace, String> {
    let root_dir = manifest_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let src = fs::read_to_string(manifest_path)
        .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
    let manifest = parse_manifest(&src)?;
    let mut visited = BTreeSet::new();
    let mut packages = Vec::new();
    resolve_single_pkg(&root_dir, &mut visited, &mut packages)?;
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(ResolvedWorkspace {
        root_dir,
        manifest,
        packages,
    })
}

impl Lockfile {
    pub fn from_workspace(ws: &ResolvedWorkspace) -> Self {
        let mut packages: Vec<LockPackage> = ws
            .packages
            .iter()
            .map(|p| {
                let rel = p
                    .root_dir
                    .strip_prefix(&ws.root_dir)
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| ".".into());
                LockPackage {
                    name: p.name.clone(),
                    version: p.version.clone(),
                    rel_path: if rel.is_empty() { ".".into() } else { rel },
                    blake3: p.blake3.clone(),
                    file_count: p.source_files.len(),
                }
            })
            .collect();
        packages.sort_by(|a, b| a.name.cmp(&b.name));
        Self { version: 1, packages }
    }

    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        writeln!(out, "# This file is automatically generated by `arvel`.").unwrap();
        writeln!(out, "# Do not edit by hand.").unwrap();
        writeln!(out, "version = {}", self.version).unwrap();
        for p in &self.packages {
            writeln!(out).unwrap();
            writeln!(out, "[[package]]").unwrap();
            writeln!(out, "name = \"{}\"", p.name).unwrap();
            writeln!(out, "version = \"{}\"", p.version).unwrap();
            writeln!(out, "path = \"{}\"", p.rel_path).unwrap();
            writeln!(out, "files = {}", p.file_count).unwrap();
            writeln!(out, "blake3 = \"{}\"", p.blake3).unwrap();
        }
        out
    }
}

/// Write `arvel.lock` for the resolved workspace, or verify it matches in `--locked` mode.
pub fn sync_or_verify_lockfile(ws: &ResolvedWorkspace, locked: bool) -> Result<Lockfile, String> {
    let expected = Lockfile::from_workspace(ws);
    let expected_str = expected.to_toml();
    let lock_path = ws.root_dir.join("arvel.lock");
    if locked {
        let existing = fs::read_to_string(&lock_path)
            .map_err(|_| format!("--locked: missing lockfile at {}", lock_path.display()))?;
        if existing.replace("\r\n", "\n") != expected_str.replace("\r\n", "\n") {
            return Err(format!(
                "--locked: {} is out of date; run `arvel check` without --locked to update",
                lock_path.display()
            ));
        }
    } else {
        fs::write(&lock_path, &expected_str)
            .map_err(|e| format!("failed to write {}: {e}", lock_path.display()))?;
    }
    Ok(expected)
}

/// Scaffold a brand-new ARVEL project (`arvel new <name> [--lib]`).
pub fn scaffold_new(parent_dir: &Path, name: &str, is_lib: bool) -> Result<PathBuf, String> {
    let proj_dir = parent_dir.join(name);
    if proj_dir.exists() {
        return Err(format!("destination `{}` already exists", proj_dir.display()));
    }
    init_in_dir(&proj_dir, name, is_lib)?;
    Ok(proj_dir)
}

/// Initialize an ARVEL project in an existing or new directory (`arvel init`).
pub fn init_in_dir(dir: &Path, name: &str, is_lib: bool) -> Result<(), String> {
    let mod_ident: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir).map_err(|e| format!("mkdir failed: {e}"))?;

    let toml = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\n[dependencies]\n\n[profile.dev]\nopt-level = 0\ndebug = true\n\n[profile.release]\nopt-level = 3\ndebug = false\n"
    );
    fs::write(dir.join("arvel.toml"), toml).map_err(|e| format!("write arvel.toml: {e}"))?;

    if is_lib {
        let api = format!(
            "/// Public library interface for `{name}`.\napi module {mod_ident}::lib;\n\n/// Add two 64-bit integers with checked overflow.\npub fn add(let a: i64, let b: i64) -> i64;\n"
        );
        let imp = format!(
            "impl module {mod_ident}::lib;\n\nfn add(let a: i64, let b: i64) -> i64 {{\n    a + b\n}}\n"
        );
        fs::write(src_dir.join("lib.arvel.api"), api).map_err(|e| format!("write api: {e}"))?;
        fs::write(src_dir.join("lib.arvel.impl"), imp).map_err(|e| format!("write impl: {e}"))?;
    } else {
        let api = format!(
            "/// Entry module interface for `{name}`.\napi module {mod_ident}::main;\n\n/// Compute greeting checksum.\npub fn compute_answer(let x: i64) -> i64;\n\n/// Program entry point.\npub fn main() -> i64;\n"
        );
        let imp = format!(
            "impl module {mod_ident}::main;\n\nfn compute_answer(let x: i64) -> i64 {{\n    x * 2 + 2\n}}\n\nfn main() -> i64 {{\n    let ans: i64 = compute_answer(let 20);\n    if ans == 42 {{\n        return 0;\n    }}\n    return 1;\n}}\n"
        );
        fs::write(src_dir.join("main.arvel.api"), api).map_err(|e| format!("write api: {e}"))?;
        fs::write(src_dir.join("main.arvel.impl"), imp).map_err(|e| format!("write impl: {e}"))?;
    }

    let ws = resolve_workspace(&dir.join("arvel.toml"))?;
    sync_or_verify_lockfile(&ws, false)?;
    Ok(())
}
