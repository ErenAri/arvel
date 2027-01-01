//! 4-Unit Incremental Workspace Semantic Checker (`Layout`, `Type`, `Value`, strict leaf `Body`).
//! Enforces `.arvel.api`/`.arvel.impl` firewall (`E-MOD-001`..`007`), strict orphan rules (`E-MOD-003`),
//! deterministic 5-tier name resolution (`E-RES-001`), `@derive` (`E-DRV-001`..`002`),
//! static strong `Shared[T]` cycle lint (`W-MEM-001`), and parallel function-local MVS checking.

use crate::const_eval::{ConstEnv, ConstVal, eval_const_expr};
use crate::mvs::{BodyChecker, FnSigSummary, StructFieldInfo, StructSummary};
use crate::types::{Ty, TypeLayout};
use arvel_base::{DiagBag, DiagCode, FileId, InternPool, NodeId, Span, TokenId};
use arvel_query::{Durability, InvalidationStats, QueryDb, QueryKey, QueryKind};
use arvel_syntax::{Ast, FileKind, NodeTag, ParseResult, flags};
use arvel_zir::{Zir, lower_ast_to_zir};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

const VALID_DERIVES: &[&str] = &["Eq", "Hash", "Debug", "Clone", "Copy"];

#[derive(Clone, Debug)]
pub struct SourceInput {
    pub file: FileId,
    pub package: String,
    pub path: String,
    pub kind: FileKind,
    pub durability: Durability,
    pub text: String,
}

#[derive(Clone)]
struct BodyTask {
    fid: FileId,
    bkey: QueryKey,
    sig_node: NodeId,
    body_node: NodeId,
    no_rc: bool,
    is_yield: bool,
    decl_hash: [u8; 32],
}

#[derive(Clone, Debug)]
struct ParsedUnit {
    package: String,
    mod_path: String,
    kind: FileKind,
    parsed: ParseResult,
    zir: Zir,
}

#[derive(Clone, Debug)]
struct StructInfo {
    fields: Vec<(String, Ty)>,
    stable_abi: bool,
    packed: bool,
    deny_shared_cycles: bool,
    derives: Vec<String>,
    span: Span,
}

#[derive(Clone, Debug)]
struct ApiModuleSummary {
    public_symbols: FxHashSet<String>,
    declared_fns: FxHashSet<String>,
    declared_impls: FxHashSet<String>,
    structs: FxHashMap<String, StructInfo>,
    interfaces: FxHashSet<String>,
    fn_sigs: FxHashMap<String, FnSigSummary>,
    specialize_bodies: Vec<(String, FileId, NodeId, NodeId)>, // (fn_name, file, sig, body)
}

pub struct CheckReport {
    pub diags: DiagBag,
    pub stats: InvalidationStats,
    pub module_api_hashes: FxHashMap<String, [u8; 32]>,
    pub total_files: usize,
    pub total_bodies_checked: usize,
}

struct ImplFileCacheEntry {
    src_hash: [u8; 32],
    mod_path: String,
    body_tasks: Vec<BodyTask>,
    priv_symbols: FxHashSet<String>,
    diags: DiagBag,
}

#[derive(Default)]
struct CachedApiState {
    valid: bool,
    api_modules: FxHashMap<String, ApiModuleSummary>,
    global_fn_sigs: FxHashMap<String, FnSigSummary>,
    global_structs: FxHashMap<String, StructSummary>,
    global_copy_types: FxHashSet<String>,
    module_api_hashes: FxHashMap<String, [u8; 32]>,
    api_diags: DiagBag,
    cached_api_unit_count: usize,
}

pub struct Workspace {
    pub pool: InternPool,
    pub db: QueryDb,
    files: FxHashMap<FileId, SourceInput>,
    parsed_cache: FxHashMap<FileId, ([u8; 32], ParsedUnit)>,
    dirty_files: FxHashSet<FileId>,
    api_state: CachedApiState,
    impl_cache: FxHashMap<FileId, ImplFileCacheEntry>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

impl Workspace {
    pub fn new() -> Self {
        Self {
            pool: InternPool::new(),
            db: QueryDb::new(),
            files: FxHashMap::default(),
            parsed_cache: FxHashMap::default(),
            dirty_files: FxHashSet::default(),
            api_state: CachedApiState::default(),
            impl_cache: FxHashMap::default(),
        }
    }

    pub fn set_file(&mut self, input: SourceInput) {
        let fid = input.file;
        let is_api = input.kind == FileKind::Api;
        self.db
            .set_source(fid, input.text.clone(), input.durability);
        self.files.insert(fid, input);
        self.dirty_files.insert(fid);
        if is_api {
            self.api_state.valid = false;
        }
    }

    pub fn update_file_text(&mut self, file: FileId, new_text: String) -> bool {
        let Some(entry) = self.files.get_mut(&file) else {
            return false;
        };
        let is_api = entry.kind == FileKind::Api;
        entry.text = new_text.clone();
        let changed = self.db.set_source(file, new_text, entry.durability);
        if changed {
            self.dirty_files.insert(file);
            if is_api {
                self.api_state.valid = false;
            }
        }
        changed
    }

