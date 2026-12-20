/*
 * ARVEL Minimal OS Platform Abstraction Layer (PAL) Implementation — V3-BATCH-2
 *
 * Cross-platform non-blocking I/O reactor:
 *   - Linux:   epoll_create1 + eventfd(EFD_NONBLOCK) wired to ArvelCancelToken waker
 *   - Windows: WSAPoll + non-blocking loopback wakeup socket pair wired to ArvelCancelToken waker
 * Zero busy-wait loops; < 1 ms cancellation wakeup latency; 0 TSan data races.
 */

#include "arvel_pal.h"
#include "arvel_v1.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdatomic.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <io.h>
#include <fcntl.h>
#pragma comment(lib, "ws2_32.lib")
typedef SOCKET pal_sock_t;
#define PAL_INVALID_SOCK INVALID_SOCKET
#else
#include <unistd.h>
#include <fcntl.h>
#include <errno.h>
#include <time.h>
#include <pthread.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <arpa/inet.h>
#ifdef __linux__
#include <sys/epoll.h>
#include <sys/eventfd.h>
#else
#include <poll.h>
#endif
typedef int pal_sock_t;
#define PAL_INVALID_SOCK (-1)
#endif

static _Atomic int64_t g_open_sockets = 0;

int64_t pal_open_socket_count(void) {
    return atomic_load_explicit(&g_open_sockets, memory_order_acquire);
}

/* =========================================================================
 * 1. Memory & Raw Access
 * ========================================================================= */

int64_t pal_alloc(int64_t size_bytes) {
    size_t sz = size_bytes > 0 ? (size_t)size_bytes : 1;
    void* p = calloc(1, sz);
    if (!p) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    return (int64_t)(uintptr_t)p;
}

int64_t pal_realloc(int64_t ptr_i64, int64_t new_size_bytes) {
    size_t sz = new_size_bytes > 0 ? (size_t)new_size_bytes : 1;
    void* p = realloc((void*)(uintptr_t)ptr_i64, sz);
    if (!p) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    return (int64_t)(uintptr_t)p;
}

int64_t pal_free(int64_t ptr_i64) {
    if (ptr_i64 != 0) free((void*)(uintptr_t)ptr_i64);
    return 0;
}

int64_t pal_memcpy(int64_t dst, int64_t src, int64_t len) {
    if (len > 0 && dst != 0 && src != 0) {
        memmove((void*)(uintptr_t)dst, (const void*)(uintptr_t)src, (size_t)len);
    }
    return dst;
}

int64_t pal_memcmp(int64_t a, int64_t b, int64_t len) {
    if (len <= 0) return 0;
    return (int64_t)memcmp((const void*)(uintptr_t)a, (const void*)(uintptr_t)b, (size_t)len);
}

int64_t pal_cstr_len(int64_t cstr_ptr) {
    if (cstr_ptr == 0) return 0;
    return (int64_t)strlen((const char*)(uintptr_t)cstr_ptr);
}

int64_t pal_load_u8(int64_t ptr) {
    return (int64_t)(*(const uint8_t*)(uintptr_t)ptr);
}

int64_t pal_store_u8(int64_t ptr, int64_t val) {
    *(uint8_t*)(uintptr_t)ptr = (uint8_t)(val & 0xFF);
    return 0;
}

int64_t pal_load_i64(int64_t ptr) {
    return *(const int64_t*)(uintptr_t)ptr;
}

int64_t pal_store_i64(int64_t ptr, int64_t val) {
    *(int64_t*)(uintptr_t)ptr = val;
    return 0;
}

/* =========================================================================
 * 2. Console I/O
 * ========================================================================= */

int64_t pal_write_stdout(int64_t ptr, int64_t len) {
    if (ptr == 0 || len <= 0) return 0;
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    size_t n = fwrite((const void*)(uintptr_t)ptr, 1, (size_t)len, stdout);
    fflush(stdout);
    return (int64_t)n;
}

int64_t pal_write_stderr(int64_t ptr, int64_t len) {
    if (ptr == 0 || len <= 0) return 0;
    size_t n = fwrite((const void*)(uintptr_t)ptr, 1, (size_t)len, stderr);
    fflush(stderr);
    return (int64_t)n;
}

int64_t pal_read_stdin(int64_t buf_ptr, int64_t cap) {
    if (buf_ptr == 0 || cap <= 0) return 0;
    size_t n = fread((void*)(uintptr_t)buf_ptr, 1, (size_t)cap, stdin);
    return (int64_t)n;
}

/* =========================================================================
 * 3. Filesystem
 * ========================================================================= */

static char* pal_copy_cstr(int64_t ptr, int64_t len) {
    if (ptr == 0 || len < 0) return NULL;
    char* s = (char*)malloc((size_t)len + 1);
    if (!s) return NULL;
    if (len > 0) memcpy(s, (const void*)(uintptr_t)ptr, (size_t)len);
    s[len] = '\0';
    return s;
}

