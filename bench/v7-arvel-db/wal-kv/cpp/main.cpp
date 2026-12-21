#define _GNU_SOURCE
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

#ifdef __linux__
#include <fcntl.h>
#include <linux/io_uring.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <unistd.h>
#ifndef __NR_io_uring_setup
#define __NR_io_uring_setup 425
#endif
#ifndef __NR_io_uring_enter
#define __NR_io_uring_enter 426
#endif
#endif

static int64_t read_env_i64(const char* name, int64_t def_v) {
    const char* s = std::getenv(name);
    if (!s || !*s) return def_v;
    int64_t v = std::atoll(s);
    return v > 0 ? v : def_v;
}

static inline int64_t wal_crc(int64_t magic, int64_t ok, int64_t val) {
    return static_cast<int64_t>(static_cast<uint64_t>(magic ^ ok ^ val) * 7046029254386353131ULL);
}

struct KvTable {
    static constexpr size_t CAP = 32768;
    static constexpr size_t MASK = CAP - 1;
    std::vector<int64_t> keys = std::vector<int64_t>(CAP, 0);
    std::vector<int64_t> vals = std::vector<int64_t>(CAP, 0);
    std::vector<uint8_t> states = std::vector<uint8_t>(CAP, 0);

    void put(int64_t key, int64_t val) {
        size_t slot = static_cast<size_t>((static_cast<uint64_t>(key) * 7046029254386353131ULL) & MASK);
        for (size_t s = 0; s < CAP; s++) {
            if (states[slot] == 0 || keys[slot] == key) {
                keys[slot] = key; vals[slot] = val; states[slot] = 1; return;
            }
            slot = (slot + 1) & MASK;
        }
    }
    void del(int64_t key) {
        size_t slot = static_cast<size_t>((static_cast<uint64_t>(key) * 7046029254386353131ULL) & MASK);
        for (size_t s = 0; s < CAP; s++) {
            if (states[slot] == 0) return;
            if (states[slot] == 1 && keys[slot] == key) { states[slot] = 2; return; }
            slot = (slot + 1) & MASK;
        }
    }
    int64_t get(int64_t key) const {
        size_t slot = static_cast<size_t>((static_cast<uint64_t>(key) * 7046029254386353131ULL) & MASK);
        for (size_t s = 0; s < CAP; s++) {
            if (states[slot] == 0) return 0;
            if (states[slot] == 1 && keys[slot] == key) return vals[slot];
            slot = (slot + 1) & MASK;
        }
        return 0;
    }
};

#ifdef __linux__
struct DirectUring {
    int ring_fd = -1;
    void* sq_ptr = nullptr;
    size_t sq_sz = 0;
    void* cq_ptr = nullptr;
    size_t cq_sz = 0;
    io_uring_sqe* sqes = nullptr;
    size_t sqes_sz = 0;
    uint32_t* sq_tail = nullptr;
    uint32_t* sq_mask = nullptr;
    uint32_t* sq_array = nullptr;
    uint32_t* cq_head = nullptr;
    uint32_t* cq_tail = nullptr;
    uint32_t* cq_mask = nullptr;
    io_uring_cqe* cqes = nullptr;

    bool init(uint32_t entries) {
        io_uring_params p{};
        ring_fd = static_cast<int>(syscall(__NR_io_uring_setup, entries, &p));
        if (ring_fd < 0) return false;
        sq_sz = p.sq_off.array + p.sq_entries * sizeof(uint32_t);
        cq_sz = p.cq_off.cqes + p.cq_entries * sizeof(io_uring_cqe);
        sqes_sz = p.sq_entries * sizeof(io_uring_sqe);
        sq_ptr = mmap(nullptr, sq_sz, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, ring_fd, IORING_OFF_SQ_RING);
        cq_ptr = mmap(nullptr, cq_sz, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, ring_fd, IORING_OFF_CQ_RING);
        sqes = static_cast<io_uring_sqe*>(mmap(nullptr, sqes_sz, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, ring_fd, IORING_OFF_SQES));
        if (sq_ptr == MAP_FAILED || cq_ptr == MAP_FAILED || sqes == MAP_FAILED) return false;
        auto* sb = static_cast<uint8_t*>(sq_ptr);
        auto* cb = static_cast<uint8_t*>(cq_ptr);
        sq_tail = reinterpret_cast<uint32_t*>(sb + p.sq_off.tail);
        sq_mask = reinterpret_cast<uint32_t*>(sb + p.sq_off.ring_mask);
        sq_array = reinterpret_cast<uint32_t*>(sb + p.sq_off.array);
        cq_head = reinterpret_cast<uint32_t*>(cb + p.cq_off.head);
        cq_tail = reinterpret_cast<uint32_t*>(cb + p.cq_off.tail);
        cq_mask = reinterpret_cast<uint32_t*>(cb + p.cq_off.ring_mask);
        cqes = reinterpret_cast<io_uring_cqe*>(cb + p.cq_off.cqes);
        return true;
    }