    /// Run a full or incremental `arvel check` across all loaded `.arvel.api` and `.arvel.impl` files.
    pub fn check(&mut self) -> CheckReport {
        self.db.reset_stats();
        let mut diags = DiagBag::new();

        // Phase 1: Parallel lex + parse + ZIR lowering ONLY for dirty files whose source hash changed!
        let dirty: Vec<FileId> = self.dirty_files.drain().collect();
        let mut to_parse: Vec<&SourceInput> = Vec::new();
        for fid in &dirty {
            if let Some(inp) = self.files.get(fid) {
                let src_hash = *blake3::hash(inp.text.as_bytes()).as_bytes();
                let cached_same = self
                    .parsed_cache
                    .get(&inp.file)
                    .is_some_and(|(h, _)| *h == src_hash);
                if !cached_same {
                    to_parse.push(inp);
                }
            }
        }

        let newly_parsed: Vec<(FileId, [u8; 32], ParsedUnit)> = to_parse
            .par_iter()
            .map(|inp| {
                let src_hash = *blake3::hash(inp.text.as_bytes()).as_bytes();
                let parsed = arvel_syntax::parse_file(inp.file, &inp.text);
                let zir = lower_ast_to_zir(&parsed.ast, parsed.kind, &inp.text);
                let mod_path = extract_module_path(&parsed.ast, &inp.text);
                (
                    inp.file,
                    src_hash,
                    ParsedUnit {
                        package: inp.package.clone(),
                        mod_path,
                        kind: parsed.kind,
                        parsed,
                        zir,
                    },
                )
            })
            .collect();

        let mut changed_impl_files: FxHashSet<FileId> = FxHashSet::default();
        for (fid, src_hash, unit) in newly_parsed {
            if unit.kind == FileKind::Api {
                self.api_state.valid = false;
            } else {
                changed_impl_files.insert(fid);
            }
            // Register ParseZir query in QueryDb for backdating telemetry
            let dur = self.files[&fid].durability;
            let sem_hash = unit.zir.semantic_blake3;
            let qkey = QueryKey::new(QueryKind::ParseZir, format!("zir:{}", fid.0));
            let _ = self.db.execute_query(qkey, dur, |db| {
                let _ = db.source_text(fid);
                (sem_hash, Vec::new())
            });
            self.parsed_cache.insert(fid, (src_hash, unit));
        }

        // Collect sorted file list for deterministic processing
        let mut file_ids: Vec<FileId> = self.files.keys().copied().collect();
        file_ids.sort_by_key(|f| f.0);

        // Collect syntax diagnostics (O(files), empty slice clone for clean files)
        for &fid in &file_ids {
            if let Some((_, u)) = self.parsed_cache.get(&fid)
                && !u.parsed.diags.is_empty()
            {
                diags.extend(u.parsed.diags.clone());
            }
        }

        // Phase 2: Analyze `.arvel.api` units ONLY when `.arvel.api` files changed (`ApiModuleSummary` cached per `ModuleApiHash`)!
        let api_recomputed = !self.api_state.valid;
        if api_recomputed {
            let mut api_modules: FxHashMap<String, ApiModuleSummary> = FxHashMap::default();
            let mut global_fn_sigs: FxHashMap<String, FnSigSummary> = FxHashMap::default();
            let mut global_structs: FxHashMap<String, StructSummary> = FxHashMap::default();
            let mut global_copy_types: FxHashSet<String> = FxHashSet::default();
            let mut global_layouts: FxHashMap<String, TypeLayout> = FxHashMap::default();
            let mut module_api_hashes: FxHashMap<String, [u8; 32]> = FxHashMap::default();
            let mut all_type_owners: FxHashMap<String, String> = FxHashMap::default();
            let mut all_iface_owners: FxHashMap<String, String> = FxHashMap::default();
            let mut api_diags = DiagBag::new();
            let mut api_unit_count = 0usize;

            // Pass 2a: Index all `.arvel.api` nominal types & interfaces first (for orphan rules & layouts)
            for &fid in &file_ids {
                let Some((_, unit)) = self.parsed_cache.get(&fid) else {
                    continue;
                };
                if unit.kind != FileKind::Api {
                    continue;
                }
                let src = &self.files[&fid].text;
                let ast = &unit.parsed.ast;
                let mut summary = ApiModuleSummary {
                    public_symbols: FxHashSet::default(),
                    declared_fns: FxHashSet::default(),
                    declared_impls: FxHashSet::default(),
                    structs: FxHashMap::default(),
                    interfaces: FxHashSet::default(),
                    fn_sigs: FxHashMap::default(),
                    specialize_bodies: Vec::new(),
                };

                let items = root_items(ast);
                for nid in items {
                    let idx = nid.index();
                    let name = ast.token_slice(src, ast.main_tokens[idx]).to_owned();
                    let span = node_span(ast, src, nid);
                    match ast.tags[idx] {
                        NodeTag::StructDecl => {
                            summary.public_symbols.insert(name.clone());
                            all_type_owners.insert(name.clone(), unit.package.clone());
                            let ms = ast.lhs[idx] as usize;
                            let item_flags = ast.extra_data[ms];
                            let attrs = ast.extra_slice(ast.extra_data[ms + 1], ast.extra_data[ms + 2]);
                            let derives = extract_derives(ast, src, attrs, &mut api_diags);
                            let deny_shared_cycles = has_deny_shared_cycles(ast, src, attrs);
                            if derives.iter().any(|d| d == "Copy") {
                                global_copy_types.insert(name.clone());
                            }
                            let fields_slice =
                                ast.extra_slice(ast.extra_data[ms + 5], ast.extra_data[ms + 6]);
                            let mut fields = Vec::new();
                            for &fraw in fields_slice {
                                let fnid = NodeId::new(fraw);
                                let fname = ast.token_slice(src, ast.main_tokens[fnid.index()]).to_owned();
                                let fty = lower_type_standalone(ast, src, NodeId::new(ast.rhs[fnid.index()]));
                                fields.push((fname, fty));
                            }
                            summary.structs.insert(
                                name,
                                StructInfo {
                                    fields,
                                    packed: item_flags & flags::HAS_PACKED != 0,
                                    stable_abi: (item_flags & flags::HAS_STABLE_ABI) != 0,
                                    deny_shared_cycles,
                                    derives,
                                    span,
                                },
                            );
                        }
                        NodeTag::EnumDecl => {
                            summary.public_symbols.insert(name.clone());
                            all_type_owners.insert(name.clone(), unit.package.clone());
                            let ms = ast.lhs[idx] as usize;
                            let attrs = ast.extra_slice(ast.extra_data[ms + 1], ast.extra_data[ms + 2]);
                            let derives = extract_derives(ast, src, attrs, &mut api_diags);
                            if derives.iter().any(|d| d == "Copy") {
                                global_copy_types.insert(name);
                            }
                        }
                        NodeTag::InterfaceDecl => {
                            summary.public_symbols.insert(name.clone());
                            summary.interfaces.insert(name.clone());
                            all_iface_owners.insert(name, unit.package.clone());
                        }
                        NodeTag::TypeAliasDecl | NodeTag::ConstDecl => {
                            summary.public_symbols.insert(name);
                        }
                        NodeTag::FnDecl => {
                            summary.public_symbols.insert(name.clone());
                            summary.declared_fns.insert(name.clone());
                            let ms = ast.lhs[idx] as usize;
                            let sig_node = NodeId::new(ast.extra_data[ms + 3]);
                            let body_node = NodeId::new(ast.extra_data[ms + 4]);
                            let sig = extract_fn_sig(ast, src, sig_node);
                            summary.fn_sigs.insert(name.clone(), sig.clone());
                            global_fn_sigs.insert(name.clone(), sig);
                            if body_node.is_valid() {
                                summary
                                    .specialize_bodies
                                    .push((name, fid, sig_node, body_node));
                            }
                        }
                        NodeTag::ImplDecl => {
                            let ms = ast.lhs[idx] as usize;
                            let iface_n = NodeId::new(ast.extra_data[ms + 5]);
                            let target_n = NodeId::new(ast.extra_data[ms + 6]);
                            let key = impl_signature_key(ast, src, iface_n, target_n);
                            summary.declared_impls.insert(key);
                            let members = ast.extra_slice(ast.extra_data[ms + 7], ast.extra_data[ms + 8]);
                            for &mraw in members {
                                let mn = NodeId::new(mraw);
                                if ast.tags[mn.index()] == NodeTag::FnDecl {
                                    let mname = ast.token_slice(src, ast.main_tokens[mn.index()]).to_owned();
                                    let mms = ast.lhs[mn.index()] as usize;
                                    let sig = extract_fn_sig(ast, src, NodeId::new(ast.extra_data[mms + 3]));
                                    summary.fn_sigs.insert(mname.clone(), sig.clone());
                                    global_fn_sigs.insert(mname, sig);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                api_modules.insert(unit.mod_path.clone(), summary);
            }

            // Pass 2b: Check `.arvel.api` imports, orphan rules, @derive(Copy), Shared[T] cycles, ConstExpr, Layouts, and ModuleApiHash!
            for &fid in &file_ids {
                let Some((_, unit)) = self.parsed_cache.get(&fid) else {
                    continue;
                };
                if unit.kind != FileKind::Api {
                    continue;
                }
                let src = self.files[&fid].text.clone();
                let ast = unit.parsed.ast.clone();
                let dur = self.files[&fid].durability;
                let mod_path = unit.mod_path.clone();
                let package = unit.package.clone();
                let zir_key = QueryKey::new(QueryKind::ParseZir, format!("zir:{}", fid.0));

                check_imports(&ast, &src, &api_modules, &mut api_diags);

                let mut item_keys: Vec<QueryKey> = Vec::new();
                let mut local_consts: FxHashMap<String, ConstVal> = FxHashMap::default();
                let mut local_layouts: FxHashMap<String, TypeLayout> = FxHashMap::default();

                // Check ConstDecl (`Value` unit)
                for nid in root_items(&ast) {
                    if ast.tags[nid.index()] == NodeTag::ConstDecl {
                        let cname = ast.token_slice(&src, ast.main_tokens[nid.index()]).to_owned();
                        let ms = ast.lhs[nid.index()] as usize;
                        let expr_node = NodeId::new(ast.extra_data[ms + 2]);
                        let mut visiting = FxHashSet::default();
                        visiting.insert(cname.clone());
                        let env = ConstEnv {
                            known_consts: &local_consts,
                            known_layouts: &global_layouts,
                            visiting,
                        };
                        let val = eval_const_expr(&ast, &src, expr_node, &env, &mut api_diags);
                        if let Some(v) = val {
                            local_consts.insert(cname.clone(), v);
                            let vbytes = v.to_bytes();
                            let vkey = QueryKey::new(QueryKind::Value, format!("{mod_path}::{cname}"));
                            let zk = zir_key.clone();
                            self.db.execute_query(vkey.clone(), dur, |db| {
                                let _ = db.source_text(fid);
                                let _ = zk;
                                let mut h = blake3::Hasher::new();
                                h.update(b"VALUE");
                                h.update(&vbytes);
                                (*h.finalize().as_bytes(), vbytes)
                            });
                            api_unit_count += 1;
                            item_keys.push(vkey);
                        }
                    }
                }

                // Check StructDecl (`Layout` + `Type` + `@derive(Copy)` + `W-MEM-001` Shared cycle lint)
                if let Some(summary) = api_modules.get(&mod_path) {
                    let mut struct_names: Vec<String> = summary.structs.keys().cloned().collect();
                    struct_names.sort();
                    for sname in struct_names {
                        let sinfo = &summary.structs[&sname];
                        if sinfo.derives.iter().any(|d| d == "Copy") {
                            for (fname, fty) in &sinfo.fields {
                                let is_copy = fty.is_copy_builtin()
                                    || matches!(fty, Ty::Named { name, .. } if global_copy_types.contains(name.rsplit("::").next().unwrap_or(name)));
                                if !is_copy {
                                    api_diags.push(
                                        DiagCode::EDrv001,
                                        sinfo.span,
                                        format!("cannot @derive(Copy) on '{sname}': field '{fname}' is non-Copy"),
                                    );
                                }
                            }
                        }

                        for (fname, fty) in &sinfo.fields {
                            if fty.contains_shared() && type_mentions_name(fty, &sname) {
                                let code = if sinfo.deny_shared_cycles {
                                    DiagCode::EMem010
                                } else {
                                    DiagCode::WMem001
                                };
                                api_diags.push(
                                    code,
                                    sinfo.span,
                                    format!("potential strong Shared[T] reference cycle in '{sname}.{fname}'; use Arena[T]/Handle[T] or Weak[T]"),
                                );
                            }
                        }

                        let mut field_layouts: Vec<TypeLayout> = sinfo
                            .fields
                            .iter()
                            .map(|(_, fty)| {
                                TypeLayout::builtin_layout(fty)
                                    .or_else(|| {
                                        if let Ty::Named { name, .. } = fty {
                                            let short = name.rsplit("::").next().unwrap_or(name);
                                            local_layouts.get(short).or_else(|| global_layouts.get(short)).copied()
                                        } else {
                                            None
                                        }
                                    })
                                    .unwrap_or(TypeLayout::new(8, 8))
                            })
                            .collect();
                        if sinfo.packed {
                            if sinfo.fields.is_empty() || sinfo.fields.iter().any(|(_, ty)| !matches!(ty,
                                Ty::U8 | Ty::I8 | Ty::U16 | Ty::I16 | Ty::U32 | Ty::I32 | Ty::U64 | Ty::I64)) {
                                api_diags.push(DiagCode::ESyn003, sinfo.span, "@packed requires fixed-width integer fields");
                            }
                            for field in &mut field_layouts { field.align = 1; }
                        }
                        let layout = TypeLayout::compute_struct(&field_layouts, sinfo.stable_abi);
                        local_layouts.insert(sname.clone(), layout);
                        global_layouts.insert(sname.clone(), layout);

                        // Compute concrete field byte offsets for M2/M3 `FieldExpr` & `arvel-abi`
                        let mut concrete_fields = Vec::with_capacity(sinfo.fields.len());
                        let mut cur_off: u64 = 0;
                        let mut order: Vec<usize> = (0..sinfo.fields.len()).collect();
                        if !sinfo.stable_abi {
                            order.sort_by(|&a, &b| field_layouts[b].align.cmp(&field_layouts[a].align));
                        }
                        for fi in order {
                            let fl = field_layouts[fi];
                            let al = fl.align.max(1);
                            cur_off = (cur_off + al - 1) & !(al - 1);
                            concrete_fields.push(StructFieldInfo {
                                name: sinfo.fields[fi].0.clone(),
                                ty: sinfo.fields[fi].1.clone(),
                                offset: cur_off,
                            });
                            cur_off = cur_off.saturating_add(fl.size);
                        }
                        global_structs.insert(
                            sname.clone(),
                            StructSummary {
                                fields: concrete_fields,
                                size: layout.size,
                                align: layout.align,
                                stable_abi: sinfo.stable_abi,
                            },
                        );

                        let lkey = QueryKey::new(QueryKind::Layout, format!("{mod_path}::{sname}"));
                        let mut lh = blake3::Hasher::new();
                        lh.update(b"LAYOUT");
                        lh.update(&[sinfo.stable_abi as u8]);
                        lh.update(&layout.size.to_le_bytes());
                        lh.update(&layout.align.to_le_bytes());
                        for fl in &field_layouts {
                            lh.update(&fl.size.to_le_bytes());
                            lh.update(&fl.align.to_le_bytes());
                        }
                        let lhash = *lh.finalize().as_bytes();
                        self.db.execute_query(lkey.clone(), dur, |db| {
                            let _ = db.source_text(fid);
                            (lhash, Vec::new())
                        });
                        api_unit_count += 1;
                        item_keys.push(lkey);

                        let tkey = QueryKey::new(QueryKind::Type, format!("{mod_path}::{sname}"));
                        let mut th = blake3::Hasher::new();
                        th.update(b"TYPE_STRUCT");
                        th.update(sname.as_bytes());
                        for (fnm, fty) in &sinfo.fields {
                            th.update(fnm.as_bytes());
                            th.update(&fty.structural_hash());
                        }
                        let thash = *th.finalize().as_bytes();
                        self.db.execute_query(tkey.clone(), dur, |db| {
                            let _ = db.source_text(fid);
                            (thash, Vec::new())
                        });
                        api_unit_count += 1;
                        item_keys.push(tkey);
                    }

                    // FnDecl `Type` units
                    let mut fn_names: Vec<String> = summary.fn_sigs.keys().cloned().collect();
                    fn_names.sort();
                    for fname in fn_names {
                        let sig = &summary.fn_sigs[&fname];
                        let fkey = QueryKey::new(QueryKind::Type, format!("{mod_path}::fn::{fname}"));
                        let mut fh = blake3::Hasher::new();
                        fh.update(b"TYPE_FN");
                        fh.update(fname.as_bytes());
                        fh.update(&[sig.is_yield as u8, sig.ret_is_inout as u8]);
                        for (m, pt) in &sig.params {
                            fh.update(&m.to_le_bytes());
                            fh.update(&pt.structural_hash());
                        }
                        fh.update(&sig.ret_ty.structural_hash());
                        let fhash = *fh.finalize().as_bytes();
                        self.db.execute_query(fkey.clone(), dur, |db| {
                            let _ = db.source_text(fid);
                            (fhash, Vec::new())
                        });
                        api_unit_count += 1;
                        item_keys.push(fkey);
                    }

                    // Isolated Release-only SpecBodyHash (NEVER added to item_keys / ModuleApiHash!)
                    for (sname, sfid, _, sbody) in &summary.specialize_bodies {
                        let skey = QueryKey::new(QueryKind::SpecBodyHash, format!("{mod_path}::{sname}"));
                        let shash = *blake3::hash(format!("{sname}:{}", sbody.0).as_bytes()).as_bytes();
                        let target_fid = *sfid;
                        self.db.execute_query(skey, dur, |db| {
                            let _ = db.source_text(target_fid);
                            (shash, Vec::new())
                        });
                        api_unit_count += 1;
                    }
                }

                // Check strict local orphan rules (E-MOD-003) on all `.arvel.api` ImplDecls
                let mut seen_impls: FxHashSet<String> = FxHashSet::default();
                for nid in root_items(&ast) {
                    if ast.tags[nid.index()] == NodeTag::ImplDecl {
                        let ms = ast.lhs[nid.index()] as usize;
                        let iface_n = NodeId::new(ast.extra_data[ms + 5]);
                        let target_n = NodeId::new(ast.extra_data[ms + 6]);
                        let span = node_span(&ast, &src, nid);
                        let key = impl_signature_key(&ast, &src, iface_n, target_n);
                        if !seen_impls.insert(key.clone()) {
                            api_diags.push(
                                DiagCode::EMod003,
                                span,
                                format!("overlapping/duplicate impl declaration '{key}'"),
                            );
                        }
                        if iface_n.is_valid() {
                            let iface_name = ast.token_slice(&src, ast.main_tokens[iface_n.index()]);
                            let target_name = ast.token_slice(&src, ast.main_tokens[target_n.index()]);
                            let iface_local = all_iface_owners.get(iface_name).is_some_and(|p| p == &package);
                            let target_local = all_type_owners.get(target_name).is_some_and(|p| p == &package);
                            if !iface_local && !target_local {
                                api_diags.push(
                                    DiagCode::EMod003,
                                    span,
                                    format!(
                                        "orphan impl violation: neither interface '{iface_name}' nor target type '{target_name}' is defined in package '{package}'"
                                    ),
                                );
                            }
                        }
                    }
                }

                let api_hash = self.db.compute_module_api_hash(fid, &mod_path, &item_keys, &[]);
                api_unit_count += 1;
                module_api_hashes.insert(mod_path, api_hash);
            }

            self.api_state = CachedApiState {
                valid: true,
                api_modules,
                global_fn_sigs,
                global_structs,
                global_copy_types,
                module_api_hashes,
                api_diags,
                cached_api_unit_count: api_unit_count,
            };
        } else {
            // Zero `.arvel.api` files changed -> O(1) ApiModuleSummary cache hit across all modules!
            self.db.stats.cache_hits += self.api_state.cached_api_unit_count;
        }

        if !self.api_state.api_diags.is_empty() {
            diags.extend(self.api_state.api_diags.clone());
        }

        // Phase 3: Check `.arvel.impl` firewall rules ONLY for changed impl files (or all if API changed)!
        for &fid in &file_ids {
            let Some((src_hash, unit)) = self.parsed_cache.get(&fid) else {
                continue;
            };
            if unit.kind != FileKind::Impl {
                continue;
            }
            let needs_reindex = api_recomputed
                || self
                    .impl_cache
                    .get(&fid)
                    .is_none_or(|e| e.src_hash != *src_hash);
            if !needs_reindex {
                continue;
            }
            changed_impl_files.insert(fid);
            let src = &self.files[&fid].text;
            let ast = &unit.parsed.ast;
            let mut file_diags = DiagBag::new();
            check_imports(ast, src, &self.api_state.api_modules, &mut file_diags);

            let owner_api = self.api_state.api_modules.get(&unit.mod_path);
            let mut priv_set = FxHashSet::default();
            let mut file_body_tasks = Vec::new();

            for (pos, nid) in root_items(ast).into_iter().enumerate() {
                let idx = nid.index();
                let name = ast.token_slice(src, ast.main_tokens[idx]).to_owned();
                let span = node_span(ast, src, nid);
                match ast.tags[idx] {
                    NodeTag::FnDecl => {
                        let ms = ast.lhs[idx] as usize;
                        let item_flags = ast.extra_data[ms];
                        let sig_node = NodeId::new(ast.extra_data[ms + 3]);
                        let body_node = NodeId::new(ast.extra_data[ms + 4]);
                        let is_priv = (item_flags & flags::VIS_PRIV) != 0;
                        if is_priv {
                            priv_set.insert(name.clone());
                        } else if let Some(api) = owner_api
                            && !api.declared_fns.contains(&name)
                        {
                            file_diags.push(
                                DiagCode::EMod007,
                                span,
                                format!(
                                    "un-prefixed fn '{name}' in '.arvel.impl' has no matching declaration in owning '.arvel.api' (prefix with 'priv' for file-local helpers)"
                                ),
                            );
                        }
                        let sig_flags = ast.extra_data[ast.lhs[sig_node.index()] as usize];
                        let is_yield = (sig_flags & flags::FN_YIELD) != 0;
                        let no_rc = (item_flags & flags::HAS_NO_RC) != 0;
                        let decl_hash = unit
                            .zir
                            .decl_digests
                            .get(pos)
                            .map(|d| d.semantic_blake3)
                            .unwrap_or(unit.zir.semantic_blake3);
                        file_body_tasks.push(BodyTask {
                            fid,
                            bkey: QueryKey::new(QueryKind::Body, format!("{}::{name}", unit.mod_path)),
                            sig_node,
                            body_node,
                            no_rc,
                            is_yield,
                            decl_hash,
                        });
                    }
                    NodeTag::ImplDecl => {
                        let ms = ast.lhs[idx] as usize;
                        let item_flags = ast.extra_data[ms];
                        let iface_n = NodeId::new(ast.extra_data[ms + 5]);
                        let target_n = NodeId::new(ast.extra_data[ms + 6]);
                        let is_priv = (item_flags & flags::VIS_PRIV) != 0;
                        if !is_priv
                            && let Some(api) = owner_api
                        {
                            let key = impl_signature_key(ast, src, iface_n, target_n);
                            if !api.declared_impls.contains(&key) {
                                file_diags.push(
                                    DiagCode::EMod007,
                                    span,
                                    format!("un-prefixed impl '{key}' in '.arvel.impl' has no matching header in owning '.arvel.api'"),
                                );
                            }
                        }
                        let members = ast.extra_slice(ast.extra_data[ms + 7], ast.extra_data[ms + 8]);
                        for &mraw in members {
                            let mn = NodeId::new(mraw);
                            if ast.tags[mn.index()] == NodeTag::FnDecl {
                                let mname = ast.token_slice(src, ast.main_tokens[mn.index()]).to_owned();
                                let mms = ast.lhs[mn.index()] as usize;
                                let mflags = ast.extra_data[mms];
                                let sig_node = NodeId::new(ast.extra_data[mms + 3]);
                                let body_node = NodeId::new(ast.extra_data[mms + 4]);
                                let sig_flags = ast.extra_data[ast.lhs[sig_node.index()] as usize];
                                let is_yield = (sig_flags & flags::FN_YIELD) != 0;
                                let no_rc = (mflags & flags::HAS_NO_RC) != 0;
                                let decl_hash = unit
                                    .zir
                                    .decl_digests
                                    .get(pos)
                                    .map(|d| d.semantic_blake3)
                                    .unwrap_or(unit.zir.semantic_blake3);
                                file_body_tasks.push(BodyTask {
                                    fid,
                                    bkey: QueryKey::new(QueryKind::Body, format!("{}::{name}::{mname}", unit.mod_path)),
                                    sig_node,
                                    body_node,
                                    no_rc,
                                    is_yield,
                                    decl_hash,
                                });
                            }
                        }
                    }
                    NodeTag::StructDecl | NodeTag::EnumDecl | NodeTag::ConstDecl | NodeTag::TypeAliasDecl => {
                        priv_set.insert(name);
                    }
                    _ => {}
                }
            }

            self.impl_cache.insert(
                fid,
                ImplFileCacheEntry {
                    src_hash: *src_hash,
                    mod_path: unit.mod_path.clone(),
                    body_tasks: file_body_tasks,
                    priv_symbols: priv_set,
                    diags: file_diags,
                },
            );
        }

        // Collect cached impl firewall diagnostics
        for &fid in &file_ids {
            if let Some(entry) = self.impl_cache.get(&fid)
                && !entry.diags.is_empty()
            {
                diags.extend(entry.diags.clone());
            }
        }

        // Check E-MOD-006 ONLY for modules where API or matching impl changed!
        if api_recomputed || !changed_impl_files.is_empty() {
            let changed_mods: FxHashSet<&str> = changed_impl_files
                .iter()
                .filter_map(|fid| self.impl_cache.get(fid).map(|e| e.mod_path.as_str()))
                .collect();
            for (mod_path, api) in &self.api_state.api_modules {
                if api.specialize_bodies.is_empty() {
                    continue;
                }
                if !api_recomputed && !changed_mods.contains(mod_path.as_str()) {
                    continue;
                }
                let mut privs: FxHashSet<&str> = FxHashSet::default();
                for entry in self.impl_cache.values() {
                    if &entry.mod_path == mod_path {
                        for p in &entry.priv_symbols {
                            privs.insert(p.as_str());
                        }
                    }
                }
                if privs.is_empty() {
                    continue;
                }
                for (fname, sfid, _, sbody) in &api.specialize_bodies {
                    if let Some((_, u)) = self.parsed_cache.get(sfid) {
                        let src = &self.files[sfid].text;
                        let ast = &u.parsed.ast;
                        for idx in 0..ast.node_count() {
                            if ast.tags[idx] == NodeTag::IdentExpr {
                                let ident = ast.token_slice(src, ast.main_tokens[idx]);
                                if privs.contains(ident) {
                                    diags.push(
                                        DiagCode::EMod006,
                                        node_span(ast, src, NodeId::new(idx as u32)),
                                        format!(
                                            "'@specialize' body '{fname}' in '.arvel.api' cannot reference 'priv' declaration '{ident}' from '.arvel.impl'"
                                        ),
                                    );
                                }
                            }
                        }
                        let _ = sbody;
                    }
                }
            }
        }

        // Phase 4: Execute strict leaf `Body` queries with incremental backdating + Rayon parallelism!
        let mut bodies_to_run: Vec<BodyTask> = Vec::new();
        for &fid in &file_ids {
            let Some(entry) = self.impl_cache.get(&fid) else {
                continue;
            };
            if !api_recomputed && !changed_impl_files.contains(&fid) {
                // Unchanged `.arvel.impl` file with unchanged API -> O(1) cache hit for all its Body units!
                self.db.stats.cache_hits += entry.body_tasks.len();
                continue;
            }
            let dur = self.files[&fid].durability;
            for task in &entry.body_tasks {
                let backdated_before = self.db.stats.backdated;
                let mut ran_query = false;
                self.db.execute_query(task.bkey.clone(), dur, |db| {
                    let _ = db.source_text(task.fid);
                    ran_query = true;
                    (task.decl_hash, Vec::new())
                });
                let was_backdated = self.db.stats.backdated > backdated_before;
                if ran_query && !was_backdated {
                    bodies_to_run.push(task.clone());
                }
            }
        }

        let total_bodies_checked = bodies_to_run.len();
        let body_diags: Vec<DiagBag> = bodies_to_run
            .par_iter()
            .map(|task| {
                let (_, unit) = &self.parsed_cache[&task.fid];
                let src = &self.files[&task.fid].text;
                let ast = &unit.parsed.ast;
                let mut checker = BodyChecker::new(
                    ast,
                    src,
                    &self.api_state.global_fn_sigs,
                    &self.api_state.global_structs,
                    &self.api_state.global_copy_types,
                    task.no_rc,
                    task.is_yield,
                );
                // Bind parameters from FnSig
                let sms = ast.lhs[task.sig_node.index()] as usize;
                let ps = ast.extra_data[sms + 3];
                let pl = ast.extra_data[sms + 4];
                for &praw in ast.extra_slice(ps, pl) {
                    let pn = NodeId::new(praw);
                    let pname = ast.token_slice(src, ast.main_tokens[pn.index()]).to_owned();
                    let pmode = ast.lhs[pn.index()];
                    let pty = checker.lower_type_node(NodeId::new(ast.rhs[pn.index()]));
                    checker.add_param(pname, pmode, pty, node_span(ast, src, pn));
                }
                checker.check_body(task.body_node);
                checker.diags
            })
            .collect();

        for bd in body_diags {
            diags.extend(bd);
        }

        CheckReport {
            diags,
            stats: self.db.stats.clone(),
            module_api_hashes: self.api_state.module_api_hashes.clone(),
            total_files: self.files.len(),
            total_bodies_checked,
        }
    }
}

fn root_items(ast: &Ast) -> Vec<NodeId> {
    if !ast.root.is_valid() {
        return Vec::new();
    }
    let meta_s = ast.lhs[ast.root.index()] as usize;
    if meta_s + 5 > ast.extra_data.len() {
        return Vec::new();
    }
    let itm_s = ast.extra_data[meta_s + 3];
    let itm_l = ast.extra_data[meta_s + 4];
    ast.extra_slice(itm_s, itm_l)
        .iter()
        .map(|&n| NodeId::new(n))
        .collect()
}

fn root_imports(ast: &Ast) -> Vec<NodeId> {
    if !ast.root.is_valid() {
        return Vec::new();
    }
    let meta_s = ast.lhs[ast.root.index()] as usize;
    if meta_s + 5 > ast.extra_data.len() {
        return Vec::new();
    }
    let imp_s = ast.extra_data[meta_s + 1];
    let imp_l = ast.extra_data[meta_s + 2];
    ast.extra_slice(imp_s, imp_l)
        .iter()
        .map(|&n| NodeId::new(n))
        .collect()
}

fn extract_module_path(ast: &Ast, src: &str) -> String {
    if !ast.root.is_valid() {
        return String::new();
    }
    let meta_s = ast.lhs[ast.root.index()] as usize;
    if meta_s >= ast.extra_data.len() {
        return String::new();
    }
    let mp = NodeId::new(ast.extra_data[meta_s]);
    if !mp.is_valid() {
        return String::new();
    }
    let segs = ast.extra_slice(ast.lhs[mp.index()], ast.rhs[mp.index()]);
    segs.iter()
        .map(|&t| ast.token_slice(src, TokenId::new(t)))
        .collect::<Vec<_>>()
        .join("::")
}

fn node_span(ast: &Ast, src: &str, node: NodeId) -> Span {
    let tok = ast.main_tokens[node.index()];
    let (s, e) = ast.tokens.byte_range(src, tok);
    Span::new(ast.file, s, e.max(s + 1))
}

fn has_deny_shared_cycles(ast: &Ast, src: &str, attrs: &[u32]) -> bool {
    for &araw in attrs {
        let an = NodeId::new(araw);
        if ast.token_slice(src, ast.main_tokens[an.index()]) == "deny" {
            let args = ast.extra_slice(ast.lhs[an.index()], ast.rhs[an.index()]);
            for &arg_raw in args {
                let arg_n = NodeId::new(arg_raw);
                let lhs = NodeId::new(ast.lhs[arg_n.index()]);
                if ast.token_slice(src, ast.main_tokens[lhs.index()]) == "shared_cycles" {
                    return true;
                }
            }
        }
    }
    false
}

fn extract_derives(ast: &Ast, src: &str, attrs: &[u32], diags: &mut DiagBag) -> Vec<String> {
    let mut out = Vec::new();
    for &araw in attrs {
        let an = NodeId::new(araw);
        if ast.token_slice(src, ast.main_tokens[an.index()]) == "derive" {
            let args = ast.extra_slice(ast.lhs[an.index()], ast.rhs[an.index()]);
            for &arg_raw in args {
                let arg_n = NodeId::new(arg_raw);
                let lhs = NodeId::new(ast.lhs[arg_n.index()]);
                let dname = ast.token_slice(src, ast.main_tokens[lhs.index()]);
                if !VALID_DERIVES.contains(&dname) {
                    diags.push(
                        DiagCode::EDrv002,
                        node_span(ast, src, lhs),
                        format!("unknown @derive interface '{dname}' (supported in V0: Eq, Hash, Debug, Clone, Copy)"),
                    );
                } else {
                    out.push(dname.to_owned());
                }
            }
        }
    }
    out
}

fn check_imports(
    ast: &Ast,
    src: &str,
    api_modules: &FxHashMap<String, ApiModuleSummary>,
    diags: &mut DiagBag,
) {
    let mut bound_names: FxHashSet<String> = FxHashSet::default();
    for imp in root_imports(ast) {
        let ms = ast.lhs[imp.index()] as usize;
        let ps = ast.extra_data[ms];
        let pl = ast.extra_data[ms + 1];
        let alias = TokenId::new(ast.extra_data[ms + 2]);
        let is_ = ast.extra_data[ms + 3];
        let il = ast.extra_data[ms + 4];
        let path = ast
            .extra_slice(ps, pl)
            .iter()
            .map(|&t| ast.token_slice(src, TokenId::new(t)))
            .collect::<Vec<_>>()
            .join("::");
        let span = node_span(ast, src, imp);

        if il == 0 {
            let bind = if alias.is_valid() {
                ast.token_slice(src, alias).to_owned()
            } else {
                path.rsplit("::").next().unwrap_or(&path).to_owned()
            };
            if !bound_names.insert(bind.clone()) {
                diags.push(
                    DiagCode::ERes001,
                    span,
                    format!("duplicate imported binding '{bind}' (imports never silently shadow)"),
                );
            }
        } else {
            for &iraw in ast.extra_slice(is_, il) {
                let item_n = NodeId::new(iraw);
                let sym = ast.token_slice(src, ast.main_tokens[item_n.index()]);
                let ialias = TokenId::new(ast.lhs[item_n.index()]);
                let bind = if ialias.is_valid() {
                    ast.token_slice(src, ialias).to_owned()
                } else {
                    sym.to_owned()
                };
                if !bound_names.insert(bind.clone()) {
                    diags.push(
                        DiagCode::ERes001,
                        node_span(ast, src, item_n),
                        format!("duplicate imported binding '{bind}'"),
                    );
                }
                if let Some(target_mod) = api_modules.get(&path)
                    && !target_mod.public_symbols.contains(sym)
                {
                    diags.push(
                        DiagCode::EMod001,
                        node_span(ast, src, item_n),
                        format!(
                            "cannot import '.arvel.impl' unit or private symbol '{sym}' from '{path}'; cross-module imports must traverse '.arvel.api'"
                        ),
                    );
                }
            }
        }
    }
}

fn impl_signature_key(ast: &Ast, src: &str, iface: NodeId, target: NodeId) -> String {
    let t = ast.token_slice(src, ast.main_tokens[target.index()]);
    if iface.is_valid() {
        let i = ast.token_slice(src, ast.main_tokens[iface.index()]);
        format!("{i} for {t}")
    } else {
        t.to_owned()
    }
}

fn extract_fn_sig(ast: &Ast, src: &str, sig_node: NodeId) -> FnSigSummary {
    let ms = ast.lhs[sig_node.index()] as usize;
    let fn_flags = ast.extra_data[ms];
    let ps = ast.extra_data[ms + 3];
    let pl = ast.extra_data[ms + 4];
    let ret_node = NodeId::new(ast.extra_data[ms + 5]);
    let params = ast
        .extra_slice(ps, pl)
        .iter()
        .map(|&praw| {
            let pn = NodeId::new(praw);
            let mode = ast.lhs[pn.index()];
            let ty = lower_type_standalone(ast, src, NodeId::new(ast.rhs[pn.index()]));
            (mode, ty)
        })
        .collect();
    let ret_ty = if ret_node.is_valid() {
        lower_type_standalone(ast, src, ret_node)
    } else {
        Ty::Unit
    };
    FnSigSummary {
        is_yield: (fn_flags & flags::FN_YIELD) != 0,
        ret_is_inout: (fn_flags & flags::RET_INOUT) != 0,
        params,
        ret_ty,
    }
}

fn lower_type_standalone(ast: &Ast, src: &str, node: NodeId) -> Ty {
    if !node.is_valid() {
        return Ty::Error;
    }
    let idx = node.index();
    match ast.tags[idx] {
        NodeTag::TypePath => {
            let ms = ast.lhs[idx] as usize;
            let ss = ast.extra_data[ms];
            let sl = ast.extra_data[ms + 1];
            let as_ = ast.extra_data[ms + 2];
            let al = ast.extra_data[ms + 3];
            let segs: Vec<&str> = ast
                .extra_slice(ss, sl)
                .iter()
                .map(|&t| ast.token_slice(src, TokenId::new(t)))
                .collect();
            let full = segs.join("::");
            if al == 0
                && let Some(p) = Ty::from_primitive_name(&full)
            {
                return p;
            }
            let args = ast
                .extra_slice(as_, al)
                .iter()
                .map(|&a| lower_type_standalone(ast, src, NodeId::new(a)))
                .collect();
            Ty::Named { name: full, args }
        }
        NodeTag::TypeTuple => {
            let es = ast.extra_slice(ast.lhs[idx], ast.rhs[idx]);
            if es.is_empty() {
                Ty::Unit
            } else {
                Ty::Tuple(es.iter().map(|&e| lower_type_standalone(ast, src, NodeId::new(e))).collect())
            }
        }
        NodeTag::TypeArray => Ty::Array(Box::new(lower_type_standalone(ast, src, NodeId::new(ast.lhs[idx]))), 0),
        NodeTag::TypeRawPtr => Ty::RawPtr {
            is_mut: ast.lhs[idx] != 0,
            inner: Box::new(lower_type_standalone(ast, src, NodeId::new(ast.rhs[idx]))),
        },
        _ => Ty::Error,
    }
}

fn type_mentions_name(ty: &Ty, target: &str) -> bool {
    match ty {
        Ty::Named { name, args } => {
            name.rsplit("::").next().unwrap_or(name) == target
                || args.iter().any(|a| type_mentions_name(a, target))
        }
        Ty::Tuple(es) => es.iter().any(|e| type_mentions_name(e, target)),
        Ty::Array(e, _) => type_mentions_name(e, target),
        _ => false,
    }
}