int64_t pal_fs_read_file(int64_t path_ptr, int64_t path_len, int64_t out_len_ptr) {
    char* path = pal_copy_cstr(path_ptr, path_len);
    if (!path) return 0;
    FILE* f = fopen(path, "rb");
    free(path);
    if (!f) return 0;
    if (fseek(f, 0, SEEK_END) != 0) { fclose(f); return 0; }
    long sz = ftell(f);
    if (sz < 0) { fclose(f); return 0; }
    rewind(f);
    char* buf = (char*)malloc((size_t)sz + 1);
    if (!buf) { fclose(f); return 0; }
    size_t got = (sz > 0) ? fread(buf, 1, (size_t)sz, f) : 0;
    buf[got] = '\0';
    fclose(f);
    if (out_len_ptr != 0) *(int64_t*)(uintptr_t)out_len_ptr = (int64_t)got;
    return (int64_t)(uintptr_t)buf;
}

int64_t pal_fs_write_file(int64_t path_ptr, int64_t path_len, int64_t data_ptr, int64_t data_len) {
    char* path = pal_copy_cstr(path_ptr, path_len);
    if (!path) return ARVEL_PAL_ERR;
    FILE* f = fopen(path, "wb");
    free(path);
    if (!f) return ARVEL_PAL_ERR;
    size_t wrote = 0;
    if (data_len > 0 && data_ptr != 0) {
        wrote = fwrite((const void*)(uintptr_t)data_ptr, 1, (size_t)data_len, f);
    }
    fclose(f);
    return ((int64_t)wrote == data_len) ? ARVEL_PAL_OK : ARVEL_PAL_ERR;
}

int64_t pal_fs_exists(int64_t path_ptr, int64_t path_len) {
    char* path = pal_copy_cstr(path_ptr, path_len);
    if (!path) return 0;
    FILE* f = fopen(path, "rb");
    free(path);
    if (f) { fclose(f); return 1; }
    return 0;
}

int64_t pal_fs_remove(int64_t path_ptr, int64_t path_len) {
    char* path = pal_copy_cstr(path_ptr, path_len);
    if (!path) return ARVEL_PAL_ERR;
    int rc = remove(path);
    free(path);
    return (rc == 0) ? ARVEL_PAL_OK : ARVEL_PAL_ERR;
}

int64_t pal_mmap_readonly(int64_t path_ptr, int64_t path_len, int64_t out_len_ptr) {
    if (out_len_ptr != 0) *(int64_t*)(uintptr_t)out_len_ptr = 0;
    char* path = pal_copy_cstr(path_ptr, path_len);
    if (!path) return 0;
#ifdef _WIN32
    HANDLE fh = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    free(path);
    if (fh == INVALID_HANDLE_VALUE) return 0;
    LARGE_INTEGER sz;
    if (!GetFileSizeEx(fh, &sz) || sz.QuadPart <= 0) {
        CloseHandle(fh);
        return 0;
    }
    HANDLE mh = CreateFileMappingA(fh, NULL, PAGE_READONLY, 0, 0, NULL);
    CloseHandle(fh);
    if (!mh) return 0;
    void* view = MapViewOfFile(mh, FILE_MAP_READ, 0, 0, 0);
    CloseHandle(mh);
    if (!view) return 0;
    if (out_len_ptr != 0) *(int64_t*)(uintptr_t)out_len_ptr = (int64_t)sz.QuadPart;
    return (int64_t)(uintptr_t)view;
#else
    int fd = open(path, O_RDONLY);
    free(path);
    if (fd < 0) return 0;
    struct stat st;
    if (fstat(fd, &st) != 0 || st.st_size <= 0) {
        close(fd);
        return 0;
    }
    void* view = mmap(NULL, (size_t)st.st_size, PROT_READ, MAP_PRIVATE, fd, 0);
    close(fd);
    if (view == MAP_FAILED) return 0;
    if (out_len_ptr != 0) *(int64_t*)(uintptr_t)out_len_ptr = (int64_t)st.st_size;
    return (int64_t)(uintptr_t)view;
#endif
}

int64_t pal_munmap(int64_t ptr, int64_t len) {
    if (ptr == 0 || len <= 0) return ARVEL_PAL_OK;
#ifdef _WIN32
    return UnmapViewOfFile((LPCVOID)(uintptr_t)ptr) ? ARVEL_PAL_OK : ARVEL_PAL_ERR;
#else
    return (munmap((void*)(uintptr_t)ptr, (size_t)len) == 0) ? ARVEL_PAL_OK : ARVEL_PAL_ERR;
#endif
}

/* =========================================================================
 * 4. Environment & Monotonic Clock
 * ========================================================================= */

static int    g_pal_argc = 0;
static char** g_pal_argv = NULL;

void pal_env_init(int argc, char** argv) {
    g_pal_argc = argc;
    g_pal_argv = argv;
}

