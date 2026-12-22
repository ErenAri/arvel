/*
 * ARVEL V7-BATCH-1 Pillar 3: Direct Linux io_uring + Portable Fallback Implementation
 */
#include "arvel_pal_uring.h"
#include "arvel_v1.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdatomic.h>

#ifdef __linux__
#include <errno.h>
#include <fcntl.h>
#include <linux/io_uring.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <unistd.h>
extern long syscall(long number, ...);
#ifndef __NR_io_uring_setup
#define __NR_io_uring_setup 425
#endif
#ifndef __NR_io_uring_enter
#define __NR_io_uring_enter 426
#endif
#ifndef __NR_io_uring_register
#define __NR_io_uring_register 427
#endif
#ifndef IORING_SETUP_COOP_TASKRUN
#define IORING_SETUP_COOP_TASKRUN (1U << 8)
#endif
#ifndef IORING_SETUP_SINGLE_ISSUER
#define IORING_SETUP_SINGLE_ISSUER (1U << 12)
#endif
#ifndef IORING_SETUP_DEFER_TASKRUN
#define IORING_SETUP_DEFER_TASKRUN (1U << 13)
#endif
#ifndef IORING_REGISTER_FILES
#define IORING_REGISTER_FILES 2
#endif
#ifndef IORING_UNREGISTER_FILES
#define IORING_UNREGISTER_FILES 3
#endif
#ifndef IOSQE_FIXED_FILE
#define IOSQE_FIXED_FILE (1U << 0)
#endif
#ifndef IORING_ASYNC_CANCEL_ALL
#define IORING_ASYNC_CANCEL_ALL (1U << 0)
#endif
#elif defined(_WIN32)
#include <fcntl.h>
#include <io.h>
#include <sys/stat.h>
#else
#include <fcntl.h>
#include <unistd.h>
#endif

#define ARVEL_URING_MAX_BUFS 256
#define ARVEL_URING_MAX_OPS  256

typedef struct ArvelUringFallbackOp {
    int op_kind; /* 1=READ, 2=WRITE, 3=FSYNC, 4=NOP */
    int fd;
    int64_t offset;
    int64_t len;
    int32_t buf_idx;
    int64_t result;
    int completed;
} ArvelUringFallbackOp;

typedef struct ArvelIoRing {
    int kernel_active;
    int buffers_registered;
    int files_registered;
    int reg_fd;
    uint32_t buf_count;
    uint32_t buf_size;
    uint8_t* slab;
    uint8_t buf_state[ARVEL_URING_MAX_BUFS]; /* 0=free, 1=user_owned, 2=kernel_leased */
    int32_t leased_count;
    int32_t in_flight;
    int32_t pending_submit;
    uint64_t next_op_id;

#ifdef __linux__
    int ring_fd;
    void* sq_ptr;
    size_t sq_sz;
    void* cq_ptr;
    size_t cq_sz;
    struct io_uring_sqe* sqes;
    size_t sqes_sz;
    uint32_t* sq_head;
    uint32_t* sq_tail;
    uint32_t* sq_mask;
    uint32_t* sq_array;
    uint32_t* cq_head;
    uint32_t* cq_tail;
    uint32_t* cq_mask;
    struct io_uring_cqe* cqes;
    uint32_t sq_entries;
#endif

    /* Portable fallback queue (Windows or seccomp-restricted Linux) */
    ArvelUringFallbackOp fb_ops[ARVEL_URING_MAX_OPS];
    uint32_t fb_head;
    uint32_t fb_tail;
    uint32_t fb_count;
} ArvelIoRing;

#ifdef __linux__
static int sys_io_uring_setup(uint32_t entries, struct io_uring_params* p) {
    return (int)syscall(__NR_io_uring_setup, entries, p);
}
static int sys_io_uring_enter(int fd, uint32_t to_submit, uint32_t min_complete, uint32_t flags) {
    return (int)syscall(__NR_io_uring_enter, fd, to_submit, min_complete, flags, NULL, 0);
}
static int sys_io_uring_register(int fd, uint32_t opcode, void* arg, uint32_t nr_args) {
    return (int)syscall(__NR_io_uring_register, fd, opcode, arg, nr_args);
}
#endif

