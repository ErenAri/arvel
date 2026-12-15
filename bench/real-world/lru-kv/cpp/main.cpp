#include <cstdint>
#include <cstdio>
#include <vector>

struct Entry {
    int64_t key, val;
    size_t prev, next;
    uint32_t gen_live;
};

static inline size_t hash_key(int64_t k, size_t mask) {
    int64_t x = (int64_t)((uint64_t)(k ^ (k >> 16)) * 73244475ULL) ^ (k >> 7);
    return (size_t)x & mask;
}

static inline int64_t ht_find(const std::vector<int64_t>& ht_keys, size_t mask, int64_t key) {
    size_t slot = hash_key(key, mask);
    while (true) {
        int64_t k = ht_keys[slot];
        if (k == key) return (int64_t)slot;
        if (k == 0) return -1;
        slot = (slot + 1) & mask;
    }
}

static inline void ht_insert(std::vector<int64_t>& ht_keys, std::vector<size_t>& ht_vals, size_t mask, int64_t key, size_t h) {
    size_t slot = hash_key(key, mask);
    int64_t first_tomb = -1;
    while (true) {
        int64_t k = ht_keys[slot];
        if (k == key) { ht_vals[slot] = h; return; }
        if (k == -1 && first_tomb == -1) first_tomb = (int64_t)slot;
        if (k == 0) {
            size_t dst = (first_tomb != -1) ? (size_t)first_tomb : slot;
            ht_keys[dst] = key;
            ht_vals[dst] = h;
            return;
        }
        slot = (slot + 1) & mask;
    }
}

static inline void ht_delete(std::vector<int64_t>& ht_keys, std::vector<size_t>& ht_vals, size_t mask, int64_t key) {
    int64_t slot = ht_find(ht_keys, mask, key);
    if (slot >= 0) { ht_keys[(size_t)slot] = -1; ht_vals[(size_t)slot] = 0; }
}

struct Lru {
    std::vector<Entry> entries;
    std::vector<size_t> free_list;
    std::vector<int64_t> ht_keys;
    std::vector<size_t> ht_vals;
    size_t mask, head, tail, size, cap;

    Lru(size_t c, size_t ht_sz)
        : ht_keys(ht_sz, 0), ht_vals(ht_sz, 0), mask(ht_sz - 1), head(0), tail(0), size(0), cap(c) {
        entries.reserve(c + 16);
        entries.push_back({0, 0, 0, 0, 0});
    }

    void unlink(size_t h) {
        size_t p = entries[h].prev, n = entries[h].next;
        if (p != 0) entries[p].next = n; else head = n;
        if (n != 0) entries[n].prev = p; else tail = p;
        entries[h].prev = 0; entries[h].next = 0;
    }

    void push_front(size_t h) {
        entries[h].prev = 0; entries[h].next = head;
        if (head != 0) entries[head].prev = h; else tail = h;
        head = h;
    }

    int64_t get(int64_t key) {
        int64_t slot = ht_find(ht_keys, mask, key);
        if (slot < 0) return -1;
        size_t h = ht_vals[(size_t)slot];
        int64_t val = entries[h].val;
        if (h != head) { unlink(h); push_front(h); }
        return val;
    }

    int64_t put(int64_t key, int64_t val) {
        int64_t slot = ht_find(ht_keys, mask, key);
        if (slot >= 0) {
            size_t h = ht_vals[(size_t)slot];
            entries[h].val = val;
            if (h != head) { unlink(h); push_front(h); }
            return 0;
        }
        int64_t ev = 0;
        if (size >= cap) {
            size_t t = tail;
            int64_t old_k = entries[t].key;
            unlink(t);
            ht_delete(ht_keys, ht_vals, mask, old_k);
            entries[t].gen_live++;
            free_list.push_back(t);
            ev = 1;
            size--;
        }
        size_t nh;
        if (!free_list.empty()) {
            nh = free_list.back(); free_list.pop_back();
            entries[nh] = {key, val, 0, 0, entries[nh].gen_live + 1};
        } else {
            nh = entries.size();
            entries.push_back({key, val, 0, 0, 1});
        }
        push_front(nh);
        ht_insert(ht_keys, ht_vals, mask, key, nh);
        size++;
        return ev;
    }
};

int main() {
    Lru lru(4096, 65536);
    int64_t rng = 987654321;
    int64_t checksum = 0;
    for (int64_t op = 0; op < 1000000; op++) {
        uint64_t u = (uint64_t)rng * 6364136223846793005ULL + 1442695040888963407ULL;
        rng = (int64_t)(((int64_t)u >> 1) & 281474976710655LL);
        int64_t key = ((op & 7) < 5) ? ((rng & 2047) + 1) : ((rng & 16383) + 1);
        if ((op & 3) == 0) {
            int64_t ev = lru.put(key, op * 7 + key);
            uint64_t c = (uint64_t)checksum * 31ULL + (uint64_t)ev + (uint64_t)key;
            checksum = (int64_t)((c ^ ((uint64_t)checksum >> 5)) & 281474976710655ULL);
        } else {
            int64_t v = lru.get(key);
            uint64_t c = (uint64_t)checksum * 31ULL + (uint64_t)(v + 2);
            checksum = (int64_t)((c ^ ((uint64_t)checksum >> 5)) & 281474976710655ULL);
        }
    }
    std::printf("0x%016llx\n", (unsigned long long)checksum);
    return 0;
}
