//! End-to-End ARVEL Native Compilation Pipeline (M1+M2 -> M3 Braun SSA & CanonIr -> M4 LLVM/TPDE & Linker).

use arvel_abi::{CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy, lower_air_to_canon};
use arvel_air::{LowerTypeEnv, lower_fn_body_to_air_with_env};
use arvel_base::{FileId, NodeId};
use arvel_link::{LinkKind, LinkProfile, LinkRequest, host_linker, measure_text_section_bytes};
use arvel_llvm_bridge::{
    CodegenConfig, CodegenTier, compile_canon_module_to_obj, compile_runtime_obj_for_cpu,
};
use arvel_query::Durability;
use arvel_sema::{SourceInput, Workspace};
use arvel_syntax::{Ast, FileKind, NodeTag, flags};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

pub struct BuildOptions {
    pub pgo: Option<arvel_llvm_bridge::Pgo>,
    pub no_block: bool,
    pub effect_roots: Vec<String>,
    pub explain_scans: bool,
    pub no_loop_scans: bool,
    pub emit_llvm_dir: Option<PathBuf>,
    pub no_alloc: bool,
    pub tier: CodegenTier,
    pub release: bool,
    pub debug_info: bool,
    pub timings: bool,
    pub inc_stats: bool,
    pub bench_edit: bool,
    pub out_exe: Option<PathBuf>,
    pub target_cpu: Option<String>,
    pub lib_kind: Option<LinkKind>,
}

pub struct BuildSummary {
    pub exe_path: PathBuf,
}

// By default check every lowered body. Scoped checks use the library's export
// list and follow direct calls, including private helpers and specializations.
fn check_kernel_effects(
    modules: &[(String, CanonModule)],
    exports: &[String],
    roots: &[String],
    no_block: bool,
) -> Result<(), String> {
    let flag = if no_block { "--no-block" } else { "--no-alloc" };
    let mut local = FxHashMap::default();
    let mut public = FxHashMap::default();
    let mut queue = std::collections::VecDeque::new();
    let mut parents = FxHashMap::default();
    for (m, (_, module)) in modules.iter().enumerate() {
        for (i, f) in module.functions.iter().enumerate() {
            let id = (m, i);
            if local.insert((m, f.name.as_str()), id).is_some() {
                return Err(format!("{flag}: ambiguous function {}", f.name));
            }
            if f.is_exported && exports.binary_search(&f.name).is_ok()
                && public.insert(f.name.as_str(), id).is_some()
            {
                return Err(format!("{flag}: ambiguous export {}", f.name));
            }
            if roots.is_empty() {
                queue.push_back(id);
                parents.insert(id, None);
            }
        }
    }
    for name in roots {
        let Some(&id) = public.get(name.as_str()) else {
            return Err(format!("{flag}: --effect-root {name} is not a defined library export"));
        };
        if parents.insert(id, None).is_none() {
            queue.push_back(id);
        }
    }
    // Mark on enqueue to terminate on cycles and retain a shortest diagnostic path.
    while let Some(id @ (m, i)) = queue.pop_front() {
        let f = &modules[m].1.functions[i];
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let CanonOp::Call { callee, .. } = &inst.op {
                let name = callee.as_str();
                if let Some(&target) = local.get(&(m, name)).or_else(|| public.get(name)) {
                    if let std::collections::hash_map::Entry::Vacant(entry) = parents.entry(target) {
                        entry.insert(Some(id));
                        queue.push_back(target);
                    }
                    continue;
                }
            }
            let reason = match &inst.op {
                CanonOp::ArenaNew { .. } | CanonOp::ArenaInsert { .. } => "arena allocation or growth",
                CanonOp::ArenaDrop { .. } | CanonOp::ArenaPin { .. }
                | CanonOp::ArenaRemove { .. } | CanonOp::ArenaGetChecked { .. }
                | CanonOp::ArenaGetPinned { .. } | CanonOp::ArenaContains { .. }
                | CanonOp::AtomicLoad { .. } | CanonOp::AtomicStore { .. }
                | CanonOp::Fence { .. } if no_block => "unclassified arena or synchronization operation",
                CanonOp::Call { callee, .. } => match callee.as_str() {
                    "rt_popcount64" | "rt_ctz64" | "rt_load_u64_le" | "rt_load_u32"
                    | "rt_store_u32" | "rt_store_u64_le" | "rt_lshr64" | "pal_memcpy"
                    | "pal_load_u8" | "rt_f32_mul" | "rt_f32_add" | "rt_store_i64"
                    | "simd_popcount512_blocks" | "simd_u8x32_match"
                    | "simd_u8x32_eq_mask" | "simd_f32_dot32_blocks" => continue,
                    name if arvel_abi::canon_ir::slice_intrinsic(name).is_some() => continue,
                    name => name,
                },
                _ => continue,
            };
            let mut path = Vec::new();
            let mut cursor = Some(id);
            while let Some(node @ (pkg, index)) = cursor {
                path.push(format!("{}::{}", modules[pkg].0, modules[pkg].1.functions[index].name));
                cursor = parents[&node];
            }
            path.reverse();
            return Err(format!("{flag}: {} cannot certify {reason}", path.join(" -> ")));
        }
    }
    Ok(())
}