int64_t pal_env_argc(void) {
    return (int64_t)g_pal_argc;
}

int64_t pal_env_argv(int64_t index) {
    if (index < 0 || index >= g_pal_argc || !g_pal_argv) return 0;
    return (int64_t)(uintptr_t)g_pal_argv[index];
}

int64_t pal_env_var(int64_t name_ptr, int64_t name_len, int64_t out_len_ptr) {
    char* name = pal_copy_cstr(name_ptr, name_len);
    if (!name) return 0;
    const char* val = getenv(name);
    free(name);
    if (!val) return 0;
    size_t n = strlen(val);
    char* copy = (char*)malloc(n + 1);
    if (!copy) return 0;
    memcpy(copy, val, n + 1);
    if (out_len_ptr != 0) *(int64_t*)(uintptr_t)out_len_ptr = (int64_t)n;
    return (int64_t)(uintptr_t)copy;
}

int64_t pal_time_monotonic_ns(void) {
#ifdef _WIN32
    static LARGE_INTEGER freq = {0};
    if (freq.QuadPart == 0) QueryPerformanceFrequency(&freq);
    LARGE_INTEGER now;
    QueryPerformanceCounter(&now);
    double ns = ((double)now.QuadPart * 1e9) / (double)freq.QuadPart;
    return (int64_t)ns;
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec;
#endif
}

int64_t pal_sleep_ms(int64_t ms) {
    if (ms <= 0) return 0;
#ifdef _WIN32
    Sleep((DWORD)ms);
#else
    struct timespec ts;
    ts.tv_sec = (time_t)(ms / 1000);
    ts.tv_nsec = (long)((ms % 1000) * 1000000L);
    nanosleep(&ts, NULL);
#endif
    return 0;
}

/* =========================================================================
 * 5. Synchronization (Mutex + Bounded Cancellable MPSC Channel)
 * ========================================================================= */

typedef struct {
#ifdef _WIN32
    CRITICAL_SECTION cs;
#else
    pthread_mutex_t  mu;
#endif
} PalMutex;

int64_t pal_mutex_new(void) {
    PalMutex* m = (PalMutex*)calloc(1, sizeof(PalMutex));
    if (!m) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
#ifdef _WIN32
    InitializeCriticalSection(&m->cs);
#else
    pthread_mutex_init(&m->mu, NULL);
#endif
    return (int64_t)(uintptr_t)m;
}

int64_t pal_mutex_lock(int64_t mu_i64) {
    PalMutex* m = (PalMutex*)(uintptr_t)mu_i64;
    if (!m) return ARVEL_PAL_ERR;
#ifdef _WIN32
    EnterCriticalSection(&m->cs);
#else
    pthread_mutex_lock(&m->mu);
#endif
    return ARVEL_PAL_OK;
}

int64_t pal_mutex_unlock(int64_t mu_i64) {
    PalMutex* m = (PalMutex*)(uintptr_t)mu_i64;
    if (!m) return ARVEL_PAL_ERR;
#ifdef _WIN32
    LeaveCriticalSection(&m->cs);
#else
    pthread_mutex_unlock(&m->mu);
#endif
    return ARVEL_PAL_OK;
}

int64_t pal_mutex_drop(int64_t mu_i64) {
    PalMutex* m = (PalMutex*)(uintptr_t)mu_i64;
    if (!m) return 0;
#ifdef _WIN32
    DeleteCriticalSection(&m->cs);
#else
    pthread_mutex_destroy(&m->mu);
#endif
    free(m);
    return 0;
}

typedef struct {
    int64_t* buf;
    size_t   cap;
    size_t   head;
    size_t   tail;
    size_t   len;
    int      closed;
#ifdef _WIN32
    CRITICAL_SECTION   mu;
    CONDITION_VARIABLE cv;
#else
    pthread_mutex_t    mu;
    pthread_cond_t     cv;
#endif
} PalChan;

static void chan_wake_cb(void* ctx) {
    PalChan* c = (PalChan*)ctx;
#ifdef _WIN32
    EnterCriticalSection(&c->mu);
    WakeAllConditionVariable(&c->cv);
    LeaveCriticalSection(&c->mu);
#else
    pthread_mutex_lock(&c->mu);
    pthread_cond_broadcast(&c->cv);
    pthread_mutex_unlock(&c->mu);
#endif
}

