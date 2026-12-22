#ifndef ARVEL_PAL_URING_H
#define ARVEL_PAL_URING_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * ARVEL V7-BATCH-1 Pillar 3: sink-Leased, CancelToken-Safe Zero-Copy io_uring
 *
 * Uses direct Linux io_uring syscalls (<linux/io_uring.h> + syscall(), zero liburing dep)
 * with IORING_SETUP_COOP_TASKRUN | IORING_SETUP_SINGLE_ISSUER when permitted by the kernel,
 * and falls back cleanly on seccomp-restricted kernels or Windows/macOS while preserving
 * identical buffer-lease and cancellation-drain semantics.
 */
int64_t pal_uring_new(int64_t entries, int64_t buf_count, int64_t buf_size);
int64_t pal_uring_kernel_active(int64_t ring);
int64_t pal_uring_register_buffers(int64_t ring);
int64_t pal_uring_fixed_bufs_active(int64_t ring);
int64_t pal_uring_register_file(int64_t ring, int64_t fd);
int64_t pal_uring_fixed_files_active(int64_t ring);
int64_t pal_uring_unregister_files(int64_t ring);
int64_t pal_uring_leased_count(int64_t ring);
int64_t pal_uring_acquire_buf(int64_t ring);
int64_t pal_uring_buf_ptr(int64_t ring, int64_t buf_handle);
int64_t pal_uring_buf_release(int64_t ring, int64_t buf_handle);
int64_t pal_uring_open_file(int64_t path_ptr, int64_t path_len, int64_t create_rw);
int64_t pal_uring_close_file(int64_t fd);
int64_t pal_uring_submit_read(int64_t ring, int64_t fd, int64_t offset, int64_t len, int64_t buf_handle);
int64_t pal_uring_submit_write(int64_t ring, int64_t fd, int64_t offset, int64_t len, int64_t buf_handle);
int64_t pal_uring_submit_write_fsync_linked(int64_t ring, int64_t fd, int64_t offset, int64_t len, int64_t buf_handle);
int64_t pal_uring_submit_fsync(int64_t ring, int64_t fd);
int64_t pal_uring_submit_nop(int64_t ring);
int64_t pal_uring_submit_batch(int64_t ring);
int64_t pal_uring_submit_and_wait(int64_t ring, int64_t min_complete);
int64_t pal_uring_wait_one(int64_t ring, int64_t cancel_tok, int64_t out_res_ptr);
int64_t pal_uring_cancel_and_drain(int64_t ring, int64_t cancel_tok);
int64_t pal_uring_drop(int64_t ring);

#ifdef __cplusplus
}
#endif

#endif /* ARVEL_PAL_URING_H */
