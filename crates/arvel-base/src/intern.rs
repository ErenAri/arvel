//! 128-shard cache-line-padded lock-free-read InternPool + LocalInterner (Spec 03 Section 1.3).
//!
//! Global InternId: [0 (1b) | shard_id (7b: 0..127) | slot_idx (24b: 0..16,777,215)]
//! Worker-Local InternId: [1 (1b) | local_slot (31b)]
//!
//! Readers dereference any committed Global InternId with ZERO locks via immutable 64K-entry
//! append-only chunked pages. Content hashes use order-independent structural BLAKE3 digests.

use crate::ids::{InternId, prim};
use parking_lot::Mutex;
use rustc_hash::FxHashMap;
use std::hash::{Hash, Hasher};
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

const NUM_SHARDS: usize = 128;
const CHUNK_SHIFT: usize = 16;
const CHUNK_SIZE: usize = 1 << CHUNK_SHIFT; // 65,536 entries per chunk
const CHUNK_MASK: usize = CHUNK_SIZE - 1;
const MAX_CHUNKS: usize = 256; // 256 * 65,536 = 16,777,216 slots/shard

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum InternTag {
    Primitive = 0,
    String = 1,
    TypeNamed = 2,
    TypeTuple = 3,
    TypeArray = 4,
    TypeFn = 5,
    TypeRawPtr = 6,
    ConstInt = 7,
    ConstBool = 8,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum InternKey {
    Primitive(u8),
    String(String),
    TypeNamed {
        name: String,
        args: Vec<[u8; 8]>, // structural blake3_lo of type args (order-independent)
    },
    TypeTuple(Vec<[u8; 8]>),
    TypeArray {
        elem: [u8; 8],
        len: u64,
    },
    ConstInt(i128),
    ConstBool(bool),
}

impl InternKey {
    #[inline]
    pub fn tag(&self) -> InternTag {
        match self {
            Self::Primitive(_) => InternTag::Primitive,
            Self::String(_) => InternTag::String,
            Self::TypeNamed { .. } => InternTag::TypeNamed,
            Self::TypeTuple(_) => InternTag::TypeTuple,
            Self::TypeArray { .. } => InternTag::TypeArray,
            Self::ConstInt(_) => InternTag::ConstInt,
            Self::ConstBool(_) => InternTag::ConstBool,
        }
    }

    /// Order-independent structural BLAKE3 hash (never hashes raw InternId integers).
    pub fn structural_blake3(&self) -> blake3::Hash {
        let mut h = blake3::Hasher::new();
        h.update(&[self.tag() as u8]);
        match self {
            Self::Primitive(p) => {
                h.update(&[*p]);
            }
            Self::String(s) => {
                h.update(&(s.len() as u32).to_le_bytes());
                h.update(s.as_bytes());
            }
            Self::TypeNamed { name, args } => {
                h.update(&(name.len() as u32).to_le_bytes());
                h.update(name.as_bytes());
                h.update(&(args.len() as u32).to_le_bytes());
                for a in args {
                    h.update(a);
                }
            }
            Self::TypeTuple(elems) => {
                h.update(&(elems.len() as u32).to_le_bytes());
                for e in elems {
                    h.update(e);
                }
            }
            Self::TypeArray { elem, len } => {
                h.update(elem);
                h.update(&len.to_le_bytes());
            }
            Self::ConstInt(v) => {
                h.update(&v.to_le_bytes());
            }
            Self::ConstBool(b) => {
                h.update(&[*b as u8]);
            }
        }
        h.finalize()
    }

    #[inline]
    pub fn fx_hash64(&self) -> u64 {
        let mut hasher = rustc_hash::FxHasher::default();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

struct Chunk {
    tags: Box<[u8; CHUNK_SIZE]>,
    payload: Box<[u32; CHUNK_SIZE]>,
    blake3_lo: Box<[u64; CHUNK_SIZE]>,
}

impl Chunk {
    fn new() -> Box<Self> {
        Box::new(Self {
            tags: Box::new([0u8; CHUNK_SIZE]),
            payload: Box::new([0u32; CHUNK_SIZE]),
            blake3_lo: Box::new([0u64; CHUNK_SIZE]),
        })
    }
}

/// Immutable string page inside a shard so readers never lock.
struct StringSlab {
    pages: [AtomicPtr<Vec<u8>>; MAX_CHUNKS],
}

impl StringSlab {
    fn new() -> Self {
        Self {
            pages: std::array::from_fn(|_| AtomicPtr::new(ptr::null_mut())),
        }
    }

    fn push_str(&self, cur_page: &mut usize, cur_off: &mut usize, s: &str) -> (u32, u32) {
        let bytes = s.as_bytes();
        let cap = bytes.len().max(65536);
        let mut ptr = self.pages[*cur_page].load(Ordering::Relaxed);
        if ptr.is_null() {
            let v = Box::into_raw(Box::new(Vec::with_capacity(cap)));
            self.pages[*cur_page].store(v, Ordering::Release);
            ptr = v;
            *cur_off = 0;
        }
        // SAFETY: only shard write_lock holder mutates pages; existing bytes never move
        // because we start a new page whenever remaining capacity is insufficient.
        let page = unsafe { &mut *ptr };
        if page.len() + bytes.len() > page.capacity() {
            *cur_page += 1;
            assert!(*cur_page < MAX_CHUNKS, "InternShard string slab overflow");
            let v = Box::into_raw(Box::new(Vec::with_capacity(cap)));
            self.pages[*cur_page].store(v, Ordering::Release);
            ptr = v;
            *cur_off = 0;
        }
        let page = unsafe { &mut *ptr };
        let start = page.len();
        page.extend_from_slice(bytes);
        *cur_off = page.len();
        // Pack (page_idx: 8b | offset: 24b) in payload, length stored separately in lengths slab
        let packed = ((*cur_page as u32) << 24) | (start as u32 & 0x00FF_FFFF);
        (packed, bytes.len() as u32)
    }

    #[inline]
    fn get_str(&self, packed: u32, len: u32) -> &str {
        let page_idx = (packed >> 24) as usize;
        let off = (packed & 0x00FF_FFFF) as usize;
        let ptr = self.pages[page_idx].load(Ordering::Acquire);
        debug_assert!(!ptr.is_null());
        // SAFETY: page was published with Release before len was incremented, and is never reallocated.
        let page = unsafe { &*ptr };
        let slice = &page[off..off + len as usize];
        // SAFETY: only valid UTF-8 &str bytes are pushed.
        unsafe { std::str::from_utf8_unchecked(slice) }
    }
}

impl Drop for StringSlab {
    fn drop(&mut self) {
        for p in &self.pages {
            let ptr = p.load(Ordering::Relaxed);
            if !ptr.is_null() {
                unsafe {
                    drop(Box::from_raw(ptr));
                }
            }
        }
    }
}

struct ShardWriter {
    index: FxHashMap<InternKey, u32>,
    str_page: usize,
    str_off: usize,
}

#[repr(align(64))]
struct InternShard {
    writer: Mutex<ShardWriter>,
    len: AtomicU32,
    chunks: [AtomicPtr<Chunk>; MAX_CHUNKS],
    str_lens: [AtomicPtr<Box<[u32; CHUNK_SIZE]>>; MAX_CHUNKS],
    strings: StringSlab,
}

impl InternShard {
    fn new() -> Self {
        Self {
            writer: Mutex::new(ShardWriter {
                index: FxHashMap::default(),
                str_page: 0,
                str_off: 0,
            }),
            len: AtomicU32::new(0),
            chunks: std::array::from_fn(|_| AtomicPtr::new(ptr::null_mut())),
            str_lens: std::array::from_fn(|_| AtomicPtr::new(ptr::null_mut())),
            strings: StringSlab::new(),
        }
    }

    fn ensure_chunk(&self, chunk_idx: usize) -> *mut Chunk {
        let mut p = self.chunks[chunk_idx].load(Ordering::Relaxed);
        if p.is_null() {
            let new_chunk = Box::into_raw(Chunk::new());
            let new_lens = Box::into_raw(Box::new(Box::new([0u32; CHUNK_SIZE])));
            self.str_lens[chunk_idx].store(new_lens, Ordering::Release);
            self.chunks[chunk_idx].store(new_chunk, Ordering::Release);
            p = new_chunk;
        }
        p
    }

    fn intern_locked(&self, shard_id: u8, key: InternKey, w: &mut ShardWriter) -> InternId {
        if let Some(&slot) = w.index.get(&key) {
            return InternId::from_global(shard_id, slot);
        }
        let slot = self.len.load(Ordering::Relaxed);
        let chunk_idx = (slot as usize) >> CHUNK_SHIFT;
        let offset = (slot as usize) & CHUNK_MASK;
        assert!(chunk_idx < MAX_CHUNKS, "InternShard capacity exceeded");

        let chunk_ptr = self.ensure_chunk(chunk_idx);
        let b3 = key.structural_blake3();
        let b3_lo = u64::from_le_bytes(b3.as_bytes()[0..8].try_into().unwrap());
        let tag = key.tag() as u8;

        let (payload, str_len) = match &key {
            InternKey::String(s) => self.strings.push_str(&mut w.str_page, &mut w.str_off, s),
            InternKey::Primitive(p) => (*p as u32, 0),
            InternKey::ConstBool(b) => (*b as u32, 0),
            _ => (0, 0),
        };

        // SAFETY: we hold writer mutex; readers only read slots < self.len.load(Acquire).
        unsafe {
            let chunk = &mut *chunk_ptr;
            chunk.tags[offset] = tag;
            chunk.payload[offset] = payload;
            chunk.blake3_lo[offset] = b3_lo;
            let lens = &mut *self.str_lens[chunk_idx].load(Ordering::Relaxed);
            lens[offset] = str_len;
        }

        w.index.insert(key, slot);
        self.len.store(slot + 1, Ordering::Release);
        InternId::from_global(shard_id, slot)
    }

    fn intern(&self, shard_id: u8, key: InternKey) -> InternId {
        let mut w = self.writer.lock();
        self.intern_locked(shard_id, key, &mut w)
    }

    #[inline]
    fn get_blake3_lo(&self, slot: usize) -> u64 {
        debug_assert!(slot < self.len.load(Ordering::Acquire) as usize);
        let chunk_idx = slot >> CHUNK_SHIFT;
        let offset = slot & CHUNK_MASK;
        let chunk_ptr = self.chunks[chunk_idx].load(Ordering::Acquire);
        unsafe { (*chunk_ptr).blake3_lo[offset] }
    }

    #[inline]
    fn get_tag(&self, slot: usize) -> u8 {
        debug_assert!(slot < self.len.load(Ordering::Acquire) as usize);
        let chunk_idx = slot >> CHUNK_SHIFT;
        let offset = slot & CHUNK_MASK;
        let chunk_ptr = self.chunks[chunk_idx].load(Ordering::Acquire);
        unsafe { (*chunk_ptr).tags[offset] }
    }

    #[inline]
    fn get_str(&self, slot: usize) -> &str {
        debug_assert!(slot < self.len.load(Ordering::Acquire) as usize);
        let chunk_idx = slot >> CHUNK_SHIFT;
        let offset = slot & CHUNK_MASK;
        let chunk_ptr = self.chunks[chunk_idx].load(Ordering::Acquire);
        let lens_ptr = self.str_lens[chunk_idx].load(Ordering::Acquire);
        let (packed, len) = unsafe { ((*chunk_ptr).payload[offset], (*lens_ptr)[offset]) };
        self.strings.get_str(packed, len)
    }
}

impl Drop for InternShard {
    fn drop(&mut self) {
        for i in 0..MAX_CHUNKS {
            let cp = self.chunks[i].load(Ordering::Relaxed);
            if !cp.is_null() {
                unsafe {
                    drop(Box::from_raw(cp));
                }
            }
            let lp = self.str_lens[i].load(Ordering::Relaxed);
            if !lp.is_null() {
                unsafe {
                    drop(Box::from_raw(lp));
                }
            }
        }
    }
}

// SAFETY: InternShard synchronizes writes via Mutex and publishes immutable chunks via Release/Acquire atomics.
unsafe impl Sync for InternShard {}
unsafe impl Send for InternShard {}

pub struct InternPool {
    shards: Box<[InternShard; NUM_SHARDS]>,
}

impl Default for InternPool {
    fn default() -> Self {
        Self::new()
    }
}

impl InternPool {
    pub fn new() -> Self {
        let shards: Vec<InternShard> = (0..NUM_SHARDS).map(|_| InternShard::new()).collect();
        let boxed: Box<[InternShard; NUM_SHARDS]> = shards
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!());
        let pool = Self { shards: boxed };
        // Pre-populate fixed primitives 0..16 in Shard 0 (INV-07)
        {
            let mut w = pool.shards[0].writer.lock();
            for &(id, _) in prim::ALL {
                let got = pool.shards[0].intern_locked(0, InternKey::Primitive(id.0 as u8), &mut w);
                debug_assert_eq!(got, id);
            }
        }
        pool
    }

    #[inline]
    fn shard_for(key: &InternKey) -> u8 {
        if matches!(key, InternKey::Primitive(_)) {
            return 0;
        }
        let h = key.fx_hash64();
        // Reserve shard 0 for primitives + normal keys; uniform across all 128 shards.
        ((h >> 57) & 0x7F) as u8
    }

    pub fn intern(&self, key: InternKey) -> InternId {
        let shard_id = Self::shard_for(&key);
        self.shards[shard_id as usize].intern(shard_id, key)
    }

    pub fn intern_str(&self, s: &str) -> InternId {
        self.intern(InternKey::String(s.to_owned()))
    }

    /// Lock-free read of order-independent structural BLAKE3 low 64 bits.
    #[inline]
    pub fn blake3_lo(&self, id: InternId) -> u64 {
        debug_assert!(!id.is_local());
        self.shards[id.shard()].get_blake3_lo(id.slot())
    }

    #[inline]
    pub fn tag(&self, id: InternId) -> u8 {
        debug_assert!(!id.is_local());
        self.shards[id.shard()].get_tag(id.slot())
    }

    /// Lock-free read of an interned string.
    #[inline]
    pub fn get_str(&self, id: InternId) -> &str {
        debug_assert!(!id.is_local());
        self.shards[id.shard()].get_str(id.slot())
    }

    pub fn total_entries(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.len.load(Ordering::Acquire) as usize)
            .sum()
    }
}

/// Worker-local zero-synchronization interner for parallel frontend passes.
/// Flushes in a single grouped batch per touched shard.
#[derive(Default)]
pub struct LocalInterner {
    map: FxHashMap<InternKey, u32>,
    keys: Vec<InternKey>,
}

impl LocalInterner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, key: InternKey) -> InternId {
        if let Some(&idx) = self.map.get(&key) {
            return InternId::from_local(idx);
        }
        let idx = self.keys.len() as u32;
        self.map.insert(key.clone(), idx);
        self.keys.push(key);
        InternId::from_local(idx)
    }

    pub fn intern_str(&mut self, s: &str) -> InternId {
        self.intern(InternKey::String(s.to_owned()))
    }

    /// Batch-commits all worker-local entries into the global 128-shard InternPool,
    /// returning a remap table `remap[local_idx] -> global InternId`.
    pub fn commit(self, pool: &InternPool) -> Vec<InternId> {
        let mut remap = vec![InternId::NONE; self.keys.len()];
        let mut buckets: [Vec<(usize, InternKey)>; NUM_SHARDS] =
            std::array::from_fn(|_| Vec::new());

        for (idx, key) in self.keys.into_iter().enumerate() {
            let shard = InternPool::shard_for(&key) as usize;
            buckets[shard].push((idx, key));
        }

        for (shard_id, entries) in buckets.into_iter().enumerate() {
            if entries.is_empty() {
                continue;
            }
            let shard = &pool.shards[shard_id];
            let mut w = shard.writer.lock();
            for (local_idx, key) in entries {
                remap[local_idx] = shard.intern_locked(shard_id as u8, key, &mut w);
            }
        }
        remap
    }
}