int64_t pal_uring_new(int64_t entries_i64, int64_t buf_count_i64, int64_t buf_size_i64) {
    ArvelIoRing* r = (ArvelIoRing*)calloc(1, sizeof(ArvelIoRing));
    if (!r) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    uint32_t entries = (entries_i64 > 0 && entries_i64 <= 256) ? (uint32_t)entries_i64 : 64;
    uint32_t bcnt = (buf_count_i64 > 0 && buf_count_i64 <= ARVEL_URING_MAX_BUFS) ? (uint32_t)buf_count_i64 : 16;
    uint32_t bsz = (buf_size_i64 > 0) ? (uint32_t)buf_size_i64 : 4096;
    r->buf_count = bcnt;
    r->buf_size = bsz;
    r->slab = (uint8_t*)calloc((size_t)bcnt, (size_t)bsz);
    if (!r->slab) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    r->next_op_id = 1;

#ifdef __linux__
    r->ring_fd = -1;
    r->reg_fd = -1;
    struct io_uring_params p;
    memset(&p, 0, sizeof(p));
    p.flags = IORING_SETUP_SINGLE_ISSUER | IORING_SETUP_DEFER_TASKRUN;
    int fd = sys_io_uring_setup(entries, &p);
    if (fd < 0 && errno == EINVAL) {
        memset(&p, 0, sizeof(p));
        p.flags = IORING_SETUP_COOP_TASKRUN | IORING_SETUP_SINGLE_ISSUER;
        fd = sys_io_uring_setup(entries, &p);
    }
    if (fd < 0 && errno == EINVAL) {
        memset(&p, 0, sizeof(p));
        fd = sys_io_uring_setup(entries, &p);
    }
    if (fd >= 0) {
        size_t sring_sz = p.sq_off.array + p.sq_entries * sizeof(uint32_t);
        size_t cring_sz = p.cq_off.cqes + p.cq_entries * sizeof(struct io_uring_cqe);
        if (p.features & IORING_FEAT_SINGLE_MMAP) {
            if (cring_sz > sring_sz) sring_sz = cring_sz;
            cring_sz = sring_sz;
        }
        void* sq_ptr = mmap(0, sring_sz, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, fd, IORING_OFF_SQ_RING);
        void* cq_ptr = (p.features & IORING_FEAT_SINGLE_MMAP)
            ? sq_ptr
            : mmap(0, cring_sz, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, fd, IORING_OFF_CQ_RING);
        size_t sqes_sz = p.sq_entries * sizeof(struct io_uring_sqe);
        void* sqes = mmap(0, sqes_sz, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, fd, IORING_OFF_SQES);
        if (sq_ptr != MAP_FAILED && cq_ptr != MAP_FAILED && sqes != MAP_FAILED) {
            r->ring_fd = fd;
            r->sq_ptr = sq_ptr;
            r->sq_sz = sring_sz;
            r->cq_ptr = cq_ptr;
            r->cq_sz = cring_sz;
            r->sqes = (struct io_uring_sqe*)sqes;
            r->sqes_sz = sqes_sz;
            r->sq_entries = p.sq_entries;
            r->sq_head = (uint32_t*)((uint8_t*)sq_ptr + p.sq_off.head);
            r->sq_tail = (uint32_t*)((uint8_t*)sq_ptr + p.sq_off.tail);
            r->sq_mask = (uint32_t*)((uint8_t*)sq_ptr + p.sq_off.ring_mask);
            r->sq_array = (uint32_t*)((uint8_t*)sq_ptr + p.sq_off.array);
            r->cq_head = (uint32_t*)((uint8_t*)cq_ptr + p.cq_off.head);
            r->cq_tail = (uint32_t*)((uint8_t*)cq_ptr + p.cq_off.tail);
            r->cq_mask = (uint32_t*)((uint8_t*)cq_ptr + p.cq_off.ring_mask);
            r->cqes = (struct io_uring_cqe*)((uint8_t*)cq_ptr + p.cq_off.cqes);
            r->kernel_active = 1;
        } else {
            close(fd);
        }
    }
#else
    (void)entries;
#endif
    return (int64_t)(uintptr_t)r;
}

