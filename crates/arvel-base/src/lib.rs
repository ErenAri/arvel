pub mod diag;
pub mod ids;
pub mod intern;

pub use diag::{DiagBag, DiagCode, Diagnostic, Severity, Span};
pub use ids::{
    AirInstId, BlockId, ConstId, DeclId, ERROR, ExtraIdx, FileId, InternId, ModId, NONE, NameId,
    NodeId, SpecificId, TokenId, TypeId, ZirInstId, prim,
};
pub use intern::{InternKey, InternPool, InternTag, LocalInterner};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn pre_interned_primitives_occupy_fixed_slots() {
        let pool = InternPool::new();
        for &(id, _) in prim::ALL {
            assert!(id.is_primitive());
            assert_eq!(id.shard(), 0);
            assert_eq!(pool.tag(id), InternTag::Primitive as u8);
        }
        assert_eq!(prim::UNIT.0, 0);
        assert_eq!(prim::I32.0, 4);
    }

    #[test]
    fn sharded_intern_pool_multithread_determinism() {
        let pool_single = InternPool::new();
        let mut single_hashes = Vec::new();
        for i in 0..2000 {
            let s = format!("sym_{i}");
            let id = pool_single.intern_str(&s);
            assert_eq!(pool_single.get_str(id), s);
            single_hashes.push(pool_single.blake3_lo(id));
        }

        let pool_multi = Arc::new(InternPool::new());
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let p = Arc::clone(&pool_multi);
                thread::spawn(move || {
                    let mut local = LocalInterner::new();
                    let mut local_ids = Vec::new();
                    for i in (t..2000).step_by(8) {
                        local_ids.push((i, local.intern_str(&format!("sym_{i}"))));
                    }
                    let remap = local.commit(&p);
                    local_ids
                        .into_iter()
                        .map(|(i, lid)| {
                            let gid = remap[lid.slot()];
                            assert_eq!(p.get_str(gid), format!("sym_{i}"));
                            (i, p.blake3_lo(gid))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();

        let mut multi_hashes = vec![0u64; 2000];
        for h in handles {
            for (i, bh) in h.join().unwrap() {
                multi_hashes[i] = bh;
            }
        }
        assert_eq!(single_hashes, multi_hashes);
    }
}
