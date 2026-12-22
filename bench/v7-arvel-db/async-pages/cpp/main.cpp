#define _GNU_SOURCE
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <thread>
#include <vector>

#ifdef __linux__
#include <fcntl.h>
#include <linux/io_uring.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <unistd.h>
#ifndef __NR_io_uring_setup
#define __NR_io_uring_setup 425
#endif
#ifndef __NR_io_uring_enter
#define __NR_io_uring_enter 426
#endif
#ifndef __NR_io_uring_register
#define __NR_io_uring_register 427
#endif
#endif

static int64_t read_env_i64(const char* name, int64_t def_v) {
    const char* s = std::getenv(name);
    if (!s || !*s) return def_v;
    int64_t v = std::atoll(s);
    return v > 0 ? v : def_v;
}

#ifdef __linux__
struct DirectUringQd {
    int ring_fd = -1;
    void* sq_ptr = nullptr; size_t sq_sz = 0;
    void* cq_ptr = nullptr; size_t cq_sz = 0;
    io_uring_sqe* sqes = nullptr; size_t sqes_sz = 0;
    uint32_t* sq_tail = nullptr; uint32_t* sq_mask = nullptr; uint32_t* sq_array = nullptr;
    uint32_t* cq_head = nullptr; uint32_t* cq_mask = nullptr; io_uring_cqe* cqes = nullptr;
    bool fixed = false;

    bool init(uint32_t entries, uint8_t* slab, uint32_t nbufs, size_t bsz) {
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
        cq_mask = reinterpret_cast<uint32_t*>(cb + p.cq_off.ring_mask);
        cqes = reinterpret_cast<io_uring_cqe*>(cb + p.cq_off.cqes);
        std::vector<iovec> iovs(nbufs);
        for (uint32_t i = 0; i < nbufs; i++) {
            iovs[i].iov_base = slab + static_cast<size_t>(i) * bsz;
            iovs[i].iov_len = bsz;
        }
        if (syscall(__NR_io_uring_register, ring_fd, IORING_REGISTER_BUFFERS, iovs.data(), nbufs) == 0) {
            fixed = true;
        }
        return true;
    }

    void batch_rw(int fd, bool is_write, const int64_t* pids, uint8_t* slab, uint32_t count, size_t bsz) {
        uint32_t t = *sq_tail;
        uint32_t mask = *sq_mask;
        for (uint32_t k = 0; k < count; k++) {
            uint32_t idx = (t + k) & mask;
            std::memset(&sqes[idx], 0, sizeof(io_uring_sqe));
            sqes[idx].opcode = is_write ? (fixed ? IORING_OP_WRITE_FIXED : IORING_OP_WRITE)
                                        : (fixed ? IORING_OP_READ_FIXED : IORING_OP_READ);
            sqes[idx].fd = fd;
            sqes[idx].off = static_cast<uint64_t>(pids[k]) * bsz;
            sqes[idx].addr = reinterpret_cast<uint64_t>(slab + static_cast<size_t>(k) * bsz);
            sqes[idx].len = static_cast<uint32_t>(bsz);
            if (fixed) sqes[idx].buf_index = static_cast<uint16_t>(k);
            sq_array[idx] = idx;
        }
        std::atomic_thread_fence(std::memory_order_release);
        *sq_tail = t + count;
        syscall(__NR_io_uring_enter, ring_fd, count, count, IORING_ENTER_GETEVENTS, nullptr, 0);
        *cq_head = *cq_head + count;
    }

    void fsync_file(int fd) {
        uint32_t t = *sq_tail;
        uint32_t idx = t & *sq_mask;
        std::memset(&sqes[idx], 0, sizeof(io_uring_sqe));
        sqes[idx].opcode = IORING_OP_FSYNC;
        sqes[idx].fd = fd;
        sq_array[idx] = idx;
        std::atomic_thread_fence(std::memory_order_release);
        *sq_tail = t + 1;
        syscall(__NR_io_uring_enter, ring_fd, 1, 1, IORING_ENTER_GETEVENTS, nullptr, 0);
        *cq_head = *cq_head + 1;
    }