int64_t pal_uring_kernel_active(int64_t ring_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    return r ? (int64_t)r->kernel_active : 0;
}

int64_t pal_uring_register_buffers(int64_t ring_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r) return 0;
    if (r->buffers_registered) return 1;
#ifdef __linux__
    if (r->kernel_active && r->buf_count > 0 && r->buf_count <= ARVEL_URING_MAX_BUFS) {
        struct iovec iovs[ARVEL_URING_MAX_BUFS];
        for (uint32_t i = 0; i < r->buf_count; i++) {
            iovs[i].iov_base = r->slab + (size_t)i * (size_t)r->buf_size;
            iovs[i].iov_len = r->buf_size;
        }
        if (sys_io_uring_register(r->ring_fd, IORING_REGISTER_BUFFERS, iovs, r->buf_count) == 0) {
            r->buffers_registered = 1;
            return 1;
        }
    }
#endif
    return 0;
}

int64_t pal_uring_fixed_bufs_active(int64_t ring_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    return r ? (int64_t)r->buffers_registered : 0;
}

int64_t pal_uring_register_file(int64_t ring_i64, int64_t fd_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r || fd_i64 < 0) return 0;
#ifdef __linux__
    if (r->kernel_active) {
        if (r->files_registered) {
            (void)sys_io_uring_register(r->ring_fd, IORING_UNREGISTER_FILES, NULL, 0);
            r->files_registered = 0;
            r->reg_fd = -1;
        }
        int fds[1] = { (int)fd_i64 };
        if (sys_io_uring_register(r->ring_fd, IORING_REGISTER_FILES, fds, 1) == 0) {
            r->files_registered = 1;
            r->reg_fd = (int)fd_i64;
            return 1;
        }
    }
#endif
    return 0;
}

int64_t pal_uring_fixed_files_active(int64_t ring_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    return r ? (int64_t)r->files_registered : 0;
}

int64_t pal_uring_unregister_files(int64_t ring_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r) return 0;
#ifdef __linux__
    if (r->kernel_active && r->files_registered) {
        (void)sys_io_uring_register(r->ring_fd, IORING_UNREGISTER_FILES, NULL, 0);
        r->files_registered = 0;
        r->reg_fd = -1;
        return 1;
    }
#endif
    r->files_registered = 0;
    r->reg_fd = -1;
    return 0;
}

int64_t pal_uring_leased_count(int64_t ring_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    return r ? (int64_t)r->leased_count : 0;
}

int64_t pal_uring_acquire_buf(int64_t ring_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r) return -1;
    for (uint32_t i = 0; i < r->buf_count; i++) {
        if (r->buf_state[i] == 0) {
            r->buf_state[i] = 1;
            return (int64_t)i;
        }
    }
    return -1;
}

int64_t pal_uring_buf_ptr(int64_t ring_i64, int64_t buf_handle) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r || buf_handle < 0 || (uint32_t)buf_handle >= r->buf_count) return 0;
    return (int64_t)(uintptr_t)(r->slab + (size_t)buf_handle * (size_t)r->buf_size);
}

int64_t pal_uring_buf_release(int64_t ring_i64, int64_t buf_handle) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r || buf_handle < 0 || (uint32_t)buf_handle >= r->buf_count) return -1;
    if (r->buf_state[buf_handle] == 1) {
        r->buf_state[buf_handle] = 0;
    }
    return 0;
}

int64_t pal_uring_open_file(int64_t path_ptr, int64_t path_len, int64_t create_rw) {
    char* p = (char*)malloc((size_t)path_len + 1);
    if (!p) return -1;
    memcpy(p, (const void*)(uintptr_t)path_ptr, (size_t)path_len);
    p[path_len] = '\0';
#ifdef _WIN32
    int flags = (create_rw == 1) ? (_O_RDWR | _O_CREAT | _O_TRUNC | _O_BINARY)
              : (create_rw == 2) ? (_O_RDWR | _O_BINARY)
                                 : (_O_RDONLY | _O_BINARY);
    int fd = _open(p, flags, _S_IREAD | _S_IWRITE);
#else
    int flags = (create_rw == 1) ? (O_RDWR | O_CREAT | O_TRUNC)
              : (create_rw == 2) ? O_RDWR
                                 : O_RDONLY;
    int fd = open(p, flags, 0644);
#endif
    free(p);
    return (int64_t)fd;
}

