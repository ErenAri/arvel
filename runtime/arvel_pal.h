/*
 * ARVEL Minimal OS Platform Abstraction Layer (PAL) — V3-BATCH-2
 *
 * Confined strictly to thin OS syscall / POSIX + Winsock bindings:
 *   - Memory & raw byte/word access (used by pure-ARVEL std::vec, std::str, std::map)
 *   - Console I/O (stdout/stderr/stdin)
 *   - Filesystem (read/write/exists/remove)
 *   - Environment & Monotonic Clock
 *   - Sync primitives (Mutex, bounded cancellable MPSC Channel)
 *   - Non-blocking Cancellable I/O Reactor:
 *       Linux:   epoll + eventfd wakeup (0 busy-wait, <1 ms CancelToken wakeup)
 *       Windows: WSAPoll + loopback wakeup socket (0 busy-wait, <1 ms CancelToken wakeup)
 */

#ifndef ARVEL_PAL_H
#define ARVEL_PAL_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Status codes returned by PAL I/O & Sync functions */
#define ARVEL_PAL_OK         0
#define ARVEL_PAL_ERR       -1
#define ARVEL_PAL_CANCELLED -2
#define ARVEL_PAL_CLOSED    -3

/* ---- Memory & Raw Access ---- */
int64_t pal_alloc(int64_t size_bytes);
int64_t pal_realloc(int64_t ptr_i64, int64_t new_size_bytes);
int64_t pal_free(int64_t ptr_i64);
int64_t pal_memcpy(int64_t dst, int64_t src, int64_t len);
int64_t pal_memcmp(int64_t a, int64_t b, int64_t len);
int64_t pal_cstr_len(int64_t cstr_ptr);
int64_t pal_load_u8(int64_t ptr);
int64_t pal_store_u8(int64_t ptr, int64_t val);
int64_t pal_load_i64(int64_t ptr);
int64_t pal_store_i64(int64_t ptr, int64_t val);

/* ---- Console I/O ---- */
int64_t pal_write_stdout(int64_t ptr, int64_t len);
int64_t pal_write_stderr(int64_t ptr, int64_t len);
int64_t pal_read_stdin(int64_t buf_ptr, int64_t cap);

/* ---- Filesystem ---- */
int64_t pal_fs_read_file(int64_t path_ptr, int64_t path_len, int64_t out_len_ptr);
int64_t pal_fs_write_file(int64_t path_ptr, int64_t path_len, int64_t data_ptr, int64_t data_len);
int64_t pal_fs_exists(int64_t path_ptr, int64_t path_len);
int64_t pal_fs_remove(int64_t path_ptr, int64_t path_len);
int64_t pal_mmap_readonly(int64_t path_ptr, int64_t path_len, int64_t out_len_ptr);
int64_t pal_munmap(int64_t ptr, int64_t len);

/* ---- Environment & Monotonic Time ---- */
void    pal_env_init(int argc, char** argv);
int64_t pal_env_argc(void);
int64_t pal_env_argv(int64_t index);
int64_t pal_env_var(int64_t name_ptr, int64_t name_len, int64_t out_len_ptr);
int64_t pal_time_monotonic_ns(void);
int64_t pal_sleep_ms(int64_t ms);

/* ---- Synchronization (Mutex + Bounded Cancellable MPSC Channel) ---- */
int64_t pal_mutex_new(void);
int64_t pal_mutex_lock(int64_t mu);
int64_t pal_mutex_unlock(int64_t mu);
int64_t pal_mutex_drop(int64_t mu);

int64_t pal_chan_new(int64_t cap);
int64_t pal_chan_send(int64_t ch, int64_t val, int64_t cancel_tok);
int64_t pal_chan_recv(int64_t ch, int64_t cancel_tok, int64_t out_val_ptr);
int64_t pal_chan_close(int64_t ch);
int64_t pal_chan_drop(int64_t ch);

/* ---- Non-Blocking Cancellable I/O Reactor & TCP ---- */
int64_t pal_tcp_bind(int64_t port);
int64_t pal_tcp_local_port(int64_t listener);
int64_t pal_tcp_accept(int64_t listener, int64_t cancel_tok);
int64_t pal_tcp_listener_close(int64_t listener);

int64_t pal_tcp_connect(int64_t host_ptr, int64_t host_len, int64_t port, int64_t cancel_tok);
int64_t pal_tcp_read(int64_t stream, int64_t buf_ptr, int64_t cap, int64_t cancel_tok);
int64_t pal_tcp_write_all(int64_t stream, int64_t buf_ptr, int64_t len, int64_t cancel_tok);
int64_t pal_tcp_shutdown(int64_t stream);
int64_t pal_tcp_close(int64_t stream);

/* ---- Lightweight Thread Scope Shims for ARVEL source ---- */
int64_t pal_scope_new(void);
int64_t pal_scope_cancel_token(int64_t scope);
int64_t pal_scope_cancel(int64_t scope);
int64_t pal_scope_join_all(int64_t scope);
int64_t pal_scope_drop(int64_t scope);
int64_t pal_open_socket_count(void);

#ifdef __cplusplus
}
#endif

#endif /* ARVEL_PAL_H */