    void submit_write_fsync(int fd, uint64_t off, const void* buf, uint32_t len) {
        uint32_t t = *sq_tail;
        uint32_t idx0 = t & *sq_mask;
        uint32_t idx1 = (t + 1) & *sq_mask;
        std::memset(&sqes[idx0], 0, sizeof(io_uring_sqe));
        sqes[idx0].opcode = IORING_OP_WRITE;
        sqes[idx0].flags = IOSQE_IO_LINK;
        sqes[idx0].fd = fd;
        sqes[idx0].off = off;
        sqes[idx0].addr = reinterpret_cast<uint64_t>(buf);
        sqes[idx0].len = len;
        sq_array[idx0] = idx0;

        std::memset(&sqes[idx1], 0, sizeof(io_uring_sqe));
        sqes[idx1].opcode = IORING_OP_FSYNC;
        sqes[idx1].fd = fd;
        sq_array[idx1] = idx1;

        std::atomic_thread_fence(std::memory_order_release);
        *sq_tail = t + 2;
        syscall(__NR_io_uring_enter, ring_fd, 2, 2, IORING_ENTER_GETEVENTS, nullptr, 0);
        *cq_head = *cq_head + 2;
    }

    int32_t submit_read(int fd, uint64_t off, void* buf, uint32_t len) {
        uint32_t t = *sq_tail;
        uint32_t idx = t & *sq_mask;
        std::memset(&sqes[idx], 0, sizeof(io_uring_sqe));
        sqes[idx].opcode = IORING_OP_READ;
        sqes[idx].fd = fd;
        sqes[idx].off = off;
        sqes[idx].addr = reinterpret_cast<uint64_t>(buf);
        sqes[idx].len = len;
        sq_array[idx] = idx;
        std::atomic_thread_fence(std::memory_order_release);
        *sq_tail = t + 1;
        syscall(__NR_io_uring_enter, ring_fd, 1, 1, IORING_ENTER_GETEVENTS, nullptr, 0);
        uint32_t h = *cq_head;
        int32_t res = cqes[h & *cq_mask].res;
        *cq_head = h + 1;
        return res;
    }

    ~DirectUring() {
        if (sq_ptr && sq_ptr != MAP_FAILED) munmap(sq_ptr, sq_sz);
        if (cq_ptr && cq_ptr != MAP_FAILED) munmap(cq_ptr, cq_sz);
        if (sqes && sqes != MAP_FAILED) munmap(sqes, sqes_sz);
        if (ring_fd >= 0) close(ring_fd);
    }
};
#endif