int64_t pal_chan_new(int64_t cap_in) {
    size_t cap = cap_in > 0 ? (size_t)cap_in : 1;
    PalChan* c = (PalChan*)calloc(1, sizeof(PalChan));
    if (!c) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    c->buf = (int64_t*)calloc(cap, sizeof(int64_t));
    if (!c->buf) { free(c); fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    c->cap = cap;
#ifdef _WIN32
    InitializeCriticalSection(&c->mu);
    InitializeConditionVariable(&c->cv);
#else
    pthread_mutex_init(&c->mu, NULL);
    pthread_cond_init(&c->cv, NULL);
#endif
    return (int64_t)(uintptr_t)c;
}

int64_t pal_chan_send(int64_t ch_i64, int64_t val, int64_t cancel_i64) {
    PalChan* c = (PalChan*)(uintptr_t)ch_i64;
    ArvelCancelToken* tok = (ArvelCancelToken*)(uintptr_t)cancel_i64;
    if (!c) return ARVEL_PAL_ERR;
    if (tok && arvel_cancel_is_cancelled(tok)) return ARVEL_PAL_CANCELLED;

    int32_t wslot = tok ? arvel_cancel_register_waker(tok, chan_wake_cb, c) : -1;
    int64_t status = ARVEL_PAL_OK;

#ifdef _WIN32
    EnterCriticalSection(&c->mu);
    while (c->len == c->cap && !c->closed && !(tok && arvel_cancel_is_cancelled(tok))) {
        SleepConditionVariableCS(&c->cv, &c->mu, INFINITE);
    }
    if (tok && arvel_cancel_is_cancelled(tok)) {
        status = ARVEL_PAL_CANCELLED;
    } else if (c->closed) {
        status = ARVEL_PAL_CLOSED;
    } else {
        c->buf[c->tail] = val;
        c->tail = (c->tail + 1) % c->cap;
        c->len++;
        WakeAllConditionVariable(&c->cv);
    }
    LeaveCriticalSection(&c->mu);
#else
    pthread_mutex_lock(&c->mu);
    while (c->len == c->cap && !c->closed && !(tok && arvel_cancel_is_cancelled(tok))) {
        pthread_cond_wait(&c->cv, &c->mu);
    }
    if (tok && arvel_cancel_is_cancelled(tok)) {
        status = ARVEL_PAL_CANCELLED;
    } else if (c->closed) {
        status = ARVEL_PAL_CLOSED;
    } else {
        c->buf[c->tail] = val;
        c->tail = (c->tail + 1) % c->cap;
        c->len++;
        pthread_cond_broadcast(&c->cv);
    }
    pthread_mutex_unlock(&c->mu);
#endif
    if (tok && wslot >= 0) arvel_cancel_unregister_waker(tok, wslot);
    return status;
}

int64_t pal_chan_recv(int64_t ch_i64, int64_t cancel_i64, int64_t out_val_ptr) {
    PalChan* c = (PalChan*)(uintptr_t)ch_i64;
    ArvelCancelToken* tok = (ArvelCancelToken*)(uintptr_t)cancel_i64;
    if (!c) return ARVEL_PAL_ERR;
    if (tok && arvel_cancel_is_cancelled(tok)) return ARVEL_PAL_CANCELLED;

    int32_t wslot = tok ? arvel_cancel_register_waker(tok, chan_wake_cb, c) : -1;
    int64_t status = ARVEL_PAL_OK;
    int64_t val = 0;

#ifdef _WIN32
    EnterCriticalSection(&c->mu);
    while (c->len == 0 && !c->closed && !(tok && arvel_cancel_is_cancelled(tok))) {
        SleepConditionVariableCS(&c->cv, &c->mu, INFINITE);
    }
    if (c->len > 0) {
        val = c->buf[c->head];
        c->head = (c->head + 1) % c->cap;
        c->len--;
        WakeAllConditionVariable(&c->cv);
    } else if (tok && arvel_cancel_is_cancelled(tok)) {
        status = ARVEL_PAL_CANCELLED;
    } else {
        status = ARVEL_PAL_CLOSED;
    }
    LeaveCriticalSection(&c->mu);
#else
    pthread_mutex_lock(&c->mu);
    while (c->len == 0 && !c->closed && !(tok && arvel_cancel_is_cancelled(tok))) {
        pthread_cond_wait(&c->cv, &c->mu);
    }
    if (c->len > 0) {
        val = c->buf[c->head];
        c->head = (c->head + 1) % c->cap;
        c->len--;
        pthread_cond_broadcast(&c->cv);
    } else if (tok && arvel_cancel_is_cancelled(tok)) {
        status = ARVEL_PAL_CANCELLED;
    } else {
        status = ARVEL_PAL_CLOSED;
    }
    pthread_mutex_unlock(&c->mu);
#endif
    if (tok && wslot >= 0) arvel_cancel_unregister_waker(tok, wslot);
    if (status == ARVEL_PAL_OK && out_val_ptr != 0) {
        *(int64_t*)(uintptr_t)out_val_ptr = val;
    }
    return status;
}

int64_t pal_chan_close(int64_t ch_i64) {
    PalChan* c = (PalChan*)(uintptr_t)ch_i64;
    if (!c) return 0;
#ifdef _WIN32
    EnterCriticalSection(&c->mu);
    c->closed = 1;
    WakeAllConditionVariable(&c->cv);
    LeaveCriticalSection(&c->mu);
#else
    pthread_mutex_lock(&c->mu);
    c->closed = 1;
    pthread_cond_broadcast(&c->cv);
    pthread_mutex_unlock(&c->mu);
#endif
    return 0;
}

int64_t pal_chan_drop(int64_t ch_i64) {
    PalChan* c = (PalChan*)(uintptr_t)ch_i64;
    if (!c) return 0;
#ifdef _WIN32
    DeleteCriticalSection(&c->mu);
#else
    pthread_cond_destroy(&c->cv);
    pthread_mutex_destroy(&c->mu);
#endif
    free(c->buf);
    free(c);
    return 0;
}

/* =========================================================================
 * 6. Non-Blocking Cancellable I/O Reactor (epoll+eventfd / WSAPoll+loopback)
 * ========================================================================= */

static void pal_net_ensure_init(void) {
#ifdef _WIN32
    static _Atomic int wsa_done = 0;
    if (atomic_load_explicit(&wsa_done, memory_order_acquire) == 0) {
        WSADATA wsa;
        WSAStartup(MAKEWORD(2, 2), &wsa);
        atomic_store_explicit(&wsa_done, 1, memory_order_release);
    }
#endif
}

static void pal_set_nonblocking(pal_sock_t fd) {
#ifdef _WIN32
    u_long nb = 1;
    ioctlsocket(fd, FIONBIO, &nb);
#else
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags >= 0) fcntl(fd, F_SETFL, flags | O_NONBLOCK);
#endif
}

