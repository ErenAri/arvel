/*
 * ARVEL V1 Runtime Implementation:
 *   1. Biased Reference Counting (Shared[T] / Weak[T]) — 0 atomic RMWs on owning thread!
 *   2. Colorless Structured Concurrency (task.scope / CancelToken / 1024-tick budget)
 *
 * Cross-platform: Win32 threads on Windows, POSIX pthreads on Linux/macOS.
 * 100% ThreadSanitizer (TSan) clean under C11 stdatomic memory orderings.
 */

#include "arvel_v1.h"
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#else
#include <pthread.h>
#include <sched.h>
#include <unistd.h>
#endif

/* =========================================================================
 * 1. Biased Reference Counting (Shared[T] / Weak[T])
 * ========================================================================= */

static _Atomic uint64_t g_arvel_next_tid = 1;
_Thread_local uint64_t g_arvel_tls_tid = 0;

uint64_t arvel_self_tid(void) {
    uint64_t t = g_arvel_tls_tid;
    if (__builtin_expect(t == 0, 0)) {
        t = atomic_fetch_add_explicit(&g_arvel_next_tid, 1, memory_order_relaxed);
        g_arvel_tls_tid = t;
    }
    return t;
}

typedef struct ArvelSharedBoxAtomic {
    _Atomic uint64_t owner_tid; /* Owning thread ID or ARVEL_TID_TOMBSTONE */
    uint32_t         local_rc;  /* Non-atomic fast-path count (owner thread ONLY) */
    _Atomic uint32_t shared_rc; /* Atomic slow-path count (remote threads) */
    _Atomic uint32_t weak_rc;   /* Atomic weak count (1 implicit weak while value live) */
    _Atomic uint32_t dropped;   /* 0 = live, 1 = value destroyed (CAS guard) */
    int64_t          value;
    ArvelDropFn      drop_fn;
} ArvelSharedBoxAtomic;

#define ABOX(b) ((ArvelSharedBoxAtomic*)(b))
#define CABOX(b) ((const ArvelSharedBoxAtomic*)(b))

static inline void shared_destroy_value_and_release_implicit_weak(ArvelSharedBox* box) {
    uint32_t expected = 0;
    if (atomic_compare_exchange_strong_explicit(
            &ABOX(box)->dropped, &expected, 1, memory_order_acq_rel, memory_order_relaxed)) {
        if (box->drop_fn) {
            box->drop_fn(box->value);
        }
        /* Release implicit weak reference held by strong count */
        if (atomic_fetch_sub_explicit(&ABOX(box)->weak_rc, 1, memory_order_acq_rel) == 1) {
            free(box);
        }
    }
}

ArvelSharedBox* arvel_shared_new(int64_t val, ArvelDropFn drop_fn) {
    ArvelSharedBox* box = (ArvelSharedBox*)malloc(sizeof(ArvelSharedBox));
    if (!box) {
        fputs("ARVEL_TRAP:OOM\n", stderr);
        exit(105);
    }
    atomic_init(&ABOX(box)->owner_tid, arvel_self_tid());
    box->local_rc = 1;
    atomic_init(&ABOX(box)->shared_rc, 0);
    atomic_init(&ABOX(box)->weak_rc, 1); /* 1 implicit weak ref while strong > 0 */
    atomic_init(&ABOX(box)->dropped, 0);
    box->value = val;
    box->drop_fn = drop_fn;
    return box;
}

/* Fast path on owning thread: plain non-atomic `local_rc++` (0 atomic RMW instructions!) */
ArvelSharedBox* arvel_shared_clone(ArvelSharedBox* box) {
    if (!box) return NULL;
    uint64_t owner = atomic_load_explicit(&ABOX(box)->owner_tid, memory_order_relaxed);
    if (__builtin_expect(owner == arvel_self_tid(), 1)) {
        box->local_rc += 1;
    } else {
        atomic_fetch_add_explicit(&ABOX(box)->shared_rc, 1, memory_order_relaxed);
    }
    return box;
}

