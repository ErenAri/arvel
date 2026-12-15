#[derive(Clone, Copy)]
struct Entry {
    key: i64,
    val: i64,
    prev: usize,
    next: usize,
    gen_live: u32,
}

fn hash_key(k: i64, mask: usize) -> usize {
    let x = ((k ^ (k >> 16)).wrapping_mul(73244475)) ^ (k >> 7);
    (x as usize) & mask
}

fn ht_find(ht_keys: &[i64], mask: usize, key: i64) -> Option<usize> {
    let mut slot = hash_key(key, mask);
    loop {
        let k = ht_keys[slot];
        if k == key { return Some(slot); }
        if k == 0 { return None; }
        slot = (slot + 1) & mask;
    }
}

fn ht_insert(ht_keys: &mut [i64], ht_vals: &mut [usize], mask: usize, key: i64, h: usize) {
    let mut slot = hash_key(key, mask);
    let mut first_tomb: Option<usize> = None;
    loop {
        let k = ht_keys[slot];
        if k == key { ht_vals[slot] = h; return; }
        if k == -1 && first_tomb.is_none() { first_tomb = Some(slot); }
        if k == 0 {
            let dst = first_tomb.unwrap_or(slot);
            ht_keys[dst] = key;
            ht_vals[dst] = h;
            return;
        }
        slot = (slot + 1) & mask;
    }
}

fn ht_delete(ht_keys: &mut [i64], ht_vals: &mut [usize], mask: usize, key: i64) {
    if let Some(slot) = ht_find(ht_keys, mask, key) {
        ht_keys[slot] = -1;
        ht_vals[slot] = 0;
    }
}

struct Lru {
    entries: Vec<Entry>,
    free: Vec<usize>,
    ht_keys: Vec<i64>,
    ht_vals: Vec<usize>,
    mask: usize,
    head: usize,
    tail: usize,
    size: usize,
    cap: usize,
}

impl Lru {
    fn new(cap: usize, ht_size: usize) -> Self {
        let mut entries = Vec::with_capacity(cap + 16);
        entries.push(Entry { key: 0, val: 0, prev: 0, next: 0, gen_live: 0 });
        Self {
            entries,
            free: Vec::new(),
            ht_keys: vec![0; ht_size],
            ht_vals: vec![0; ht_size],
            mask: ht_size - 1,
            head: 0,
            tail: 0,
            size: 0,
            cap,
        }
    }

    fn unlink(&mut self, h: usize) {
        let prev = self.entries[h].prev;
        let next = self.entries[h].next;
        if prev != 0 { self.entries[prev].next = next; } else { self.head = next; }
        if next != 0 { self.entries[next].prev = prev; } else { self.tail = prev; }
        self.entries[h].prev = 0;
        self.entries[h].next = 0;
    }

    fn push_front(&mut self, h: usize) {
        self.entries[h].prev = 0;
        self.entries[h].next = self.head;
        if self.head != 0 { self.entries[self.head].prev = h; } else { self.tail = h; }
        self.head = h;
    }

    fn get(&mut self, key: i64) -> i64 {
        let Some(slot) = ht_find(&self.ht_keys, self.mask, key) else { return -1; };
        let h = self.ht_vals[slot];
        let val = self.entries[h].val;
        if h != self.head {
            self.unlink(h);
            self.push_front(h);
        }
        val
    }

    fn put(&mut self, key: i64, val: i64) -> i64 {
        if let Some(slot) = ht_find(&self.ht_keys, self.mask, key) {
            let h = self.ht_vals[slot];
            self.entries[h].val = val;
            if h != self.head {
                self.unlink(h);
                self.push_front(h);
            }
            return 0;
        }
        let mut evicted_check = 0i64;
        if self.size >= self.cap {
            let tail = self.tail;
            let old_key = self.entries[tail].key;
            self.unlink(tail);
            ht_delete(&mut self.ht_keys, &mut self.ht_vals, self.mask, old_key);
            self.entries[tail].gen_live = self.entries[tail].gen_live.wrapping_add(1);
            self.free.push(tail);
            evicted_check = 1;
            self.size -= 1;
        }
        let nh = if let Some(idx) = self.free.pop() {
            self.entries[idx] = Entry { key, val, prev: 0, next: 0, gen_live: self.entries[idx].gen_live.wrapping_add(1) };
            idx
        } else {
            let idx = self.entries.len();
            self.entries.push(Entry { key, val, prev: 0, next: 0, gen_live: 1 });
            idx
        };
        self.push_front(nh);
        ht_insert(&mut self.ht_keys, &mut self.ht_vals, self.mask, key, nh);
        self.size += 1;
        evicted_check
    }
}

fn main() {
    let mut lru = Lru::new(4096, 65536);
    let mut rng: i64 = 987654321;
    let mut checksum: i64 = 0;
    for op in 0..1_000_000i64 {
        rng = ((rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)) >> 1) & 281474976710655;
        let key = if (op & 7) < 5 { (rng & 2047) + 1 } else { (rng & 16383) + 1 };
        if (op & 3) == 0 {
            let ev = lru.put(key, op * 7 + key);
            checksum = (checksum.wrapping_mul(31).wrapping_add(ev).wrapping_add(key) ^ (checksum >> 5)) & 281474976710655;
        } else {
            let v = lru.get(key);
            checksum = (checksum.wrapping_mul(31).wrapping_add(v + 2) ^ (checksum >> 5)) & 281474976710655;
        }
    }
    println!("0x{:016x}", checksum as u64);
}