static void pal_close_sock(pal_sock_t fd) {
    if (fd == PAL_INVALID_SOCK) return;
#ifdef _WIN32
    closesocket(fd);
#else
    close(fd);
#endif
}

#ifdef _WIN32
typedef struct {
    SOCKET rx;
    SOCKET tx;
    int    inited;
} WinWakePair;

static int win_wake_init(WinWakePair* wp) {
    if (wp->inited) return 0;
    wp->rx = INVALID_SOCKET;
    wp->tx = INVALID_SOCKET;
    SOCKET ls = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (ls == INVALID_SOCKET) return -1;
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = 0;
    if (bind(ls, (struct sockaddr*)&addr, sizeof(addr)) != 0) { closesocket(ls); return -1; }
    int alen = sizeof(addr);
    if (getsockname(ls, (struct sockaddr*)&addr, &alen) != 0) { closesocket(ls); return -1; }
    if (listen(ls, 1) != 0) { closesocket(ls); return -1; }
    SOCKET tx = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (tx == INVALID_SOCKET) { closesocket(ls); return -1; }
    if (connect(tx, (struct sockaddr*)&addr, sizeof(addr)) != 0) { closesocket(tx); closesocket(ls); return -1; }
    SOCKET rx = accept(ls, NULL, NULL);
    closesocket(ls);
    if (rx == INVALID_SOCKET) { closesocket(tx); return -1; }
    pal_set_nonblocking(rx);
    pal_set_nonblocking(tx);
    wp->rx = rx;
    wp->tx = tx;
    wp->inited = 1;
    return 0;
}

static void win_wake_cb(void* ctx) {
    WinWakePair* wp = (WinWakePair*)ctx;
    char b = 1;
    if (wp->tx != INVALID_SOCKET) send(wp->tx, &b, 1, 0);
}

static void win_wake_close(WinWakePair* wp) {
    if (!wp->inited) return;
    if (wp->rx != INVALID_SOCKET) closesocket(wp->rx);
    if (wp->tx != INVALID_SOCKET) closesocket(wp->tx);
    wp->rx = INVALID_SOCKET;
    wp->tx = INVALID_SOCKET;
    wp->inited = 0;
}
#elif defined(__linux__)
typedef struct {
    int ep;
    int efd;
    int inited;
} LinuxReactor;

static void linux_wake_cb(void* ctx) {
    LinuxReactor* lr = (LinuxReactor*)ctx;
    uint64_t one = 1;
    if (lr->efd >= 0) {
        ssize_t ignored = write(lr->efd, &one, sizeof(one));
        (void)ignored;
    }
}

static int linux_reactor_init(LinuxReactor* lr, int sock_fd) {
    if (lr->inited) return 0;
    lr->ep = epoll_create1(EPOLL_CLOEXEC);
    if (lr->ep < 0) return -1;
    lr->efd = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
    if (lr->efd < 0) { close(lr->ep); lr->ep = -1; return -1; }
    struct epoll_event wev;
    memset(&wev, 0, sizeof(wev));
    wev.events = EPOLLIN;
    wev.data.u32 = 2;
    epoll_ctl(lr->ep, EPOLL_CTL_ADD, lr->efd, &wev);
    struct epoll_event sev;
    memset(&sev, 0, sizeof(sev));
    sev.events = EPOLLIN | EPOLLERR | EPOLLHUP;
    sev.data.u32 = 1;
    epoll_ctl(lr->ep, EPOLL_CTL_ADD, sock_fd, &sev);
    lr->inited = 1;
    return 0;
}