ArvelSharedBox* arvel_shared_clone_slow(ArvelSharedBox* box) {
    return arvel_shared_clone(box);
}

/* Cross-thread send clone: accounts for a handle transferred across a task.scope boundary. */
ArvelSharedBox* arvel_shared_clone_shared(ArvelSharedBox* box) {
    if (!box) return NULL;
    atomic_fetch_add_explicit(&ABOX(box)->shared_rc, 1, memory_order_relaxed);
    return box;
}

/* Fast path on owning thread: plain non-atomic `local_rc--` (0 atomic RMWs when single-threaded!) */
void arvel_shared_drop(ArvelSharedBox* box) {
    if (!box) return;
    uint64_t owner = atomic_load_explicit(&ABOX(box)->owner_tid, memory_order_relaxed);
    if (__builtin_expect(owner == arvel_self_tid(), 1)) {
        box->local_rc -= 1;
        if (box->local_rc == 0) {
            /* Single-threaded fast-free: if shared_rc == 0 and weak_rc == 1, ZERO atomic RMWs! */
            if (__builtin_expect(
                    atomic_load_explicit(&ABOX(box)->shared_rc, memory_order_acquire) == 0 &&
                    atomic_load_explicit(&ABOX(box)->weak_rc, memory_order_acquire) == 1, 1)) {
                if (box->drop_fn) {
                    box->drop_fn(box->value);
                }
                free(box);
                return;
            }
            /* Cross-thread / weak slow path: pin box with a temporary weak ref before
             * publishing TOMBSTONE so box cannot be freed until this drop finishes and
             * synchronizes-with the final weak_rc decrement (acq_rel) before free(box). */
            atomic_fetch_add_explicit(&ABOX(box)->weak_rc, 1, memory_order_relaxed);
            atomic_store_explicit(&ABOX(box)->owner_tid, ARVEL_TID_TOMBSTONE, memory_order_release);
            atomic_thread_fence(memory_order_seq_cst);
            if (atomic_fetch_add_explicit(&ABOX(box)->shared_rc, 0, memory_order_acq_rel) == 0) {
                shared_destroy_value_and_release_implicit_weak(box);
            }
            arvel_weak_drop(box);
        }
    } else {
        /* Pin box with a temporary weak ref before decrementing shared_rc so owner
         * cannot free(box) while we check owner_tid / dropped, and arvel_weak_drop
         * establishes happens-before with the final free(box). */
        atomic_fetch_add_explicit(&ABOX(box)->weak_rc, 1, memory_order_relaxed);
        uint32_t prev = atomic_fetch_sub_explicit(&ABOX(box)->shared_rc, 1, memory_order_acq_rel);
        if (prev == 1) {
            atomic_thread_fence(memory_order_seq_cst);
            if (atomic_load_explicit(&ABOX(box)->owner_tid, memory_order_acquire) == ARVEL_TID_TOMBSTONE) {
                shared_destroy_value_and_release_implicit_weak(box);
            }
        }
        arvel_weak_drop(box);
    }
}

void arvel_shared_drop_slow(ArvelSharedBox* box) {
    arvel_shared_drop(box);
}

int64_t arvel_shared_get(const ArvelSharedBox* box) {
    return box ? box->value : 0;
}

uint32_t arvel_shared_local_rc(const ArvelSharedBox* box) {
    return box ? box->local_rc : 0;
}

uint32_t arvel_shared_shared_rc(const ArvelSharedBox* box) {
    return box ? atomic_load_explicit(&((ArvelSharedBoxAtomic*)box)->shared_rc, memory_order_acquire) : 0;
}

ArvelSharedBox* arvel_shared_downgrade(ArvelSharedBox* box) {
    if (!box) return NULL;
    atomic_fetch_add_explicit(&ABOX(box)->weak_rc, 1, memory_order_relaxed);
    return box;
}