int64_t pal_uring_close_file(int64_t fd) {
    if (fd < 0) return -1;
#ifdef _WIN32
    return (int64_t)_close((int)fd);
#else
    return (int64_t)close((int)fd);
#endif
}

static int64_t uring_enqueue_op(ArvelIoRing* r, int op_kind, int fd, int64_t offset, int64_t len, int32_t buf_idx) {
    if (!r) return -1;
    if (buf_idx >= 0) {
        if ((uint32_t)buf_idx >= r->buf_count) return -1;
        r->buf_state[buf_idx] = 2; /* kernel-leased until CQE */
        r->leased_count++;
    }
    uint64_t op_id = r->next_op_id++;
    uint64_t user_data = ((uint64_t)(uint32_t)(buf_idx + 1) << 32) | (op_id & 0xFFFFFFFFu);

#ifdef __linux__
    if (r->kernel_active) {
        uint32_t tail = *r->sq_tail;
        uint32_t idx = tail & *r->sq_mask;
        struct io_uring_sqe* sqe = &r->sqes[idx];
        memset(sqe, 0, sizeof(*sqe));
        sqe->user_data = user_data;
        int use_fixed_fd = (r->files_registered && fd == r->reg_fd);
        if (op_kind == 1) {
            sqe->opcode = r->buffers_registered ? IORING_OP_READ_FIXED : IORING_OP_READ;
            sqe->fd = use_fixed_fd ? 0 : fd;
            if (use_fixed_fd) sqe->flags |= IOSQE_FIXED_FILE;
            sqe->addr = (uint64_t)(uintptr_t)(r->slab + (size_t)buf_idx * (size_t)r->buf_size);
            sqe->len = (uint32_t)len;
            sqe->off = (uint64_t)offset;
            if (r->buffers_registered) sqe->buf_index = (uint16_t)buf_idx;
        } else if (op_kind == 2) {
            sqe->opcode = r->buffers_registered ? IORING_OP_WRITE_FIXED : IORING_OP_WRITE;
            sqe->fd = use_fixed_fd ? 0 : fd;
            if (use_fixed_fd) sqe->flags |= IOSQE_FIXED_FILE;
            sqe->addr = (uint64_t)(uintptr_t)(r->slab + (size_t)buf_idx * (size_t)r->buf_size);
            sqe->len = (uint32_t)len;
            sqe->off = (uint64_t)offset;
            if (r->buffers_registered) sqe->buf_index = (uint16_t)buf_idx;
        } else if (op_kind == 3) {
            sqe->opcode = IORING_OP_FSYNC;
            sqe->fd = use_fixed_fd ? 0 : fd;
            if (use_fixed_fd) sqe->flags |= IOSQE_FIXED_FILE;
        } else {
            sqe->opcode = IORING_OP_NOP;
        }
        r->sq_array[idx] = idx;
        atomic_thread_fence(memory_order_release);
        *r->sq_tail = tail + 1;
        r->pending_submit++;
        r->in_flight++;
        return (int64_t)op_id;
    }
#endif

    if (r->fb_count >= ARVEL_URING_MAX_OPS) return -1;
    uint32_t slot = r->fb_tail % ARVEL_URING_MAX_OPS;
    r->fb_ops[slot] = (ArvelUringFallbackOp){ op_kind, fd, offset, len, buf_idx, 0, 0 };
    r->fb_tail++;
    r->fb_count++;
    r->pending_submit++;
    r->in_flight++;
    return (int64_t)op_id;
}