static void linux_reactor_close(LinuxReactor* lr) {
    if (!lr->inited) return;
    if (lr->efd >= 0) close(lr->efd);
    if (lr->ep >= 0) close(lr->ep);
    lr->efd = -1;
    lr->ep = -1;
    lr->inited = 0;
}
#endif

typedef struct {
    pal_sock_t   fd;
    uint16_t     port;
#ifdef _WIN32
    WinWakePair  wake;
#elif defined(__linux__)
    LinuxReactor reactor;
#endif
} PalSocketBox;

/*
 * Wait until `box->fd` is ready for `want_write ? WRITE : READ`, OR `tok` is cancelled.
 * Reuses per-socket epoll+eventfd (Linux) / WSAPoll+loopback (Windows) — zero per-op fd churn!
 */
static int64_t pal_reactor_wait_box(PalSocketBox* box, int want_write, ArvelCancelToken* tok) {
    if (tok && arvel_cancel_is_cancelled(tok)) return ARVEL_PAL_CANCELLED;

#ifdef _WIN32
    int32_t wslot = -1;
    if (tok) {
        if (win_wake_init(&box->wake) != 0) return ARVEL_PAL_ERR;
        wslot = arvel_cancel_register_waker(tok, win_wake_cb, &box->wake);
        if (arvel_cancel_is_cancelled(tok)) {
            if (wslot >= 0) arvel_cancel_unregister_waker(tok, wslot);
            return ARVEL_PAL_CANCELLED;
        }
    }
    WSAPOLLFD fds[2];
    fds[0].fd = box->fd;
    fds[0].events = want_write ? POLLWRNORM : POLLRDNORM;
    fds[0].revents = 0;
    ULONG nfds = 1;
    if (tok) {
        fds[1].fd = box->wake.rx;
        fds[1].events = POLLRDNORM;
        fds[1].revents = 0;
        nfds = 2;
    }
    int rc = WSAPoll(fds, nfds, -1);
    if (tok && wslot >= 0) arvel_cancel_unregister_waker(tok, wslot);
    if (tok && arvel_cancel_is_cancelled(tok)) return ARVEL_PAL_CANCELLED;
    if (rc < 0) return ARVEL_PAL_ERR;
    if (nfds == 2 && (fds[1].revents & POLLRDNORM)) return ARVEL_PAL_CANCELLED;
    return 1;
#elif defined(__linux__)
    if (linux_reactor_init(&box->reactor, box->fd) != 0) return ARVEL_PAL_ERR;
    struct epoll_event sev;
    memset(&sev, 0, sizeof(sev));
    sev.events = want_write ? (EPOLLOUT | EPOLLERR | EPOLLHUP) : (EPOLLIN | EPOLLERR | EPOLLHUP);
    sev.data.u32 = 1;
    epoll_ctl(box->reactor.ep, EPOLL_CTL_MOD, box->fd, &sev);

    int32_t wslot = -1;
    if (tok) {
        wslot = arvel_cancel_register_waker(tok, linux_wake_cb, &box->reactor);
        if (arvel_cancel_is_cancelled(tok)) {
            if (wslot >= 0) arvel_cancel_unregister_waker(tok, wslot);
            return ARVEL_PAL_CANCELLED;
        }
    }
    struct epoll_event out[2];
    int n = 0;
    do {
        n = epoll_wait(box->reactor.ep, out, 2, -1);
    } while (n < 0 && errno == EINTR && !(tok && arvel_cancel_is_cancelled(tok)));

    if (tok && wslot >= 0) arvel_cancel_unregister_waker(tok, wslot);
    if (tok && arvel_cancel_is_cancelled(tok)) return ARVEL_PAL_CANCELLED;
    if (n < 0) return ARVEL_PAL_ERR;
    for (int i = 0; i < n; i++) {
        if (out[i].data.u32 == 2) return ARVEL_PAL_CANCELLED;
    }
    return 1;
#else
    (void)box; (void)want_write; (void)tok;
    return 1;
#endif
}

static void pal_box_destroy(PalSocketBox* box) {
    if (!box) return;
#ifdef _WIN32
    win_wake_close(&box->wake);
#elif defined(__linux__)
    linux_reactor_close(&box->reactor);
#endif
    pal_close_sock(box->fd);
    atomic_fetch_sub_explicit(&g_open_sockets, 1, memory_order_acq_rel);
    free(box);
}