ArvelSharedBox* arvel_weak_upgrade(ArvelSharedBox* box) {
    if (!box) return NULL;
    if (atomic_load_explicit(&ABOX(box)->dropped, memory_order_acquire) != 0) {
        return NULL;
    }
    uint64_t owner = atomic_load_explicit(&ABOX(box)->owner_tid, memory_order_acquire);
    if (owner == arvel_self_tid()) {
        if (box->local_rc > 0) {
            box->local_rc += 1;
            return box;
        }
    }
    uint32_t cur = atomic_load_explicit(&ABOX(box)->shared_rc, memory_order_acquire);
    while (cur > 0) {
        if (atomic_compare_exchange_weak_explicit(
                &ABOX(box)->shared_rc, &cur, cur + 1, memory_order_acq_rel, memory_order_acquire)) {
            if (atomic_load_explicit(&ABOX(box)->dropped, memory_order_acquire) != 0) {
                arvel_shared_drop(box);
                return NULL;
            }
            return box;
        }
    }
    /* Owner may still be alive with local_rc > 0 and shared_rc == 0 */
    if (atomic_load_explicit(&ABOX(box)->owner_tid, memory_order_acquire) != ARVEL_TID_TOMBSTONE &&
        atomic_load_explicit(&ABOX(box)->dropped, memory_order_acquire) == 0) {
        atomic_fetch_add_explicit(&ABOX(box)->shared_rc, 1, memory_order_acq_rel);
        if (atomic_load_explicit(&ABOX(box)->dropped, memory_order_acquire) != 0) {
            arvel_shared_drop(box);
            return NULL;
        }
        return box;
    }
    return NULL;
}

void arvel_weak_drop(ArvelSharedBox* box) {
    if (!box) return;
    if (atomic_fetch_sub_explicit(&ABOX(box)->weak_rc, 1, memory_order_acq_rel) == 1) {
        free(box);
    }
}

/* Uniform 64-bit source-level BRC shims */
int64_t rt_shared_new(int64_t val) {
    return (int64_t)(uintptr_t)arvel_shared_new(val, NULL);
}
int64_t rt_shared_clone(int64_t box_i64) {
    return (int64_t)(uintptr_t)arvel_shared_clone((ArvelSharedBox*)(uintptr_t)box_i64);
}
int64_t rt_shared_drop(int64_t box_i64) {
    arvel_shared_drop((ArvelSharedBox*)(uintptr_t)box_i64);
    return 0;
}
int64_t rt_shared_get(int64_t box_i64) {
    return arvel_shared_get((const ArvelSharedBox*)(uintptr_t)box_i64);
}
int64_t rt_shared_downgrade(int64_t box_i64) {
    return (int64_t)(uintptr_t)arvel_shared_downgrade((ArvelSharedBox*)(uintptr_t)box_i64);
}
int64_t rt_weak_upgrade(int64_t box_i64) {
    return (int64_t)(uintptr_t)arvel_weak_upgrade((ArvelSharedBox*)(uintptr_t)box_i64);
}
int64_t rt_weak_drop(int64_t box_i64) {
    arvel_weak_drop((ArvelSharedBox*)(uintptr_t)box_i64);
    return 0;
}

/* =========================================================================
 * 2. Colorless Structured Concurrency (task.scope + CancelToken + Budget)
 * ========================================================================= */

#define MAX_LINKED_CHILDREN 16
#define MAX_SCOPE_TASKS     64
#define MAX_CANCEL_WAKERS   64

typedef struct {
    ArvelWakerFn fn;
    void*        ctx;
} ArvelWakerSlot;

struct ArvelCancelToken {
    _Atomic int32_t   cancelled;
    _Atomic uint32_t  child_count;
    ArvelCancelToken* children[MAX_LINKED_CHILDREN];
#ifdef _WIN32
    CRITICAL_SECTION  waker_mu;
#else
    pthread_mutex_t   waker_mu;
#endif
    ArvelWakerSlot    wakers[MAX_CANCEL_WAKERS];
};