int64_t pal_uring_submit_read(int64_t ring, int64_t fd, int64_t offset, int64_t len, int64_t buf_handle) {
    return uring_enqueue_op((ArvelIoRing*)(uintptr_t)ring, 1, (int)fd, offset, len, (int32_t)buf_handle);
}
int64_t pal_uring_submit_write(int64_t ring, int64_t fd, int64_t offset, int64_t len, int64_t buf_handle) {
    return uring_enqueue_op((ArvelIoRing*)(uintptr_t)ring, 2, (int)fd, offset, len, (int32_t)buf_handle);
}

/* V8-ENGINE-DOMINANCE Pillar 2: Linked IOSQE_IO_LINK (WRITE_FIXED -> FSYNC) in ONE io_uring_enter syscall */
int64_t pal_uring_submit_write_fsync_linked(int64_t ring_i64, int64_t fd_i64, int64_t offset, int64_t len, int64_t buf_handle) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    int32_t bidx = (int32_t)buf_handle;
    if (!r || bidx < 0 || (uint32_t)bidx >= r->buf_count) return -1;
    r->buf_state[bidx] = 2; /* kernel-leased until linked CQE completes */
    r->leased_count++;

#ifdef __linux__
    if (r->kernel_active) {
        uint32_t mask = *r->sq_mask;
        uint32_t tail = *r->sq_tail;
        uint32_t i0 = tail & mask;
        uint32_t i1 = (tail + 1u) & mask;

        int use_fixed_fd = (r->files_registered && (int)fd_i64 == r->reg_fd);
        struct io_uring_sqe* sqe0 = &r->sqes[i0];
        memset(sqe0, 0, sizeof(*sqe0));
        sqe0->opcode = r->buffers_registered ? IORING_OP_WRITE_FIXED : IORING_OP_WRITE;
        sqe0->flags = IOSQE_IO_LINK | (use_fixed_fd ? IOSQE_FIXED_FILE : 0);
        sqe0->fd = use_fixed_fd ? 0 : (int)fd_i64;
        sqe0->addr = (uint64_t)(uintptr_t)(r->slab + (size_t)bidx * (size_t)r->buf_size);
        sqe0->len = (uint32_t)len;
        sqe0->off = (uint64_t)offset;
        if (r->buffers_registered) sqe0->buf_index = (uint16_t)bidx;
        sqe0->user_data = ((uint64_t)(uint32_t)(bidx + 1) << 32) | 1u;
        r->sq_array[i0] = i0;

        struct io_uring_sqe* sqe1 = &r->sqes[i1];
        memset(sqe1, 0, sizeof(*sqe1));
        sqe1->opcode = IORING_OP_FSYNC;
        sqe1->flags = use_fixed_fd ? IOSQE_FIXED_FILE : 0;
        sqe1->fd = use_fixed_fd ? 0 : (int)fd_i64;
        sqe1->user_data = 2u;
        r->sq_array[i1] = i1;

        atomic_thread_fence(memory_order_release);
        *r->sq_tail = tail + 2u;
        (void)sys_io_uring_enter(r->ring_fd, 2u, 2u, IORING_ENTER_GETEVENTS);
        atomic_thread_fence(memory_order_acquire);
        *r->cq_head = *r->cq_head + 2u;
        r->buf_state[bidx] = 1;
        if (r->leased_count > 0) r->leased_count--;
        return buf_handle;
    }
#endif
    const uint8_t* src = r->slab + (size_t)bidx * (size_t)r->buf_size;
#ifdef _WIN32
    _lseeki64((int)fd_i64, offset, SEEK_SET);
    (void)_write((int)fd_i64, src, (unsigned int)len);
    _commit((int)fd_i64);
#else
    (void)pwrite((int)fd_i64, src, (size_t)len, (off_t)offset);
    (void)fsync((int)fd_i64);
#endif
    r->buf_state[bidx] = 1;
    if (r->leased_count > 0) r->leased_count--;
    return buf_handle;
}
int64_t pal_uring_submit_fsync(int64_t ring, int64_t fd) {
    return uring_enqueue_op((ArvelIoRing*)(uintptr_t)ring, 3, (int)fd, 0, 0, -1);
}
int64_t pal_uring_submit_nop(int64_t ring) {
    return uring_enqueue_op((ArvelIoRing*)(uintptr_t)ring, 4, -1, 0, 0, -1);
}