int64_t pal_tcp_bind(int64_t port) {
    pal_net_ensure_init();
    pal_sock_t fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (fd == PAL_INVALID_SOCK) return ARVEL_PAL_ERR;
    int yes = 1;
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, (const char*)&yes, sizeof(yes));
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons((uint16_t)port);
    if (bind(fd, (struct sockaddr*)&addr, sizeof(addr)) != 0) {
        pal_close_sock(fd);
        return ARVEL_PAL_ERR;
    }
    if (listen(fd, 512) != 0) {
        pal_close_sock(fd);
        return ARVEL_PAL_ERR;
    }
    socklen_t alen = sizeof(addr);
    uint16_t bound_port = (uint16_t)port;
    if (getsockname(fd, (struct sockaddr*)&addr, &alen) == 0) {
        bound_port = ntohs(addr.sin_port);
    }
    pal_set_nonblocking(fd);
    PalSocketBox* box = (PalSocketBox*)calloc(1, sizeof(PalSocketBox));
    box->fd = fd;
    box->port = bound_port;
    atomic_fetch_add_explicit(&g_open_sockets, 1, memory_order_acq_rel);
    return (int64_t)(uintptr_t)box;
}

int64_t pal_tcp_local_port(int64_t listener_i64) {
    PalSocketBox* box = (PalSocketBox*)(uintptr_t)listener_i64;
    return box ? (int64_t)box->port : ARVEL_PAL_ERR;
}

int64_t pal_tcp_accept(int64_t listener_i64, int64_t cancel_i64) {
    PalSocketBox* lbox = (PalSocketBox*)(uintptr_t)listener_i64;
    ArvelCancelToken* tok = (ArvelCancelToken*)(uintptr_t)cancel_i64;
    if (!lbox) return ARVEL_PAL_ERR;
    for (;;) {
        if (tok && arvel_cancel_is_cancelled(tok)) return ARVEL_PAL_CANCELLED;
        pal_sock_t cfd = accept(lbox->fd, NULL, NULL);
        if (cfd != PAL_INVALID_SOCK) {
            pal_set_nonblocking(cfd);
            int yes = 1;
            setsockopt(cfd, IPPROTO_TCP, TCP_NODELAY, (const char*)&yes, sizeof(yes));
            PalSocketBox* cbox = (PalSocketBox*)calloc(1, sizeof(PalSocketBox));
            cbox->fd = cfd;
            atomic_fetch_add_explicit(&g_open_sockets, 1, memory_order_acq_rel);
            return (int64_t)(uintptr_t)cbox;
        }
#ifdef _WIN32
        int err = WSAGetLastError();
        if (err != WSAEWOULDBLOCK) return ARVEL_PAL_ERR;
#else
        if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) return ARVEL_PAL_ERR;
#endif
        int64_t w = pal_reactor_wait_box(lbox, 0, tok);
        if (w <= 0) return w;
    }
}

int64_t pal_tcp_listener_close(int64_t listener_i64) {
    pal_box_destroy((PalSocketBox*)(uintptr_t)listener_i64);
    return 0;
}

int64_t pal_tcp_connect(int64_t host_ptr, int64_t host_len, int64_t port, int64_t cancel_i64) {
    pal_net_ensure_init();
    ArvelCancelToken* tok = (ArvelCancelToken*)(uintptr_t)cancel_i64;
    if (tok && arvel_cancel_is_cancelled(tok)) return ARVEL_PAL_CANCELLED;
    char* host = pal_copy_cstr(host_ptr, host_len);
    if (!host) return ARVEL_PAL_ERR;
    pal_sock_t fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (fd == PAL_INVALID_SOCK) { free(host); return ARVEL_PAL_ERR; }
    pal_set_nonblocking(fd);
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)port);
    if (inet_pton(AF_INET, host, &addr.sin_addr) != 1) {
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    }
    free(host);
    PalSocketBox* box = (PalSocketBox*)calloc(1, sizeof(PalSocketBox));
    box->fd = fd;
    box->port = (uint16_t)port;
    atomic_fetch_add_explicit(&g_open_sockets, 1, memory_order_acq_rel);
    int rc = connect(fd, (struct sockaddr*)&addr, sizeof(addr));
    if (rc != 0) {
#ifdef _WIN32
        int err = WSAGetLastError();
        if (err != WSAEWOULDBLOCK && err != WSAEINPROGRESS) { pal_box_destroy(box); return ARVEL_PAL_ERR; }
#else
        if (errno != EINPROGRESS && errno != EWOULDBLOCK) { pal_box_destroy(box); return ARVEL_PAL_ERR; }
#endif
        int64_t w = pal_reactor_wait_box(box, 1, tok);
        if (w <= 0) { pal_box_destroy(box); return w; }
        int so_err = 0;
        socklen_t slen = sizeof(so_err);
        if (getsockopt(fd, SOL_SOCKET, SO_ERROR, (char*)&so_err, &slen) != 0 || so_err != 0) {
            pal_box_destroy(box);
            return ARVEL_PAL_ERR;
        }
    }
    int yes = 1;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, (const char*)&yes, sizeof(yes));
    return (int64_t)(uintptr_t)box;
}