int main() {
    int64_t batches = read_env_i64("V7_WAL_BATCHES", 64);
    int64_t batch_size = read_env_i64("V7_WAL_BSIZE", 256);
    int64_t lookups = read_env_i64("V7_WAL_LOOKUPS", 100000);
    int64_t preinit = read_env_i64("V7_WAL_PREINIT", 0);
    const int64_t magic = 4706902966564560945LL;
    const size_t buf_bytes = static_cast<size_t>(batch_size) * 32;
    std::vector<int64_t> buf(static_cast<size_t>(batch_size) * 4);
    const char* path = "v7_bench_cpp.wal";

    auto t0 = std::chrono::steady_clock::now();

#ifdef __linux__
    DirectUring ring;
    bool use_uring = ring.init(64);
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0644);
    if (preinit) t0 = std::chrono::steady_clock::now();
    for (int64_t b = 0; b < batches; b++) {
        for (int64_t r = 0; r < batch_size; r++) {
            int64_t seq = b * batch_size + r;
            int64_t key = (seq * 2654435761LL) & 8191;
            int64_t op = ((seq % 10) == 9) ? 2 : 1;
            int64_t ok = (op * 72057594037927936LL) | key;
            int64_t val = seq * 131 + 17;
            buf[r * 4 + 0] = magic;
            buf[r * 4 + 1] = ok;
            buf[r * 4 + 2] = val;
            buf[r * 4 + 3] = wal_crc(magic, ok, val);
        }
        uint64_t foff = static_cast<uint64_t>(b) * buf_bytes;
        if (use_uring) {
            ring.submit_write_fsync(fd, foff, buf.data(), static_cast<uint32_t>(buf_bytes));
        } else {
            (void)pwrite(fd, buf.data(), buf_bytes, static_cast<off_t>(foff));
            fsync(fd);
        }
    }
    KvTable kv;
    for (int64_t b = 0; b < batches; b++) {
        uint64_t foff = static_cast<uint64_t>(b) * buf_bytes;
        ssize_t got = use_uring
            ? ring.submit_read(fd, foff, buf.data(), static_cast<uint32_t>(buf_bytes))
            : pread(fd, buf.data(), buf_bytes, static_cast<off_t>(foff));
        for (ssize_t off = 0; off + 32 <= got; off += 32) {
            size_t w = static_cast<size_t>(off / 8);
            int64_t m = buf[w], ok = buf[w + 1], v = buf[w + 2], c = buf[w + 3];
            if (m != magic || c != wal_crc(m, ok, v)) break;
            int64_t op = ok / 72057594037927936LL;
            int64_t key = ok & 72057594037927935LL;
            if (op == 1) kv.put(key, v);
            else if (op == 2) kv.del(key);
        }
    }
    close(fd);
    unlink(path);
#else
    FILE* fp = std::fopen(path, "wb+");
    if (preinit) t0 = std::chrono::steady_clock::now();
    for (int64_t b = 0; b < batches; b++) {
        for (int64_t r = 0; r < batch_size; r++) {
            int64_t seq = b * batch_size + r;
            int64_t key = (seq * 2654435761LL) & 8191;
            int64_t op = ((seq % 10) == 9) ? 2 : 1;
            int64_t ok = (op * 72057594037927936LL) | key;
            int64_t val = seq * 131 + 17;
            buf[r * 4 + 0] = magic;
            buf[r * 4 + 1] = ok;
            buf[r * 4 + 2] = val;
            buf[r * 4 + 3] = wal_crc(magic, ok, val);
        }
        std::fwrite(buf.data(), 1, buf_bytes, fp);
        std::fflush(fp);
    }
    std::rewind(fp);
    KvTable kv;
    for (int64_t b = 0; b < batches; b++) {
        size_t got = std::fread(buf.data(), 1, buf_bytes, fp);
        for (size_t off = 0; off + 32 <= got; off += 32) {
            size_t w = off / 8;
            int64_t m = buf[w], ok = buf[w + 1], v = buf[w + 2], c = buf[w + 3];
            if (m != magic || c != wal_crc(m, ok, v)) break;
            int64_t op = ok / 72057594037927936LL;
            int64_t key = ok & 72057594037927935LL;
            if (op == 1) kv.put(key, v);
            else if (op == 2) kv.del(key);
        }
    }
    std::fclose(fp);
    std::remove(path);
#endif

    uint64_t chk = 0;
    for (int64_t l = 0; l < lookups; l++) {
        int64_t key = (l * 2654435761LL) & 8191;
        chk += static_cast<uint64_t>(kv.get(key));
    }
    double dt_ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    std::printf("%.6f\n0x%016llx\n", dt_ms, static_cast<unsigned long long>(chk));
    return 0;
}