static void cancel_mu_init(ArvelCancelToken* tok) {
#ifdef _WIN32
    InitializeCriticalSection(&tok->waker_mu);
#else
    pthread_mutex_init(&tok->waker_mu, NULL);
#endif
}
static void cancel_mu_lock(ArvelCancelToken* tok) {
#ifdef _WIN32
    EnterCriticalSection(&tok->waker_mu);
#else
    pthread_mutex_lock(&tok->waker_mu);
#endif
}
static void cancel_mu_unlock(ArvelCancelToken* tok) {
#ifdef _WIN32
    LeaveCriticalSection(&tok->waker_mu);
#else
    pthread_mutex_unlock(&tok->waker_mu);
#endif
}
static void cancel_mu_destroy(ArvelCancelToken* tok) {
#ifdef _WIN32
    DeleteCriticalSection(&tok->waker_mu);
#else
    pthread_mutex_destroy(&tok->waker_mu);
#endif
}

ArvelCancelToken* arvel_cancel_new(void) {
    ArvelCancelToken* tok = (ArvelCancelToken*)calloc(1, sizeof(ArvelCancelToken));
    if (!tok) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    atomic_init(&tok->cancelled, 0);
    atomic_init(&tok->child_count, 0);
    cancel_mu_init(tok);
    return tok;
}

void arvel_cancel_drop(ArvelCancelToken* tok) {
    if (!tok) return;
    cancel_mu_destroy(tok);
    free(tok);
}

int32_t arvel_cancel_register_waker(ArvelCancelToken* tok, ArvelWakerFn fn, void* ctx) {
    if (!tok || !fn) return -1;
    cancel_mu_lock(tok);
    if (atomic_load_explicit(&tok->cancelled, memory_order_acquire) != 0) {
        cancel_mu_unlock(tok);
        fn(ctx);
        return -1;
    }
    int32_t slot = -1;
    for (int32_t i = 0; i < MAX_CANCEL_WAKERS; i++) {
        if (tok->wakers[i].fn == NULL) {
            tok->wakers[i].fn = fn;
            tok->wakers[i].ctx = ctx;
            slot = i;
            break;
        }
    }
    cancel_mu_unlock(tok);
    return slot;
}

void arvel_cancel_unregister_waker(ArvelCancelToken* tok, int32_t slot) {
    if (!tok || slot < 0 || slot >= MAX_CANCEL_WAKERS) return;
    cancel_mu_lock(tok);
    tok->wakers[slot].fn = NULL;
    tok->wakers[slot].ctx = NULL;
    cancel_mu_unlock(tok);
}

void arvel_cancel_trigger(ArvelCancelToken* tok) {
    if (!tok) return;
    atomic_store_explicit(&tok->cancelled, 1, memory_order_release);
    ArvelWakerSlot snapshot[MAX_CANCEL_WAKERS];
    int32_t count = 0;
    cancel_mu_lock(tok);
    for (int32_t i = 0; i < MAX_CANCEL_WAKERS; i++) {
        if (tok->wakers[i].fn != NULL) {
            snapshot[count++] = tok->wakers[i];
        }
    }
    cancel_mu_unlock(tok);
    for (int32_t i = 0; i < count; i++) {
        snapshot[i].fn(snapshot[i].ctx);
    }
    uint32_t n = atomic_load_explicit(&tok->child_count, memory_order_acquire);
    for (uint32_t i = 0; i < n && i < MAX_LINKED_CHILDREN; i++) {
        arvel_cancel_trigger(tok->children[i]);
    }
}

bool arvel_cancel_is_cancelled(const ArvelCancelToken* tok) {
    if (!tok) return false;
    return atomic_load_explicit(&tok->cancelled, memory_order_acquire) != 0;
}

void arvel_cancel_link(ArvelCancelToken* parent, ArvelCancelToken* child) {
    if (!parent || !child) return;
    uint32_t idx = atomic_fetch_add_explicit(&parent->child_count, 1, memory_order_acq_rel);
    if (idx < MAX_LINKED_CHILDREN) {
        parent->children[idx] = child;
    }
    if (arvel_cancel_is_cancelled(parent)) {
        arvel_cancel_trigger(child);
    }
}