    ~DirectUringQd() {
        if (sq_ptr && sq_ptr != MAP_FAILED) munmap(sq_ptr, sq_sz);
        if (cq_ptr && cq_ptr != MAP_FAILED) munmap(cq_ptr, cq_sz);
        if (sqes && sqes != MAP_FAILED) munmap(sqes, sqes_sz);
        if (ring_fd >= 0) close(ring_fd);
    }
};
#endif

int main() {
    int64_t n_pages = read_env_i64("V81_PAGES", 4096);
    int64_t n_rounds = read_env_i64("V81_ROUNDS", 1024);
    int64_t shards = read_env_i64("V81_SHARDS", 1);
    int64_t page_mask = n_pages - 1;
    constexpr int64_t QD = 16;
    constexpr size_t PAGE_BYTES = 4096;
    std::vector<uint8_t> slab(static_cast<size_t>(QD) * PAGE_BYTES, 0);
    const char* path = "v81_async_cpp.dat";

#ifdef __linux__
    DirectUringQd ring;
    bool use_uring = ring.init(64, slab.data(), QD, PAGE_BYTES);
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0644);
    for (int64_t p = 0; p < n_pages; p += QD) {
        int64_t batch = (n_pages - p < QD) ? (n_pages - p) : QD;
        int64_t pids[QD];
        for (int64_t k = 0; k < batch; k++) {
            int64_t pg = p + k;
            pids[k] = pg;
            auto* w = reinterpret_cast<int64_t*>(slab.data() + static_cast<size_t>(k) * PAGE_BYTES);
            w[0] = pg * 1000003LL + 7;
            w[1] = pg ^ 1515870810LL;
            w[511] = pg * 31LL + 13;
        }
        if (use_uring) {
            ring.batch_rw(fd, true, pids, slab.data(), static_cast<uint32_t>(batch), PAGE_BYTES);
        } else {
            for (int64_t k = 0; k < batch; k++) {
                (void)pwrite(fd, slab.data() + static_cast<size_t>(k) * PAGE_BYTES, PAGE_BYTES, static_cast<off_t>(pids[k] * PAGE_BYTES));
            }
        }
    }
    if (use_uring) ring.fsync_file(fd); else fsync(fd);

    auto t0 = std::chrono::steady_clock::now();
    uint64_t chk = 0;
    if (shards == 4) {
        std::vector<uint64_t> outs(4, 0);
        std::vector<std::thread> ths;
        for (int64_t s = 0; s < 4; s++) {
            ths.emplace_back([&, s]() {
                std::vector<uint8_t> sslab(static_cast<size_t>(QD) * PAGE_BYTES, 0);
                DirectUringQd sring;
                bool su = sring.init(64, sslab.data(), QD, PAGE_BYTES);
                int sfd = open(path, O_RDWR, 0644);
                uint64_t lchk = 0;
                int64_t spids[QD];
                for (int64_t r = 0; r < n_rounds; r += 4) {
                    int64_t br = (n_rounds - r < 4) ? (n_rounds - r) : 4;
                    int64_t bn = br * 4;
                    int64_t slot = 0;
                    for (int64_t dr = 0; dr < br; dr++) {
                        for (int64_t dk = 0; dk < 4; dk++) {
                            spids[slot++] = (((r + dr) * 16 + (s + dk * 4)) * 2654435761LL) & page_mask;
                        }
                    }
                    if (su) sring.batch_rw(sfd, false, spids, sslab.data(), static_cast<uint32_t>(bn), PAGE_BYTES);
                    else for (int64_t k = 0; k < bn; k++) (void)pread(sfd, sslab.data() + k * PAGE_BYTES, PAGE_BYTES, static_cast<off_t>(spids[k] * PAGE_BYTES));
                    slot = 0;
                    for (int64_t dr = 0; dr < br; dr++) {
                        for (int64_t dk = 0; dk < 4; dk++) {
                            auto* w = reinterpret_cast<int64_t*>(sslab.data() + static_cast<size_t>(slot++) * PAGE_BYTES);
                            int64_t w0 = static_cast<int64_t>(static_cast<uint64_t>(w[0]) + static_cast<uint64_t>((r + dr) * 17 + (s + dk * 4) + 1));
                            int64_t w511 = w[511] ^ w0;
                            w[0] = w0; w[511] = w511;
                            lchk += static_cast<uint64_t>(w0 ^ w511);
                        }
                    }
                    if (su) sring.batch_rw(sfd, true, spids, sslab.data(), static_cast<uint32_t>(bn), PAGE_BYTES);
                    else for (int64_t k = 0; k < bn; k++) (void)pwrite(sfd, sslab.data() + k * PAGE_BYTES, PAGE_BYTES, static_cast<off_t>(spids[k] * PAGE_BYTES));
                }
                close(sfd);
                outs[s] = lchk;
            });
        }
        for (auto& th : ths) th.join();
        for (uint64_t x : outs) chk += x;
    } else {
        int64_t pids[QD];
        for (int64_t r = 0; r < n_rounds; r++) {
            for (int64_t k = 0; k < QD; k++) {
                pids[k] = ((r * 16 + k) * 2654435761LL) & page_mask;
            }
            if (use_uring) {
                ring.batch_rw(fd, false, pids, slab.data(), QD, PAGE_BYTES);
            } else {
                for (int64_t k = 0; k < QD; k++) {
                    (void)pread(fd, slab.data() + static_cast<size_t>(k) * PAGE_BYTES, PAGE_BYTES, static_cast<off_t>(pids[k] * PAGE_BYTES));
                }
            }
            for (int64_t k = 0; k < QD; k++) {
                auto* w = reinterpret_cast<int64_t*>(slab.data() + static_cast<size_t>(k) * PAGE_BYTES);
                int64_t w0 = static_cast<int64_t>(static_cast<uint64_t>(w[0]) + static_cast<uint64_t>(r * 17 + k + 1));
                int64_t w511 = w[511] ^ w0;
                w[0] = w0;
                w[511] = w511;
                chk += static_cast<uint64_t>(w0 ^ w511);
            }
            if (use_uring) {
                ring.batch_rw(fd, true, pids, slab.data(), QD, PAGE_BYTES);
            } else {
                for (int64_t k = 0; k < QD; k++) {
                    (void)pwrite(fd, slab.data() + static_cast<size_t>(k) * PAGE_BYTES, PAGE_BYTES, static_cast<off_t>(pids[k] * PAGE_BYTES));
                }
            }
        }
    }
    if (use_uring) ring.fsync_file(fd); else fsync(fd);
    double dt_ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    close(fd);
    unlink(path);
