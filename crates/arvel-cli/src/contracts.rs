use arvel_abi::{CanonFn, CanonModule, CanonOp};
use arvel_base::NodeId;
use arvel_syntax::{Ast, NodeTag};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

mod machine;

#[derive(Default)]
pub(crate) struct Contracts {
    effects: BTreeMap<&'static str, Vec<String>>,
    frames: BTreeMap<String, u64>,
    stacks: BTreeMap<String, u64>,
    vector: Vec<String>,
}

impl Contracts {
    // Use parsed attributes, never strings in comments or function bodies.
    // API and implementation requirements accumulate on the same ABI symbol.
    pub fn collect(&mut self, ast: &Ast, src: &str, items: &[NodeId]) -> Result<(), String> {
        let mut owners = FxHashMap::default();
        for &item in items {
            if ast.tag(item) != NodeTag::FnDecl {
                continue;
            }
            let ms = ast.lhs[item.index()] as usize;
            for &attr in ast.extra_slice(ast.extra_data[ms + 1], ast.extra_data[ms + 2]) {
                owners.insert(attr as usize, item);
            }
        }
        for (i, &tag) in ast.tags.iter().enumerate() {
            if tag != NodeTag::Attr {
                continue;
            }
            let kind = match ast.token_slice(src, ast.main_tokens[i]) {
                "no_alloc" => "@no_alloc",
                "no_block" => "@no_block",
                "no_hidden_copy" => "@no_hidden_copy",
                "max_frame" => "@max_frame",
                "require_vectorization" => "@require_vectorization",
                "max_stack" => "@max_stack",
                _ => continue,
            };
            let item = owners
                .get(&i)
                .ok_or_else(|| format!("{kind} requires a top-level function"))?;
            let source = ast.token_slice(src, ast.main_tokens[item.index()]);
            let name = if source == "main" {
                "arvel_user_main"
            } else {
                source
            }
            .to_owned();
            let args = ast.extra_slice(ast.lhs[i], ast.rhs[i]);
            if matches!(kind, "@max_frame" | "@max_stack") {
                let invalid =
                    || format!("{kind} on {source} requires one nonnegative decimal byte count");
                let &[raw] = args else {
                    return Err(invalid());
                };
                let arg = NodeId::new(raw).index();
                let value = NodeId::new(ast.lhs[arg]);
                if NodeId::new(ast.rhs[arg]).is_valid()
                    || !value.is_valid()
                    || ast.tag(value) != NodeTag::LitInt
                {
                    return Err(invalid());
                }
                let limit = ast
                    .token_slice(src, ast.main_tokens[value.index()])
                    .parse::<u64>()
                    .map_err(|_| invalid())?;
                let limits = if kind == "@max_frame" {
                    &mut self.frames
                } else {
                    &mut self.stacks
                };
                limits
                    .entry(name)
                    .and_modify(|v| *v = (*v).min(limit))
                    .or_insert(limit);
            } else if !args.is_empty() {
                return Err(format!("{kind} on {source} takes no arguments"));
            } else if kind == "@require_vectorization" {
                self.vector.push(name);
            } else {
                self.effects.entry(kind).or_default().push(name);
            }
        }
        Ok(())
    }

    pub fn check(
        &self,
        modules: &[(String, CanonModule)],
        exports: &[String],
    ) -> Result<(), String> {
        for (&flag, roots) in &self.effects {
            check_kernel_effects(modules, exports, roots, Scope::Attribute(flag))?;
        }
        for name in self
            .frames
            .keys()
            .chain(self.stacks.keys())
            .chain(&self.vector)
        {
            let count = modules
                .iter()
                .flat_map(|(_, m)| &m.functions)
                .filter(|f| &f.name == name)
                .count();
            if count != 1 {
                return Err(format!(
                    "{name}: machine contract needs exactly one lowered definition, found {count}"
                ));
            }
        }
        Ok(())
    }

    pub fn needs_machine_data(&self) -> bool {
        !self.frames.is_empty() || !self.stacks.is_empty() || !self.vector.is_empty()
    }
}