int64_t pal_uring_submit_batch(int64_t ring_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r || r->pending_submit <= 0) return 0;
    int32_t n = r->pending_submit;
#ifdef __linux__
    if (r->kernel_active) {
        int ret = sys_io_uring_enter(r->ring_fd, (uint32_t)n, 0, 0);
        r->pending_submit = 0;
        return (int64_t)(ret >= 0 ? ret : 0);
    }
#endif
    /* Execute fallback ops synchronously in batch */
    for (uint32_t k = 0; k < r->fb_count; k++) {
        uint32_t idx = (r->fb_head + k) % ARVEL_URING_MAX_OPS;
        ArvelUringFallbackOp* op = &r->fb_ops[idx];
        if (op->completed) continue;
        if (op->op_kind == 1) {
            uint8_t* dst = r->slab + (size_t)op->buf_idx * (size_t)r->buf_size;
#ifdef _WIN32
            _lseeki64(op->fd, op->offset, SEEK_SET);
            op->result = (int64_t)_read(op->fd, dst, (unsigned int)op->len);
#else
            op->result = (int64_t)pread(op->fd, dst, (size_t)op->len, (off_t)op->offset);
#endif
        } else if (op->op_kind == 2) {
            const uint8_t* src = r->slab + (size_t)op->buf_idx * (size_t)r->buf_size;
#ifdef _WIN32
            _lseeki64(op->fd, op->offset, SEEK_SET);
            op->result = (int64_t)_write(op->fd, src, (unsigned int)op->len);
#else
            op->result = (int64_t)pwrite(op->fd, src, (size_t)op->len, (off_t)op->offset);
#endif
        } else if (op->op_kind == 3) {
#ifdef _WIN32
            op->result = (int64_t)_commit(op->fd);
#else
            op->result = (int64_t)fsync(op->fd);
#endif
        } else {
            op->result = 0;
        }
        op->completed = 1;
    }
    r->pending_submit = 0;
    return (int64_t)n;
}

int64_t pal_uring_submit_and_wait(int64_t ring_i64, int64_t min_complete) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r) return 0;
    uint32_t mc = (min_complete > 0) ? (uint32_t)min_complete : 0u;
#ifdef __linux__
    if (r->kernel_active) {
        uint32_t to_sub = (r->pending_submit > 0) ? (uint32_t)r->pending_submit : 0u;
        r->pending_submit = 0;
        uint32_t flags = (mc > 0) ? IORING_ENTER_GETEVENTS : 0u;
        int ret = sys_io_uring_enter(r->ring_fd, to_sub, mc, flags);
        return (int64_t)(ret >= 0 ? ret : 0);
    }
#endif
    if (r->pending_submit > 0) {
        return pal_uring_submit_batch(ring_i64);
    }
    return 0;
}

int64_t pal_uring_wait_one(int64_t ring_i64, int64_t cancel_tok, int64_t out_res_ptr) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r || r->in_flight <= 0) return -1;
    if (cancel_tok != 0 && rt_cancel_is_cancelled(cancel_tok) != 0) {
        pal_uring_cancel_and_drain(ring_i64, cancel_tok);
        if (out_res_ptr != 0) *(int64_t*)(uintptr_t)out_res_ptr = -125; /* -ECANCELED */
        return -1;
    }
#ifdef __linux__
    if (r->kernel_active) {
        if (r->pending_submit > 0) {
            uint32_t to_sub = (uint32_t)r->pending_submit;
            r->pending_submit = 0;
            (void)sys_io_uring_enter(r->ring_fd, to_sub, 1, IORING_ENTER_GETEVENTS);
        }
        uint32_t head = *r->cq_head;
        while (head == atomic_load_explicit((_Atomic uint32_t*)r->cq_tail, memory_order_acquire)) {
            int ret = sys_io_uring_enter(r->ring_fd, 0, 1, IORING_ENTER_GETEVENTS);
            if (ret < 0 && errno != EINTR) break;
        }
        struct io_uring_cqe* cqe = &r->cqes[head & *r->cq_mask];
        int32_t res = cqe->res;
        int32_t buf_idx = (int32_t)(cqe->user_data >> 32) - 1;
        atomic_store_explicit((_Atomic uint32_t*)r->cq_head, head + 1, memory_order_release);
        r->in_flight--;
        if (buf_idx >= 0 && (uint32_t)buf_idx < r->buf_count) {
            r->buf_state[buf_idx] = 1; /* returned to caller ownership */
            r->leased_count--;
        }
        if (out_res_ptr != 0) *(int64_t*)(uintptr_t)out_res_ptr = (int64_t)res;
        return (int64_t)buf_idx;
    }