#else
    FILE* fp = std::fopen(path, "wb+");
    for (int64_t p = 0; p < n_pages; p++) {
        auto* w = reinterpret_cast<int64_t*>(slab.data());
        std::memset(w, 0, PAGE_BYTES);
        w[0] = p * 1000003LL + 7;
        w[1] = p ^ 1515870810LL;
        w[511] = p * 31LL + 13;
        std::fwrite(slab.data(), 1, PAGE_BYTES, fp);
    }
    std::fflush(fp);
    auto t0 = std::chrono::steady_clock::now();
    uint64_t chk = 0;
    int64_t pids[QD];
    for (int64_t r = 0; r < n_rounds; r++) {
        for (int64_t k = 0; k < QD; k++) {
            pids[k] = ((r * 16 + k) * 2654435761LL) & page_mask;
            std::fseek(fp, static_cast<long>(pids[k] * PAGE_BYTES), SEEK_SET);
            (void)std::fread(slab.data() + static_cast<size_t>(k) * PAGE_BYTES, 1, PAGE_BYTES, fp);
        }
        for (int64_t k = 0; k < QD; k++) {
            auto* w = reinterpret_cast<int64_t*>(slab.data() + static_cast<size_t>(k) * PAGE_BYTES);
            int64_t w0 = static_cast<int64_t>(static_cast<uint64_t>(w[0]) + static_cast<uint64_t>(r * 17 + k + 1));
            int64_t w511 = w[511] ^ w0;
            w[0] = w0;
            w[511] = w511;
            chk += static_cast<uint64_t>(w0 ^ w511);
            std::fseek(fp, static_cast<long>(pids[k] * PAGE_BYTES), SEEK_SET);
            std::fwrite(slab.data() + static_cast<size_t>(k) * PAGE_BYTES, 1, PAGE_BYTES, fp);
        }
    }
    std::fflush(fp);
    double dt_ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    std::fclose(fp);
    std::remove(path);
#endif
    std::printf("%.6f\n0x%016llx\n", dt_ms, static_cast<unsigned long long>(chk));
    return 0;
}