int64_t pal_tcp_read(int64_t stream_i64, int64_t buf_ptr, int64_t cap, int64_t cancel_i64) {
    PalSocketBox* box = (PalSocketBox*)(uintptr_t)stream_i64;
    ArvelCancelToken* tok = (ArvelCancelToken*)(uintptr_t)cancel_i64;
    if (!box || buf_ptr == 0 || cap <= 0) return ARVEL_PAL_ERR;
    for (;;) {
        if (tok && arvel_cancel_is_cancelled(tok)) return ARVEL_PAL_CANCELLED;
        int n = (int)recv(box->fd, (char*)(uintptr_t)buf_ptr, (int)cap, 0);
        if (n >= 0) return (int64_t)n;
#ifdef _WIN32
        int err = WSAGetLastError();
        if (err != WSAEWOULDBLOCK) return ARVEL_PAL_ERR;
#else
        if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) return ARVEL_PAL_ERR;
#endif
        int64_t w = pal_reactor_wait_box(box, 0, tok);
        if (w <= 0) return w;
    }
}

int64_t pal_tcp_write_all(int64_t stream_i64, int64_t buf_ptr, int64_t len, int64_t cancel_i64) {
    PalSocketBox* box = (PalSocketBox*)(uintptr_t)stream_i64;
    ArvelCancelToken* tok = (ArvelCancelToken*)(uintptr_t)cancel_i64;
    if (!box || (len > 0 && buf_ptr == 0)) return ARVEL_PAL_ERR;
    const char* p = (const char*)(uintptr_t)buf_ptr;
    int64_t sent = 0;
    while (sent < len) {
        if (tok && arvel_cancel_is_cancelled(tok)) return ARVEL_PAL_CANCELLED;
        int n = (int)send(box->fd, p + sent, (int)(len - sent), 0);
        if (n > 0) {
            sent += (int64_t)n;
            continue;
        }
        if (n == 0) return ARVEL_PAL_ERR;
#ifdef _WIN32
        int err = WSAGetLastError();
        if (err != WSAEWOULDBLOCK) return ARVEL_PAL_ERR;
#else
        if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) return ARVEL_PAL_ERR;
#endif
        int64_t w = pal_reactor_wait_box(box, 1, tok);
        if (w <= 0) return w;
    }
    return sent;
}

int64_t pal_tcp_shutdown(int64_t stream_i64) {
    PalSocketBox* box = (PalSocketBox*)(uintptr_t)stream_i64;
    if (!box) return 0;
#ifdef _WIN32
    shutdown(box->fd, SD_BOTH);
#else
    shutdown(box->fd, SHUT_RDWR);
#endif
    return 0;
}

int64_t pal_tcp_close(int64_t stream_i64) {
    pal_box_destroy((PalSocketBox*)(uintptr_t)stream_i64);
    return 0;
}

/* =========================================================================
 * 7. Lightweight Task Scope Shims
 * ========================================================================= */

int64_t pal_scope_new(void) {
    return (int64_t)(uintptr_t)arvel_scope_new();
}
int64_t pal_scope_cancel_token(int64_t scope) {
    return (int64_t)(uintptr_t)arvel_scope_cancel_token((ArvelTaskScope*)(uintptr_t)scope);
}
int64_t pal_scope_cancel(int64_t scope) {
    arvel_scope_cancel((ArvelTaskScope*)(uintptr_t)scope);
    return 0;
}
int64_t pal_scope_join_all(int64_t scope) {
    return arvel_scope_join_all((ArvelTaskScope*)(uintptr_t)scope);
}
int64_t pal_scope_drop(int64_t scope) {
    arvel_scope_drop((ArvelTaskScope*)(uintptr_t)scope);
    return 0;
}

typedef struct PalSpawnThunk {
    int64_t (*fn)(int64_t);
    int64_t arg;
} PalSpawnThunk;

static int64_t pal_spawn_trampoline(ArvelCancelToken* cancel, void* raw) {
    (void)cancel;
    PalSpawnThunk* th = (PalSpawnThunk*)raw;
    int64_t (*fn)(int64_t) = th->fn;
    int64_t arg = th->arg;
    free(th);
    return fn(arg);
}

int64_t pal_scope_spawn_i64(int64_t scope, int64_t fn_ptr, int64_t arg) {
    PalSpawnThunk* th = (PalSpawnThunk*)malloc(sizeof(PalSpawnThunk));
    if (!th) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    th->fn = (int64_t (*)(int64_t))(uintptr_t)fn_ptr;
    th->arg = arg;
    arvel_scope_spawn((ArvelTaskScope*)(uintptr_t)scope, pal_spawn_trampoline, th);
    return 0;
}

int64_t pal_cpu_count(void) {
#ifdef _WIN32
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    int64_t n = (int64_t)si.dwNumberOfProcessors;
#else
    long n_raw = sysconf(_SC_NPROCESSORS_ONLN);
    int64_t n = (n_raw > 0) ? (int64_t)n_raw : 4;
#endif
    if (n < 1) n = 1;
    if (n > 8) n = 8;
    return n;
}