#endif
    if (r->pending_submit > 0) {
        pal_uring_submit_batch(ring_i64);
    }
    if (r->fb_count == 0) return -1;
    uint32_t slot = r->fb_head % ARVEL_URING_MAX_OPS;
    ArvelUringFallbackOp op = r->fb_ops[slot];
    r->fb_head++;
    r->fb_count--;
    r->in_flight--;
    if (op.buf_idx >= 0 && (uint32_t)op.buf_idx < r->buf_count) {
        r->buf_state[op.buf_idx] = 1;
        r->leased_count--;
    }
    if (out_res_ptr != 0) *(int64_t*)(uintptr_t)out_res_ptr = op.result;
    return (int64_t)op.buf_idx;
}

int64_t pal_uring_cancel_and_drain(int64_t ring_i64, int64_t cancel_tok) {
    (void)cancel_tok;
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r) return 0;
    if (r->pending_submit > 0) {
        pal_uring_submit_batch(ring_i64);
    }
    int64_t drained = 0;
#ifdef __linux__
    if (r->kernel_active && r->in_flight > 0) {
        /* Submit IORING_OP_ASYNC_CANCEL(IORING_ASYNC_CANCEL_ALL) and drain all CQEs */
        uint32_t tail = *r->sq_tail;
        uint32_t idx = tail & *r->sq_mask;
        struct io_uring_sqe* sqe = &r->sqes[idx];
        memset(sqe, 0, sizeof(*sqe));
        sqe->opcode = IORING_OP_ASYNC_CANCEL;
        sqe->cancel_flags = IORING_ASYNC_CANCEL_ALL;
        sqe->user_data = 0;
        r->sq_array[idx] = idx;
        atomic_thread_fence(memory_order_release);
        *r->sq_tail = tail + 1;
        r->in_flight++;
        sys_io_uring_enter(r->ring_fd, 1, (uint32_t)r->in_flight, IORING_ENTER_GETEVENTS);
        while (r->in_flight > 0) {
            int64_t dummy = 0;
            int64_t bh = pal_uring_wait_one(ring_i64, 0, (int64_t)(uintptr_t)&dummy);
            if (bh >= 0) pal_uring_buf_release(ring_i64, bh);
            drained++;
        }
        return drained;
    }
#endif
    while (r->in_flight > 0) {
        int64_t dummy = 0;
        int64_t bh = pal_uring_wait_one(ring_i64, 0, (int64_t)(uintptr_t)&dummy);
        if (bh >= 0) pal_uring_buf_release(ring_i64, bh);
        drained++;
    }
    return drained;
}

int64_t pal_uring_drop(int64_t ring_i64) {
    ArvelIoRing* r = (ArvelIoRing*)(uintptr_t)ring_i64;
    if (!r) return 0;
    /* Mandatory deterministic CQE drain BEFORE freeing any leased buffers or ring memory! */
    pal_uring_cancel_and_drain(ring_i64, 0);
#ifdef __linux__
    if (r->kernel_active) {
        if (r->buffers_registered) {
            sys_io_uring_register(r->ring_fd, IORING_UNREGISTER_BUFFERS, NULL, 0);
        }
        if (r->sqes) munmap(r->sqes, r->sqes_sz);
        if (r->cq_ptr && r->cq_ptr != r->sq_ptr) munmap(r->cq_ptr, r->cq_sz);
        if (r->sq_ptr) munmap(r->sq_ptr, r->sq_sz);
        if (r->ring_fd >= 0) close(r->ring_fd);
    }
#endif
    free(r->slab);
    free(r);
    return 0;
}