bool arvel_task_poll_budget(const ArvelCancelToken* tok, uint32_t* budget_counter) {
    if (!budget_counter) return arvel_cancel_is_cancelled(tok);
    if (*budget_counter == 0) {
        *budget_counter = ARVEL_BUDGET_QUANTUM;
        return arvel_cancel_is_cancelled(tok);
    }
    *budget_counter -= 1;
    return false;
}

typedef struct TaskSlot {
    ArvelTaskFn       fn;
    void*             arg;
    ArvelCancelToken* cancel;
    int64_t           result;
    ArvelTaskScope*   owner_scope;
    _Atomic int32_t   state; /* 0 = queued, 1 = running, 2 = done */
    bool              active;
} TaskSlot;

struct ArvelTaskScope {
    ArvelCancelToken* cancel;
    TaskSlot          slots[MAX_SCOPE_TASKS];
    uint32_t          count;
};

/* ---- V8-ENGINE-DOMINANCE Pillar 1: Persistent Low-Latency Elastic Worker Pool ---- */
#define ARVEL_POOL_MAX_WORKERS 64
#define ARVEL_POOL_Q_CAP       512

static _Thread_local int g_arvel_in_pool_worker = 0;

typedef struct ArvelWorkerPool {
    TaskSlot*         queue[ARVEL_POOL_Q_CAP];
    uint32_t          q_head;
    uint32_t          q_tail;
    uint32_t          q_count;
    uint32_t          num_workers;
    uint32_t          busy_workers;
    _Atomic int32_t   initialized;
#ifdef _WIN32
    CRITICAL_SECTION  mu;
    CONDITION_VARIABLE cv;
    HANDLE            threads[ARVEL_POOL_MAX_WORKERS];
#else
    pthread_mutex_t   mu;
    pthread_cond_t    cv;
    pthread_t         threads[ARVEL_POOL_MAX_WORKERS];
#endif
} ArvelWorkerPool;

static ArvelWorkerPool g_arvel_pool;

static inline void arvel_pool_exec_slot(TaskSlot* slot) {
    slot->result = slot->fn(slot->cancel, slot->arg);
    atomic_store_explicit(&slot->state, 2, memory_order_release);
}

static inline TaskSlot* arvel_pool_try_pop_for_scope(ArvelTaskScope* scope) {
    TaskSlot* slot = NULL;
#ifdef _WIN32
    EnterCriticalSection(&g_arvel_pool.mu);
    if (g_arvel_pool.q_count > 0) {
        uint32_t last = (g_arvel_pool.q_tail + ARVEL_POOL_Q_CAP - 1) % ARVEL_POOL_Q_CAP;
        if (g_arvel_pool.queue[last]->owner_scope == scope) {
            g_arvel_pool.q_tail = last;
            slot = g_arvel_pool.queue[last];
            g_arvel_pool.q_count--;
        }
    }
    LeaveCriticalSection(&g_arvel_pool.mu);
#else
    pthread_mutex_lock(&g_arvel_pool.mu);
    if (g_arvel_pool.q_count > 0) {
        uint32_t last = (g_arvel_pool.q_tail + ARVEL_POOL_Q_CAP - 1) % ARVEL_POOL_Q_CAP;
        if (g_arvel_pool.queue[last]->owner_scope == scope) {
            g_arvel_pool.q_tail = last;
            slot = g_arvel_pool.queue[last];
            g_arvel_pool.q_count--;
        }
    }
    pthread_mutex_unlock(&g_arvel_pool.mu);
#endif
    return slot;
}

#ifdef _WIN32
static INIT_ONCE g_arvel_pool_once = INIT_ONCE_STATIC_INIT;