pub(crate) enum Scope {
    Library(bool),
    Attribute(&'static str),
}

fn has_sret(f: &CanonFn) -> bool {
    f.params.first().is_some_and(|(name, _)| name == "__sret")
}

// By default check every lowered body. Scoped checks use the library's export
// list and follow direct calls, including private helpers and specializations.
pub(crate) fn check_kernel_effects(
    modules: &[(String, CanonModule)],
    exports: &[String],
    roots: &[String],
    scope: Scope,
) -> Result<(), String> {
    let (flag, no_block, no_copy) = match scope {
        Scope::Library(false) => ("--no-alloc", false, false),
        Scope::Library(true) => ("--no-block", true, false),
        Scope::Attribute(kind) => (kind, kind == "@no_block", kind == "@no_hidden_copy"),
    };
    let annotated = matches!(scope, Scope::Attribute(_));
    let mut matched = FxHashSet::default();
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
            if f.is_exported
                && (annotated || exports.binary_search(&f.name).is_ok())
                && public.insert(f.name.as_str(), id).is_some()
            {
                return Err(format!("{flag}: ambiguous export {}", f.name));
            }
            if (!annotated && roots.is_empty()) || (annotated && roots.contains(&f.name)) {
                matched.insert(f.name.as_str());
                queue.push_back(id);
                parents.insert(id, None);
            }
        }
    }
    for name in roots {
        if annotated {
            if !matched.contains(name.as_str()) {
                return Err(format!("{flag}: {name} has no lowered definition"));
            }
            continue;
        }
        let Some(&id) = public.get(name.as_str()) else {
            return Err(format!(
                "{flag}: --effect-root {name} is not a defined library export"
            ));
        };
        if parents.insert(id, None).is_none() {
            queue.push_back(id);
        }
    }
    // Mark on enqueue to terminate on cycles and retain a shortest diagnostic path.
    while let Some(id @ (m, i)) = queue.pop_front() {
        let f = &modules[m].1.functions[i];
        let failure = |id: (usize, usize), parents: &FxHashMap<_, _>, reason: &str| {
            let mut path = Vec::new();
            let mut cursor = Some(id);
            while let Some(node @ (pkg, index)) = cursor {
                let (name, module) = &modules[pkg];
                path.push(format!("{}::{}", name, module.functions[index].name));
                cursor = parents[&node];
            }
            format!(
                "{flag}: {} cannot certify {reason}",
                path.into_iter().rev().collect::<Vec<_>>().join(" -> ")
            )
        };
        if no_copy && has_sret(f) {
            return Err(failure(id, &parents, "implicit aggregate return copy"));
        }
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let CanonOp::Call { callee, .. } = &inst.op {
                let name = callee.as_str();
                if let Some(&target) = local.get(&(m, name)).or_else(|| public.get(name)) {
                    if let std::collections::hash_map::Entry::Vacant(entry) = parents.entry(target)
                    {
                        entry.insert(Some(id));
                        queue.push_back(target);
                    }
                    continue;
                }
            }
            let reason = match &inst.op {
                CanonOp::ArenaInsert { .. } if no_copy => "arena element copy",
                CanonOp::ArenaNew { .. } if no_copy => continue,
                CanonOp::ArenaNew { .. } | CanonOp::ArenaInsert { .. } => {
                    "arena allocation or growth"
                }
                CanonOp::ArenaDrop { .. }
                | CanonOp::ArenaPin { .. }
                | CanonOp::ArenaRemove { .. }
                | CanonOp::ArenaGetChecked { .. }
                | CanonOp::ArenaGetPinned { .. }
                | CanonOp::ArenaContains { .. }
                | CanonOp::AtomicLoad { .. }
                | CanonOp::AtomicStore { .. }
                | CanonOp::Fence { .. }
                    if no_block =>
                {
                    "unclassified arena or synchronization operation"
                }
                CanonOp::Call { callee, .. } => match callee.as_str() {
                    // Generated field operations use a single unaligned access.
                    name if name.starts_with("arvel.packed.load.") || name.starts_with("arvel.packed.store.") => continue,
                    "rt_shared_add64" | "rt_shared_read64" if !no_block => continue,
                    "rt_popcount64"
                    | "rt_ctz64"
                    | "rt_load_u64_le"
                    | "rt_load_u32"
                    | "rt_store_u32"
                    | "rt_store_u64_le"
                    | "rt_lshr64"
                    | "pal_memcpy"
                    | "rt_volatile_read64"
                    | "rt_volatile_write64"
                    | "rt_mmio_read32"
                    | "rt_mmio_read8"
                    | "rt_mmio_write8"
                    | "rt_mmio_write32"
                    | "rt_io_fence"
                    | "rt_cpu_relax"
                    | "pal_load_u8"
                    | "rt_f32_mul"
                    | "rt_f32_add"
                    | "rt_store_i64"
                    | "simd_popcount512_blocks"
                    | "simd_q4_q8_dot_blocks"
                    | "simd_q4_panel8"
                    | "simd_u8x32_match"
                    | "simd_u8x32_eq_mask"
                    | "simd_f32_dot32_blocks" => continue,
                    name if arvel_abi::canon_ir::slice_intrinsic(name).is_some() => continue,
                    name => name,
                },
                _ => continue,
            };
            return Err(failure(id, &parents, reason));
        }
    }
    Ok(())
}

#[cfg(test)]
mod effect_tests {
    use super::*;
    use arvel_abi::{CanonBlock, CanonInst, CanonTy};

    fn function(name: &str, callees: &[&str]) -> CanonFn {
        let insts = callees
            .iter()
            .enumerate()
            .map(|(i, name)| CanonInst {
                id: i as u32,
                ty: CanonTy::Void,
                op: CanonOp::Call {
                    callee: (*name).into(),
                    args: vec![],
                },
            })
            .collect();
        CanonFn {
            name: name.into(),
            params: vec![],
            ret_ty: CanonTy::Void,
            blocks: vec![CanonBlock { id: 0, insts }],
            is_exported: true,
        }
    }

    #[test]
    fn recursive_cross_package_effects_check_all_reachable_edges() {
        let mut modules = vec![
            (
                "entry".into(),
                CanonModule {
                    functions: vec![
                        function("run", &["work"]),
                        function("other", &["pal_alloc"]),
                    ],
                    ..Default::default()
                },
            ),
            (
                "helpers".into(),
                CanonModule {
                    functions: vec![function("work", &["run"])],
                    ..Default::default()
                },
            ),
        ];
        let exports = ["other".into(), "run".into(), "work".into()];
        let roots = ["run".into()];
        check_kernel_effects(&modules, &exports, &roots, Scope::Library(true)).unwrap();
        modules[1].1.functions[0] = function("work", &["run", "pal_unknown_effect"]);
        let err =
            check_kernel_effects(&modules, &exports, &roots, Scope::Library(false)).unwrap_err();
        assert!(
            err.contains("entry::run -> helpers::work cannot certify pal_unknown_effect"),
            "{err}"
        );
        modules[1].1.functions[0].is_exported = false;
        let err =
            check_kernel_effects(&modules, &exports, &roots, Scope::Library(false)).unwrap_err();
        assert!(err.contains("entry::run cannot certify work"), "{err}");
    }
}