fn find_runtime_c() -> Option<PathBuf> {
    for cand in [
        PathBuf::from("runtime/arvel_rt.c"),
        PathBuf::from("../runtime/arvel_rt.c"),
        PathBuf::from("../../runtime/arvel_rt.c"),
    ] {
        if cand.exists() {
            return Some(cand);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for up in [dir, dir.parent().unwrap_or(dir), dir.parent().and_then(|p| p.parent()).unwrap_or(dir)] {
            let p = up.join("runtime/arvel_rt.c");
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// Lower a set of `.arvel.impl` files belonging to one package CGU into a single `CanonModule`.
fn lower_package_to_canon(
    pkg_name: &str,
    files: &[(FileId, String)],
    all_fn_arities: &FxHashMap<String, usize>,
    type_env: &LowerTypeEnv,
    emit_c_main: bool,
) -> CanonModule {
    let mut functions: Vec<CanonFn> = Vec::new();
    let mut defined_names: FxHashSet<String> = FxHashSet::default();
    let mut called_names: FxHashSet<String> = FxHashSet::default();

    for &(fid, ref src) in files {
        let parsed = arvel_syntax::parse_file(fid, src);
        let ast = &parsed.ast;
        for nid in top_level_items(ast) {
            if ast.tags[nid.index()] == NodeTag::FnDecl {
                let fname = ast.token_slice(src, ast.main_tokens[nid.index()]).to_owned();
                let ms = ast.lhs[nid.index()] as usize;
                let sig_node = NodeId::new(ast.extra_data[ms + 3]);
                let body_node = NodeId::new(ast.extra_data[ms + 4]);
                if !body_node.is_valid() {
                    continue;
                }
                let air = lower_fn_body_to_air_with_env(ast, src, &fname, sig_node, body_node, type_env);
                let sret_extra = usize::from(type_env.sret_fns.contains_key(&fname));
                let mut params: Vec<(String, CanonTy)> = Vec::new();
                if sret_extra > 0 {
                    params.push(("__sret".into(), CanonTy::I64));
                }
                let sms = ast.lhs[sig_node.index()] as usize;
                let pslice = ast.extra_slice(ast.extra_data[sms + 3], ast.extra_data[sms + 4]);
                for (i, &praw) in pslice.iter().enumerate() {
                    let pn = NodeId::new(praw);
                    let pty_n = NodeId::new(ast.rhs[pn.index()]);
                    let cty = if pty_n.is_valid() && ast.tags[pty_n.index()] == NodeTag::TypePath {
                        match ast.token_slice(src, ast.main_tokens[pty_n.index()]) {
                            "f64" => CanonTy::F64,
                            "f32" => CanonTy::F32,
                            _ => CanonTy::I64,
                        }
                    } else {
                        CanonTy::I64
                    };
                    params.push((format!("p{i}"), cty));
                }
                let fn_ret_ty = if fname == "main" {
                    CanonTy::I64
                } else {
                    let ret_n = NodeId::new(ast.extra_data[sms + 5]);
                    if ret_n.is_valid() && ast.tags[ret_n.index()] == NodeTag::TypePath {
                        match ast.token_slice(src, ast.main_tokens[ret_n.index()]) {
                            "f64" => CanonTy::F64,
                            "f32" => CanonTy::F32,
                            _ => CanonTy::I64,
                        }
                    } else {
                        CanonTy::I64
                    }
                };
                let mut cfn = lower_air_to_canon(&air, params, fn_ret_ty);
                if fname == "main" {
                    // Wrap `main` to return i32 0 (after printing checksum if computed)
                    cfn.name = "arvel_user_main".into();
                    defined_names.insert("arvel_user_main".into());
                } else {
                    defined_names.insert(fname.clone());
                }
                for b in &cfn.blocks {
                    for inst in &b.insts {
                        if let CanonOp::Call { callee, .. } = &inst.op {
                            called_names.insert(callee.clone());
                        }
                    }
                }
                functions.push(cfn);
            }
        }
    }

    // If this CGU defines `arvel_user_main`, emit C-ABI `int main()` entrypoint calling it and printing hex checksum!
    if emit_c_main && defined_names.contains("arvel_user_main") {
        functions.push(CanonFn {
            name: "main".into(),
            params: Vec::new(),
            ret_ty: CanonTy::I32,
            blocks: vec![CanonBlock {
                id: 0,
                insts: vec![
                    CanonInst {
                        id: 0,
                        ty: CanonTy::I64,
                        op: CanonOp::Call {
                            callee: "arvel_user_main".into(),
                            args: Vec::new(),
                        },
                    },
                    CanonInst {
                        id: 1,
                        ty: CanonTy::Void,
                        op: CanonOp::Call {
                            callee: "arvel_print_u64_hex".into(),
                            args: vec![0],
                        },
                    },
                    CanonInst {
                        id: 2,
                        ty: CanonTy::I32,
                        op: CanonOp::ConstI64(0),
                    },
                    CanonInst {
                        id: 3,
                        ty: CanonTy::Void,
                        op: CanonOp::Ret { val: Some(2) },
                    },
                ],
            }],
            is_exported: true,
        });
    }

    let mut extern_decls = Vec::new();
    let mut sorted_calls: Vec<String> = called_names.into_iter().collect();
    sorted_calls.sort();
    for callee in sorted_calls {
        if defined_names.contains(&callee)
            || callee.starts_with("arvel_")
            || callee.starts_with("rt_")
            || callee.starts_with("pal_")
            || callee.starts_with("simd_")
        {
            continue;
        }
        let arity = all_fn_arities.get(&callee).copied().unwrap_or(1);
        extern_decls.push((callee, vec![CanonTy::I64; arity], CanonTy::I64));
    }

    CanonModule {
        name: pkg_name.replace(['/', '\\', ':', '-'], "_"),
        functions,
        extern_decls,
    }
}

fn top_level_items(ast: &Ast) -> Vec<NodeId> {
    if !ast.root.is_valid() {
        return Vec::new();
    }
    let meta_s = ast.lhs[ast.root.index()] as usize;
    if meta_s + 5 > ast.extra_data.len() {
        return Vec::new();
    }
    ast.extra_slice(ast.extra_data[meta_s + 3], ast.extra_data[meta_s + 4])
        .iter()
        .map(|&n| NodeId::new(n))
        .collect()
}

fn count_sig_params(ast: &Ast, sig_node: NodeId) -> usize {
    if !sig_node.is_valid() {
        return 0;
    }
    let sms = ast.lhs[sig_node.index()] as usize;
    ast.extra_data[sms + 4] as usize
}

pub fn run_build_pipeline(
    loaded: Vec<(FileId, PathBuf, String, FileKind, String)>,
    total_lines: usize,
    read_ms: f64,
    opts: &BuildOptions,
) -> Result<BuildSummary, String> {
    let t_total = Instant::now();
    let mut ws = Workspace::new();
    let mut first_impl: Option<(FileId, String, String)> = None; // (fid, pkg, text)
    let mut pkg_impl_files: BTreeMap<String, Vec<(FileId, String)>> = BTreeMap::new();
    let mut spec_api_files: Vec<(FileId, String)> = Vec::new();
    let mut priv_fns: FxHashSet<String> = FxHashSet::default();
    let mut all_fn_arities: FxHashMap<String, usize> = FxHashMap::default();
    let mut type_env = LowerTypeEnv::with_builtins();

    let first_impl_path: Option<String> = loaded
        .iter()
        .find(|(_, _, _, k, _)| *k == FileKind::Impl)
        .map(|(_, p, _, _, _)| p.to_string_lossy().into_owned());
    // Pass 1: Ingest all struct/enum/const definitions across the workspace before resolving `sret` fns
    let mut parsed_for_sret = Vec::with_capacity(loaded.len());
    for (fid, p, pkg, kind, txt) in loaded {
        let parsed = arvel_syntax::parse_file(fid, &txt);
        type_env.ingest_types(&parsed.ast, &txt);
        parsed_for_sret.push((fid, p, pkg, kind, txt, parsed));
    }
    for (fid, p, pkg, kind, txt, parsed) in parsed_for_sret {
        type_env.ingest_fn_srets(&parsed.ast, &txt);
        if kind == FileKind::Impl {
            if first_impl.is_none() {
                first_impl = Some((fid, pkg.clone(), txt.clone()));
            }
            pkg_impl_files
                .entry(pkg.clone())
                .or_default()
                .push((fid, txt.clone()));
            for nid in top_level_items(&parsed.ast) {
                if parsed.ast.tags[nid.index()] == NodeTag::FnDecl {
                    let fname = parsed
                        .ast
                        .token_slice(&txt, parsed.ast.main_tokens[nid.index()])
                        .to_owned();
                    let ms = parsed.ast.lhs[nid.index()] as usize;
                    let item_flags = parsed.ast.extra_data[ms];
                    if (item_flags & flags::VIS_PRIV) != 0 {
                        priv_fns.insert(fname.clone());
                    }
                    let sig = NodeId::new(parsed.ast.extra_data[ms + 3]);
                    all_fn_arities.insert(fname, count_sig_params(&parsed.ast, sig));
                }
            }
        } else {
            // Also lower `@specialize` bodies declared in `.arvel.api` (`INV-09`)
            let mut has_spec_body = false;
            for nid in top_level_items(&parsed.ast) {
                if parsed.ast.tags[nid.index()] == NodeTag::FnDecl {
                    let ms = parsed.ast.lhs[nid.index()] as usize;
                    let body = NodeId::new(parsed.ast.extra_data[ms + 4]);
                    if body.is_valid() {
                        has_spec_body = true;
                        let fname = parsed
                            .ast
                            .token_slice(&txt, parsed.ast.main_tokens[nid.index()])
                            .to_owned();
                        let sig = NodeId::new(parsed.ast.extra_data[ms + 3]);
                        all_fn_arities.insert(fname, count_sig_params(&parsed.ast, sig));
                    }
                }
            }
            if has_spec_body {
                spec_api_files.push((fid, txt.clone()));
                pkg_impl_files
                    .entry(pkg.clone())
                    .or_default()
                    .push((fid, txt.clone()));
            }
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

    let t_check = Instant::now();
    let report = ws.check();
    let check_ms = t_check.elapsed().as_secs_f64() * 1000.0;
    if report.diags.has_errors() {
        let mut msg = String::from("semantic check failed:\n");
        for d in report.diags.items().iter().take(20) {
            msg.push_str(&format!("  {d}\n"));
        }
        return Err(msg);
    }

    let tier_tag = match opts.tier {
        CodegenTier::Tier1Dev => "dev_tier1",
        CodegenTier::Tier2Release => "rel_tier2",
    };
    // `ARVEL_BUILD_DIR` isolates concurrent builds (e.g. parallel tests); default keeps the
    // stable per-tier path that CI scripts consume (`/tmp/arvel_build_dev_tier1/*.ll`).
    let build_dir = match std::env::var_os("ARVEL_BUILD_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d).join(format!("arvel_build_{tier_tag}")),
        _ => std::env::temp_dir().join(format!("arvel_build_{tier_tag}")),
    };
    std::fs::create_dir_all(&build_dir).map_err(|e| format!("mkdir failed: {e}"))?;

    let rt_c = find_runtime_c().ok_or_else(|| "could not locate runtime/arvel_rt.c".to_owned())?;
    let rt_ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let rt_obj = build_dir.join(format!("arvel_rt.{rt_ext}"));
    compile_runtime_obj_for_cpu(&rt_c, &rt_obj, opts.tier, opts.target_cpu.as_deref())?;

    let mut cg_cfg = if opts.debug_info {
        // INV-11: `-g` routes through parallel LLVM `-O0` FastISel + DWARF5 / Split-DWARF
        CodegenConfig::dev_debug(first_impl_path.unwrap_or_else(|| "main.arvel.impl".to_owned()))
    } else if opts.release || opts.tier == CodegenTier::Tier2Release {
        CodegenConfig::release()
    } else {
        CodegenConfig::dev()
    };
    cg_cfg.target_cpu = opts.target_cpu.clone();
    cg_cfg.pgo = opts.pgo.clone();
    cg_cfg.no_loop_scans = opts.no_loop_scans;
    cg_cfg.pic = opts.lib_kind.is_some();

    for fname in type_env.sret_fns.keys() {
        if let Some(arity) = all_fn_arities.get_mut(fname) {
            *arity += 1;
        }
    }

    // In Release mode, prepare `@specialize` bodies from `.arvel.api` for cross-CGU inlining (`INV-09`).
    let is_release_build = opts.release || opts.tier == CodegenTier::Tier2Release;
    let emit_c_main = opts.lib_kind.is_none();
    let spec_canon_fns: FxHashMap<String, CanonFn> = if is_release_build && !spec_api_files.is_empty() {
        let spec_mod = lower_package_to_canon(
            "__arvel_spec__",
            &spec_api_files,
            &all_fn_arities,
            &type_env,
            false,
        );
        spec_mod
            .functions
            .into_iter()
            .filter(|f| f.name != "main" && f.name != "arvel_user_main")
            .map(|mut f| {
                f.is_exported = false;
                (f.name.clone(), f)
            })
            .collect()
    } else {
        FxHashMap::default()
    };

    // Parallel per-package CGU lowering (AIR -> CanonIr -> Legalized LLVM IR -> Native .obj)
    let t_cg = Instant::now();
    let pkg_entries: Vec<(String, Vec<(FileId, String)>)> = pkg_impl_files.clone().into_iter().collect();
    let mut cmods: Vec<(String, CanonModule)> = pkg_entries
        .par_iter()
        .map(|(pkg, files)| {
            let cmod = lower_package_to_canon(pkg, files, &all_fn_arities, &type_env, emit_c_main);
            (pkg.clone(), cmod)
        })
        .collect();
    let mut exported_symbols: Vec<String> = Vec::new();
    if opts.lib_kind.is_some() {
        for (_, cmod) in &cmods {
            for f in &cmod.functions {
                if f.name != "main" && f.name != "arvel_user_main" && !priv_fns.contains(&f.name) {
                    exported_symbols.push(f.name.clone());
                }
            }
        }
        exported_symbols.sort();
        exported_symbols.dedup();
    }
    if is_release_build {
        // Cross-CGU `@specialize` inlining (`INV-09`) + internal linkage for binary-local functions
        // (functions not called from any other CGU, matching `rustc` binary-crate IPO).
        let mut cross_cgu_refs: FxHashSet<String> = FxHashSet::default();
        for i in 0..cmods.len() {
            for (j, (_, other)) in cmods.iter().enumerate() {
                if i != j {
                    for (ename, _, _) in &other.extern_decls {
                        if !spec_canon_fns.contains_key(ename) {
                            cross_cgu_refs.insert(ename.clone());
                        }
                    }
                }
            }
        }
        for (_, cmod) in &mut cmods {
            for f in &mut cmod.functions {
                if f.name != "main"
                    && (priv_fns.contains(&f.name)
                        || (opts.lib_kind.is_none() && !cross_cgu_refs.contains(&f.name)))
                {
                    f.is_exported = false;
                }
            }
            if !spec_canon_fns.is_empty() {
                let defined: FxHashSet<String> =
                    cmod.functions.iter().map(|f| f.name.clone()).collect();
                let mut to_inline = Vec::new();
                cmod.extern_decls.retain(|(ename, _, _)| {
                    if !defined.contains(ename) && spec_canon_fns.contains_key(ename) {
                        to_inline.push(ename.clone());
                        false
                    } else {
                        true
                    }
                });
                for ename in to_inline {
                    if let Some(cf) = spec_canon_fns.get(&ename) {
                        cmod.functions.push(cf.clone());
                    }
                }
            }
        }
    }
    if opts.no_alloc || opts.no_block {
        check_kernel_effects(&cmods, &exported_symbols, &opts.effect_roots, opts.no_block)?;
    }
    if let Some(dir) = &opts.emit_llvm_dir {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create LLVM output directory {}: {e}", dir.display()))?;
    }
    let cg_results: Result<Vec<(String, PathBuf)>, String> = cmods
        .par_iter()
        .map(|(pkg, cmod)| {
            let res = compile_canon_module_to_obj(cmod, &build_dir, &cg_cfg)?;
            if opts.explain_scans || opts.emit_llvm_dir.is_some() {
                let ir = std::fs::read_to_string(&res.ll_path)
                    .map_err(|e| format!("cannot read LLVM IR for {pkg}: {e}"))?;
                if opts.explain_scans {
                    for remark in ir.lines().filter_map(|line| line.strip_prefix("  ; arvel-scan ")) {
                        eprintln!("scan: {pkg}::{remark}");
                    }
                }
                if let Some(dir) = &opts.emit_llvm_dir {
                    let file = res.ll_path.file_name().ok_or("missing LLVM module filename")?;
                    let dest = dir.join(file);
                    std::fs::write(&dest, ir)
                        .map_err(|e| format!("cannot export LLVM IR to {}: {e}", dest.display()))?;
                }
            }
            Ok((pkg.clone(), res.obj_path))
        })
        .collect();
    let pkg_objs = cg_results?;
    let codegen_ms = t_cg.elapsed().as_secs_f64() * 1000.0;

    let link_kind = opts.lib_kind.unwrap_or(LinkKind::Executable);
    let exe_path = opts.out_exe.clone().unwrap_or_else(|| match link_kind {
        LinkKind::Executable => {
            let ext = if cfg!(target_os = "windows") { "exe" } else { "out" };
            build_dir.join(format!("arvel_app.{ext}"))
        }
        LinkKind::SharedLib => {
            if cfg!(target_os = "windows") {
                build_dir.join("arvel_lib.dll")
            } else if cfg!(target_os = "macos") {
                build_dir.join("libarvel_lib.dylib")
            } else {
                build_dir.join("libarvel_lib.so")
            }
        }
        LinkKind::StaticLib => {
            if cfg!(target_os = "windows") {
                build_dir.join("arvel_lib.lib")
            } else {
                build_dir.join("libarvel_lib.a")
            }
        }
    });

    let mut all_objs: Vec<PathBuf> = pkg_objs.iter().map(|(_, p)| p.clone()).collect();
    all_objs.push(rt_obj.clone());

    let linker = host_linker();
    let link_rep = linker.link(&LinkRequest {
        objects: all_objs.clone(),
        output_exe: exe_path.clone(),
        profile: if matches!(opts.pgo, Some(arvel_llvm_bridge::Pgo::Generate)) {
            LinkProfile::Instrumented
        } else if opts.release {
            LinkProfile::Release
        } else {
            LinkProfile::Dev
        },
        split_dwarf: cg_cfg.split_dwarf,
        dynamic_components: Vec::new(),
        kind: link_kind,
        exported_symbols: exported_symbols.clone(),
    })?;
    let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;
    let text_bytes = measure_text_section_bytes(&exe_path);

    if opts.timings || opts.inc_stats {
        println!(
            "arvel build ({tier_tag}): files={} loc={} cgus={} read_ms={:.2} check_ms={:.2} codegen_ms={:.2} link_ms={:.2} total_ms={:.2} linker={} text_bytes={}",
            report.total_files,
            total_lines,
            pkg_objs.len(),
            read_ms,
            check_ms,
            codegen_ms,
            link_rep.link_ms,
            total_ms,
            link_rep.driver_name,
            text_bytes.unwrap_or(0)
        );
    }

    // Optional in-process 1-line `.arvel.impl` Body edit -> incremental check + 1-CGU codegen + relink!
    if opts.bench_edit
        && let Some((fid, edited_pkg, orig_txt)) = first_impl
    {
        let edited = orig_txt.replacen(" + 1", " + 2", 1);
        let mutated = if edited == orig_txt {
            format!("{orig_txt}\n// inc edit\n")
        } else {
            edited
        };
        let t_inc_total = Instant::now();
        let t_inc_check = Instant::now();
        ws.update_file_text(fid, mutated.clone());
        let inc_report = ws.check();
        let inc_check_ms = t_inc_check.elapsed().as_secs_f64() * 1000.0;

        // Recompile ONLY the 1 edited package CGU!
        let t_inc_cg = Instant::now();
        if let Some(files) = pkg_impl_files.get_mut(&edited_pkg) {
            for (f, txt) in files.iter_mut() {
                if *f == fid {
                    *txt = mutated.clone();
                }
            }
            let cmod = lower_package_to_canon(&edited_pkg, files, &all_fn_arities, &type_env, emit_c_main);
            let _ = compile_canon_module_to_obj(&cmod, &build_dir, &cg_cfg)?;
        }
        let inc_cg_ms = t_inc_cg.elapsed().as_secs_f64() * 1000.0;

        // Relink using cached 19 unchanged .obj files + 1 recompiled .obj + runtime .obj!
        let inc_link = linker.link(&LinkRequest {
            objects: all_objs,
            output_exe: exe_path.clone(),
            profile: if opts.release {
                LinkProfile::Release
            } else {
                LinkProfile::Dev
            },
            split_dwarf: cg_cfg.split_dwarf,
            dynamic_components: Vec::new(),
            kind: link_kind,
            exported_symbols,
        })?;
        let inc_total_ms = t_inc_total.elapsed().as_secs_f64() * 1000.0;
        let s = &inc_report.stats;
        println!(
            "arvel build (1-line .arvel.impl edit): check_ms={:.2} codegen_1cgu_ms={:.2} relink_ms={:.2} total_ms={:.2} bodies_rechecked={} Layout={} Type={} Value={} ModuleApiHash={} Body={} Backdated={}",
            inc_check_ms,
            inc_cg_ms,
            inc_link.link_ms,
            inc_total_ms,
            inc_report.total_bodies_checked,
            s.layout,
            s.ty,
            s.value,
            s.module_api_hash,
            s.body,
            s.backdated
        );
    }

    Ok(BuildSummary { exe_path })
}

#[cfg(test)]
mod effect_tests {
    use super::*;

    fn function(name: &str, callees: &[&str]) -> CanonFn {
        let insts = callees.iter().enumerate().map(|(i, name)| CanonInst {
            id: i as u32,
            ty: CanonTy::Void,
            op: CanonOp::Call { callee: (*name).into(), args: vec![] },
        }).collect();
        CanonFn {
            name: name.into(), params: vec![], ret_ty: CanonTy::Void,
            blocks: vec![CanonBlock { id: 0, insts }], is_exported: true,
        }
    }

    #[test]
    fn recursive_cross_package_effects_check_all_reachable_edges() {
        let mut modules = vec![
            ("entry".into(), CanonModule {
                functions: vec![function("run", &["work"]), function("other", &["pal_alloc"])],
                ..Default::default()
            }),
            ("helpers".into(), CanonModule {
                functions: vec![function("work", &["run"])],
                ..Default::default()
            }),
        ];
        let exports = ["other".into(), "run".into(), "work".into()];
        let roots = ["run".into()];
        check_kernel_effects(&modules, &exports, &roots, true).unwrap();
        modules[1].1.functions[0] = function("work", &["run", "pal_unknown_effect"]);
        let err = check_kernel_effects(&modules, &exports, &roots, false).unwrap_err();
        assert!(err.contains("entry::run -> helpers::work cannot certify pal_unknown_effect"), "{err}");
        modules[1].1.functions[0].is_exported = false;
        let err = check_kernel_effects(&modules, &exports, &roots, false).unwrap_err();
        assert!(err.contains("entry::run cannot certify work"), "{err}");
    }
}