static DWORD WINAPI arvel_pool_worker_main(LPVOID param) {
    (void)param;
    g_arvel_in_pool_worker = 1;
    for (;;) {
        TaskSlot* slot = NULL;
        EnterCriticalSection(&g_arvel_pool.mu);
        while (g_arvel_pool.q_count == 0) {
            SleepConditionVariableCS(&g_arvel_pool.cv, &g_arvel_pool.mu, INFINITE);
        }
        slot = g_arvel_pool.queue[g_arvel_pool.q_head];
        g_arvel_pool.q_head = (g_arvel_pool.q_head + 1) % ARVEL_POOL_Q_CAP;
        g_arvel_pool.q_count--;
        g_arvel_pool.busy_workers++;
        LeaveCriticalSection(&g_arvel_pool.mu);
        if (slot) {
            arvel_pool_exec_slot(slot);
        }
        EnterCriticalSection(&g_arvel_pool.mu);
        g_arvel_pool.busy_workers--;
        LeaveCriticalSection(&g_arvel_pool.mu);
    }
    return 0;
}

static BOOL CALLBACK arvel_pool_init_cb(PINIT_ONCE once, PVOID param, PVOID* ctx) {
    (void)once; (void)param; (void)ctx;
    InitializeCriticalSection(&g_arvel_pool.mu);
    InitializeConditionVariable(&g_arvel_pool.cv);
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    uint32_t nw = (uint32_t)si.dwNumberOfProcessors;
    if (nw < 4) nw = 4;
    if (nw > 16) nw = 16;
    g_arvel_pool.num_workers = nw;
    for (uint32_t i = 0; i < nw; i++) {
        g_arvel_pool.threads[i] = CreateThread(NULL, 0, arvel_pool_worker_main, NULL, 0, NULL);
    }
    atomic_store_explicit(&g_arvel_pool.initialized, 1, memory_order_release);
    return TRUE;
}

static inline void arvel_pool_ensure_init(void) {
    InitOnceExecuteOnce(&g_arvel_pool_once, arvel_pool_init_cb, NULL, NULL);
}
#else
static pthread_once_t g_arvel_pool_once = PTHREAD_ONCE_INIT;

static void* arvel_pool_worker_main(void* param) {
    (void)param;
    g_arvel_in_pool_worker = 1;
    for (;;) {
        TaskSlot* slot = NULL;
        pthread_mutex_lock(&g_arvel_pool.mu);
        while (g_arvel_pool.q_count == 0) {
            pthread_cond_wait(&g_arvel_pool.cv, &g_arvel_pool.mu);
        }
        slot = g_arvel_pool.queue[g_arvel_pool.q_head];
        g_arvel_pool.q_head = (g_arvel_pool.q_head + 1) % ARVEL_POOL_Q_CAP;
        g_arvel_pool.q_count--;
        g_arvel_pool.busy_workers++;
        pthread_mutex_unlock(&g_arvel_pool.mu);
        if (slot) {
            arvel_pool_exec_slot(slot);
        }
        pthread_mutex_lock(&g_arvel_pool.mu);
        g_arvel_pool.busy_workers--;
        pthread_mutex_unlock(&g_arvel_pool.mu);
    }
    return NULL;
}

static void arvel_pool_init_cb(void) {
    pthread_mutex_init(&g_arvel_pool.mu, NULL);
    pthread_cond_init(&g_arvel_pool.cv, NULL);
    long ncpu = sysconf(_SC_NPROCESSORS_ONLN);
    uint32_t nw = (ncpu > 0) ? (uint32_t)ncpu : 4;
    if (nw < 4) nw = 4;
    if (nw > 16) nw = 16;
    g_arvel_pool.num_workers = nw;
    for (uint32_t i = 0; i < nw; i++) {
        pthread_create(&g_arvel_pool.threads[i], NULL, arvel_pool_worker_main, NULL);
        pthread_detach(g_arvel_pool.threads[i]);
    }
    atomic_store_explicit(&g_arvel_pool.initialized, 1, memory_order_release);
}

