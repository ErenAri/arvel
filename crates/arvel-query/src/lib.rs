//! 4-Unit (Layout, Type, Value, strict leaf Body) Salsa Red-Green incremental query engine
//! with durability tiers, early-cutoff BLAKE3 backdating, Cloud Shake constructive trace keys,
//! ModuleApiHash (explicitly excluding isolated SpecBodyHash), and hard INV-06 Body-leaf assertion.

use arvel_base::FileId;
use rustc_hash::FxHashMap;
use std::cell::RefCell;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Revision(pub u64);

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Durability {
    Low = 0,    // Workspace .arvel.impl
    Medium = 1, // Workspace .arvel.api
    High = 2,   // Core prelude / stdlib / frozen deps
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum QueryKind {
    SourceFile,
    ParseZir,
    Layout,
    Type,
    Value,
    ModuleApiHash,
    SpecBodyHash,
    Body,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QueryKey {
    pub kind: QueryKind,
    pub id: String,
}

impl QueryKey {
    pub fn new(kind: QueryKind, id: impl Into<String>) -> Self {
        Self {
            kind,
            id: id.into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InvalidationStats {
    pub parse_zir: usize,
    pub layout: usize,
    pub ty: usize,
    pub value: usize,
    pub module_api_hash: usize,
    pub spec_body_hash: usize,
    pub body: usize,
    pub backdated: usize,
    pub cache_hits: usize,
}

impl InvalidationStats {
    pub fn record_recompute(&mut self, kind: QueryKind) {
        match kind {
            QueryKind::ParseZir => self.parse_zir += 1,
            QueryKind::Layout => self.layout += 1,
            QueryKind::Type => self.ty += 1,
            QueryKind::Value => self.value += 1,
            QueryKind::ModuleApiHash => self.module_api_hash += 1,
            QueryKind::SpecBodyHash => self.spec_body_hash += 1,
            QueryKind::Body => self.body += 1,
            QueryKind::SourceFile => {}
        }
    }
}

/// Cloud Shake constructive trace for remote/CI artifact caching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstructiveTrace {
    pub primary_key: [u8; 32],
    pub dep_hashes: Vec<(QueryKey, [u8; 32])>,
    pub output_blake3: [u8; 32],
}

#[derive(Clone, Debug)]
struct MemoCell {
    value_blake3: [u8; 32],
    payload: Vec<u8>,
    changed_at: Revision,
    verified_at: Revision,
    durability: Durability,
    deps: Vec<QueryKey>,
}

thread_local! {
    static ACTIVE_STACK: RefCell<Vec<(QueryKind, Vec<QueryKey>)>> = const { RefCell::new(Vec::new()) };
}

/// Hard runtime assertion enforcing INV-06 / RL-1:
/// Function `Body` units MUST be strict leaf nodes in the compiler dependency graph.
pub fn assert_body_leaf_invariant(target: QueryKind) {
    if target != QueryKind::Body {
        return;
    }
    ACTIVE_STACK.with(|st| {
        let frames = st.borrow();
        for (caller_kind, _) in frames.iter() {
            assert!(
                !matches!(
                    caller_kind,
                    QueryKind::Layout
                        | QueryKind::Type
                        | QueryKind::Value
                        | QueryKind::ModuleApiHash
                        | QueryKind::Body
                ),
                "ICE: INV-06 Body-leaf invariant violated: {caller_kind:?} attempted to depend on Body"
            );
        }
    });
}

/// Incremental Salsa Red-Green database.
#[derive(Default)]
pub struct QueryDb {
    curr_rev: Revision,
    last_changed: [Revision; 3],
    sources: FxHashMap<FileId, (String, Durability, [u8; 32], Revision)>,
    memos: FxHashMap<QueryKey, MemoCell>,
    pub stats: InvalidationStats,
}

impl QueryDb {
    pub fn new() -> Self {
        Self {
            curr_rev: Revision(1),
            last_changed: [Revision(1); 3],
            sources: FxHashMap::default(),
            memos: FxHashMap::default(),
            stats: InvalidationStats::default(),
        }
    }

    pub fn current_revision(&self) -> Revision {
        self.curr_rev
    }

    pub fn reset_stats(&mut self) {
        self.stats = InvalidationStats::default();
    }

    /// Update or insert a source file, advancing revision and durability watermarks.
    pub fn set_source(&mut self, file: FileId, text: String, durability: Durability) -> bool {
        let hash = *blake3::hash(text.as_bytes()).as_bytes();
        if let Some((_, _, old_hash, _)) = self.sources.get(&file)
            && *old_hash == hash
        {
            return false;
        }
        self.curr_rev.0 += 1;
        let rev = self.curr_rev;
        // A change at durability D invalidates queries with durability <= D.
        for slot in self.last_changed.iter_mut().take(durability as usize + 1) {
            *slot = rev;
        }
        self.sources.insert(file, (text, durability, hash, rev));
        // Mirror into memo table so Red-Green dep checking handles SourceFile uniformly
        let key = QueryKey::new(QueryKind::SourceFile, format!("file:{}", file.0));
        self.memos.insert(
            key,
            MemoCell {
                value_blake3: hash,
                payload: Vec::new(),
                changed_at: rev,
                verified_at: rev,
                durability,
                deps: Vec::new(),
            },
        );
        true
    }

    pub fn source_text(&self, file: FileId) -> Option<&str> {
        let key = QueryKey::new(QueryKind::SourceFile, format!("file:{}", file.0));
        Self::record_dep_in_active(&key);
        self.sources.get(&file).map(|(s, _, _, _)| s.as_str())
    }

    #[inline]
    fn record_dep_in_active(dep: &QueryKey) {
        ACTIVE_STACK.with(|st| {
            if let Some((_, deps)) = st.borrow_mut().last_mut()
                && !deps.contains(dep)
            {
                deps.push(dep.clone());
            }
        });
    }

    /// Verify or recompute a memoized query with Red-Green backdating and INV-06 leaf check.
    pub fn execute_query<F>(
        &mut self,
        key: QueryKey,
        min_durability: Durability,
        compute: F,
    ) -> ([u8; 32], Vec<u8>)
    where
        F: FnOnce(&mut Self) -> ([u8; 32], Vec<u8>),
    {
        assert_body_leaf_invariant(key.kind);
        Self::record_dep_in_active(&key);

        // Fast path: already verified at current revision or durability short-circuit (O(1))
        if let Some(cell) = self.memos.get(&key) {
            if cell.verified_at == self.curr_rev
                || cell.verified_at >= self.last_changed[cell.durability as usize]
            {
                let hash = cell.value_blake3;
                let payload = cell.payload.clone();
                if let Some(c) = self.memos.get_mut(&key) {
                    c.verified_at = self.curr_rev;
                }
                self.stats.cache_hits += 1;
                return (hash, payload);
            }

            // Check if any recorded dependency changed after cell.verified_at
            let verified_at = cell.verified_at;
            let deps = cell.deps.clone();
            let mut dirty = false;
            for dep in &deps {
                if let Some(dc) = self.memos.get(dep)
                    && dc.changed_at > verified_at
                {
                    dirty = true;
                    break;
                }
            }
            if !dirty {
                let hash = cell.value_blake3;
                let payload = cell.payload.clone();
                if let Some(c) = self.memos.get_mut(&key) {
                    c.verified_at = self.curr_rev;
                }
                self.stats.cache_hits += 1;
                return (hash, payload);
            }
        }

        // Recompute with dependency recording frame on stack
        ACTIVE_STACK.with(|st| st.borrow_mut().push((key.kind, Vec::new())));
        let (new_hash, new_payload) = compute(self);
        let recorded_deps = ACTIVE_STACK
            .with(|st| st.borrow_mut().pop().map(|(_, d)| d))
            .unwrap_or_default();

        self.stats.record_recompute(key.kind);

        // Effective durability = min(min_durability, all dep durabilities)
        let mut eff_dur = min_durability;
        for d in &recorded_deps {
            if let Some(dc) = self.memos.get(d)
                && dc.durability < eff_dur
            {
                eff_dur = dc.durability;
            }
        }

        // Early-cutoff backdating: if structural BLAKE3 is identical, keep old changed_at!
        if let Some(existing) = self.memos.get_mut(&key)
            && existing.value_blake3 == new_hash
        {
            existing.verified_at = self.curr_rev;
            existing.durability = eff_dur;
            existing.deps = recorded_deps;
            self.stats.backdated += 1;
            return (new_hash, existing.payload.clone());
        }

        self.memos.insert(
            key,
            MemoCell {
                value_blake3: new_hash,
                payload: new_payload.clone(),
                changed_at: self.curr_rev,
                verified_at: self.curr_rev,
                durability: eff_dur,
                deps: recorded_deps,
            },
        );
        (new_hash, new_payload)
    }

    /// Build a deterministic Cloud Shake Constructive Trace for a memoized query.
    pub fn constructive_trace(&self, key: &QueryKey) -> Option<ConstructiveTrace> {
        let cell = self.memos.get(key)?;
        let mut h = blake3::Hasher::new();
        h.update(&[key.kind as u8]);
        h.update(key.id.as_bytes());
        let primary_key = *h.finalize().as_bytes();
        let dep_hashes = cell
            .deps
            .iter()
            .filter_map(|dk| self.memos.get(dk).map(|c| (dk.clone(), c.value_blake3)))
            .collect();
        Some(ConstructiveTrace {
            primary_key,
            dep_hashes,
            output_blake3: cell.value_blake3,
        })
    }

    /// Compute canonical ModuleApiHash (explicitly EXCLUDING SpecBodyHash per Spec 01 Section 3.2).
    pub fn compute_module_api_hash(
        &mut self,
        api_file: FileId,
        mod_path: &str,
        item_keys: &[QueryKey],
        dep_keys: &[QueryKey],
    ) -> [u8; 32] {
        let key = QueryKey::new(QueryKind::ModuleApiHash, mod_path);
        let (h, _) = self.execute_query(key, Durability::Medium, |db| {
            let _ = db.source_text(api_file);
            let mut sorted_items: Vec<(String, [u8; 32])> = Vec::new();
            for ik in item_keys {
                // RL-1 hard guard: SpecBodyHash and Body NEVER enter ModuleApiHash!
                assert!(
                    ik.kind != QueryKind::SpecBodyHash && ik.kind != QueryKind::Body,
                    "ICE: SpecBodyHash/Body must never enter ModuleApiHash"
                );
                Self::record_dep_in_active(ik);
                if let Some(c) = db.memos.get(ik) {
                    sorted_items.push((ik.id.clone(), c.value_blake3));
                }
            }
            sorted_items.sort_by(|a, b| a.0.cmp(&b.0));

            let mut sorted_deps: Vec<(String, [u8; 32])> = Vec::new();
            for dk in dep_keys {
                Self::record_dep_in_active(dk);
                if let Some(c) = db.memos.get(dk) {
                    sorted_deps.push((dk.id.clone(), c.value_blake3));
                }
            }
            sorted_deps.sort_by(|a, b| a.0.cmp(&b.0));

            let mut hasher = blake3::Hasher::new();
            hasher.update(b"API");
            for (name, ih) in &sorted_items {
                hasher.update(name.as_bytes());
                hasher.update(ih);
            }
            for (dep, dh) in &sorted_deps {
                hasher.update(dep.as_bytes());
                hasher.update(dh);
            }
            (*hasher.finalize().as_bytes(), Vec::new())
        });
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "INV-06 Body-leaf invariant violated")]
    fn body_leaf_panic_when_type_queries_body() {
        let mut db = QueryDb::new();
        db.execute_query(QueryKey::new(QueryKind::Type, "foo::S"), Durability::Medium, |db| {
            db.execute_query(QueryKey::new(QueryKind::Body, "foo::bar"), Durability::Low, |_| {
                ([1u8; 32], Vec::new())
            });
            ([0u8; 32], Vec::new())
        });
    }

    #[test]
    #[should_panic(expected = "INV-06 Body-leaf invariant violated")]
    fn body_leaf_panic_when_body_queries_another_body() {
        let mut db = QueryDb::new();
        db.execute_query(QueryKey::new(QueryKind::Body, "foo::a"), Durability::Low, |db| {
            db.execute_query(QueryKey::new(QueryKind::Body, "foo::b"), Durability::Low, |_| {
                ([2u8; 32], Vec::new())
            });
            ([0u8; 32], Vec::new())
        });
    }

    #[test]
    fn durability_short_circuit_skips_stdlib_on_impl_edit() {
        let mut db = QueryDb::new();
        db.set_source(FileId::new(0), "api module std::core;".into(), Durability::High);
        db.set_source(FileId::new(1), "impl module app;".into(), Durability::Low);
        let std_key = QueryKey::new(QueryKind::Type, "std::core::Option");
        db.execute_query(std_key.clone(), Durability::High, |db| {
            let s = db.source_text(FileId::new(0)).unwrap();
            (*blake3::hash(s.as_bytes()).as_bytes(), Vec::new())
        });

        db.reset_stats();
        db.set_source(FileId::new(1), "impl module app; // edit".into(), Durability::Low);
        db.execute_query(std_key, Durability::High, |_| {
            panic!("High durability stdlib query should short-circuit in O(1)");
        });
        assert_eq!(db.stats.ty, 0);
        assert_eq!(db.stats.cache_hits, 1);
    }
}