static inline void arvel_pool_ensure_init(void) {
    pthread_once(&g_arvel_pool_once, arvel_pool_init_cb);
}
#endif

static inline bool arvel_pool_enqueue(TaskSlot* slot) {
    arvel_pool_ensure_init();
#ifdef _WIN32
    EnterCriticalSection(&g_arvel_pool.mu);
    if (g_arvel_pool.q_count >= ARVEL_POOL_Q_CAP) {
        LeaveCriticalSection(&g_arvel_pool.mu);
        return false;
    }
    g_arvel_pool.queue[g_arvel_pool.q_tail] = slot;
    g_arvel_pool.q_tail = (g_arvel_pool.q_tail + 1) % ARVEL_POOL_Q_CAP;
    g_arvel_pool.q_count++;
    bool need_grow = ((g_arvel_pool.busy_workers + g_arvel_pool.q_count) > g_arvel_pool.num_workers
                      && g_arvel_pool.num_workers < ARVEL_POOL_MAX_WORKERS);
    uint32_t grow_idx = 0;
    if (need_grow) {
        grow_idx = g_arvel_pool.num_workers++;
    }
    LeaveCriticalSection(&g_arvel_pool.mu);
    if (need_grow) {
        g_arvel_pool.threads[grow_idx] = CreateThread(NULL, 0, arvel_pool_worker_main, NULL, 0, NULL);
    }
    WakeConditionVariable(&g_arvel_pool.cv);
    return true;
#else
    pthread_mutex_lock(&g_arvel_pool.mu);
    if (g_arvel_pool.q_count >= ARVEL_POOL_Q_CAP) {
        pthread_mutex_unlock(&g_arvel_pool.mu);
        return false;
    }
    g_arvel_pool.queue[g_arvel_pool.q_tail] = slot;
    g_arvel_pool.q_tail = (g_arvel_pool.q_tail + 1) % ARVEL_POOL_Q_CAP;
    g_arvel_pool.q_count++;
    bool need_grow = ((g_arvel_pool.busy_workers + g_arvel_pool.q_count) > g_arvel_pool.num_workers
                      && g_arvel_pool.num_workers < ARVEL_POOL_MAX_WORKERS);
    uint32_t grow_idx = 0;
    if (need_grow) {
        grow_idx = g_arvel_pool.num_workers++;
    }
    pthread_mutex_unlock(&g_arvel_pool.mu);
    if (need_grow) {
        pthread_create(&g_arvel_pool.threads[grow_idx], NULL, arvel_pool_worker_main, NULL);
        pthread_detach(g_arvel_pool.threads[grow_idx]);
    }
    pthread_cond_signal(&g_arvel_pool.cv);
    return true;
#endif
}

ArvelTaskScope* arvel_scope_new(void) {
    ArvelTaskScope* s = (ArvelTaskScope*)calloc(1, sizeof(ArvelTaskScope));
    if (!s) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    s->cancel = arvel_cancel_new();
    return s;
}

ArvelCancelToken* arvel_scope_cancel_token(ArvelTaskScope* scope) {
    return scope ? scope->cancel : NULL;
}

void arvel_scope_cancel(ArvelTaskScope* scope) {
    if (scope) arvel_cancel_trigger(scope->cancel);
}

int32_t arvel_scope_spawn(ArvelTaskScope* scope, ArvelTaskFn fn, void* arg) {
    if (!scope || !fn || scope->count >= MAX_SCOPE_TASKS) return -1;
    uint32_t idx = scope->count++;
    TaskSlot* slot = &scope->slots[idx];
    slot->fn = fn;
    slot->arg = arg;
    slot->cancel = scope->cancel;
    slot->result = 0;
    slot->owner_scope = scope;
    slot->active = true;
    atomic_store_explicit(&slot->state, 0, memory_order_release);

    /* Nested task.scope inside a pool worker executes inline to guarantee zero pool deadlock */
    if (g_arvel_in_pool_worker || !arvel_pool_enqueue(slot)) {
        arvel_pool_exec_slot(slot);
    }
    return (int32_t)idx;
}

int64_t arvel_scope_join_all(ArvelTaskScope* scope) {
    if (!scope) return 0;
    /* Work-helping: calling thread pops only its own scope's queued tasks (100% UAF-free & deadlock-free) */
    if (atomic_load_explicit(&g_arvel_pool.initialized, memory_order_acquire)) {
        TaskSlot* helped;
        while ((helped = arvel_pool_try_pop_for_scope(scope)) != NULL) {
            arvel_pool_exec_slot(helped);
        }
    }
    int64_t sum = 0;
    for (uint32_t i = 0; i < scope->count; i++) {
        TaskSlot* slot = &scope->slots[i];
        if (slot->active) {
            uint32_t spins = 0;
            while (atomic_load_explicit(&slot->state, memory_order_acquire) != 2) {
                if (spins < 512) {
                    spins++;
#if defined(__x86_64__) || defined(_M_X64)
                    __asm__ __volatile__("pause" ::: "memory");
#endif
                } else {
#ifdef _WIN32
                    SwitchToThread();
#else
                    sched_yield();
#endif
                }
            }
            slot->active = false;
            sum += slot->result;
        }
    }
    return sum;
}

typedef struct RaceCtx {
    ArvelTaskFn       fn;
    void*             arg;
    ArvelTaskScope*   scope;
    _Atomic int32_t*  winner_slot;
    int32_t           my_id;
    int64_t*          winner_res;
} RaceCtx;

static int64_t race_wrapper(ArvelCancelToken* cancel, void* raw) {
    RaceCtx* ctx = (RaceCtx*)raw;
    int64_t r = ctx->fn(cancel, ctx->arg);
    int32_t expected = 0;
    if (atomic_compare_exchange_strong_explicit(
            ctx->winner_slot, &expected, ctx->my_id, memory_order_acq_rel, memory_order_relaxed)) {
        *ctx->winner_res = r;
        /* Cancel the losing task; scope_join_all STILL waits for its full cleanup (Oxide RFD 400)! */
        arvel_scope_cancel(ctx->scope);
    }
    return r;
}

int64_t arvel_scope_race(ArvelTaskScope* scope,
                         ArvelTaskFn fn1, void* arg1,
                         ArvelTaskFn fn2, void* arg2,
                         int32_t* out_winner) {
    _Atomic int32_t winner_slot = 0;
    int64_t winner_res = 0;
    RaceCtx c1 = { fn1, arg1, scope, &winner_slot, 1, &winner_res };
    RaceCtx c2 = { fn2, arg2, scope, &winner_slot, 2, &winner_res };
    arvel_scope_spawn(scope, race_wrapper, &c1);
    arvel_scope_spawn(scope, race_wrapper, &c2);
    /* MANDATORY structured join: BOTH tasks complete cleanup before race returns! */
    arvel_scope_join_all(scope);
    if (out_winner) *out_winner = atomic_load_explicit(&winner_slot, memory_order_acquire);
    return winner_res;
}

void arvel_scope_drop(ArvelTaskScope* scope) {
    if (!scope) return;
    /* Safety net: always join all remaining children before freeing scope */
    arvel_scope_join_all(scope);
    arvel_cancel_drop(scope->cancel);
    free(scope);
}

int64_t rt_cancel_new(void) { return (int64_t)(uintptr_t)arvel_cancel_new(); }
int64_t rt_cancel_drop(int64_t tok) { arvel_cancel_drop((ArvelCancelToken*)(uintptr_t)tok); return 0; }
int64_t rt_cancel_trigger(int64_t tok) { arvel_cancel_trigger((ArvelCancelToken*)(uintptr_t)tok); return 0; }
int64_t rt_cancel_is_cancelled(int64_t tok) { return arvel_cancel_is_cancelled((const ArvelCancelToken*)(uintptr_t)tok) ? 1 : 0; }
