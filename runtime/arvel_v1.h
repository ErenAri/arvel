/*
 * ARVEL V1 Runtime:
 *   1. Opt-In Shared[T] / Weak[T] Biased Reference Counting (INV-03, Spec 02 Section 3)
 *   2. Colorless Cancellation-Safe Structured Concurrency: task.scope, CancelToken,
 *      and Cooperative Task Budgets (INV-13, Spec 05 Section 1)
 */

#ifndef ARVEL_V1_H
#define ARVEL_V1_H

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ---- 1. Biased Reference Counting (Shared[T] / Weak[T]) ---- */

#define ARVEL_TID_TOMBSTONE ((uint64_t)0xFFFFFFFFFFFFFFFFULL)

typedef struct ArvelSharedBox {
    uint64_t owner_tid; /* _Atomic uint64_t in arvel_v1.c */
    uint32_t local_rc;  /* Non-atomic fast-path count (owner thread ONLY) */
    uint32_t shared_rc; /* _Atomic uint32_t in arvel_v1.c */
    uint32_t weak_rc;   /* _Atomic uint32_t in arvel_v1.c */
    uint32_t dropped;   /* _Atomic uint32_t in arvel_v1.c */
    int64_t  value;
    void (*drop_fn)(int64_t val);
} ArvelSharedBox;
typedef void (*ArvelDropFn)(int64_t val);

extern _Thread_local uint64_t g_arvel_tls_tid;

uint64_t        arvel_self_tid(void);
ArvelSharedBox* arvel_shared_new(int64_t val, ArvelDropFn drop_fn);
ArvelSharedBox* arvel_shared_clone(ArvelSharedBox* box);
ArvelSharedBox* arvel_shared_clone_slow(ArvelSharedBox* box);
ArvelSharedBox* arvel_shared_clone_shared(ArvelSharedBox* box);
void            arvel_shared_drop(ArvelSharedBox* box);
void            arvel_shared_drop_slow(ArvelSharedBox* box);

/* Always-inlined BRC owner-thread fast path (0 atomic RMWs, 0 call overhead!) */
static inline ArvelSharedBox* arvel_shared_clone_fast(ArvelSharedBox* box) {
    if (!box) return NULL;
    uint64_t self = g_arvel_tls_tid;
    if (__builtin_expect(box->owner_tid == self && self != 0, 1)) {
        box->local_rc += 1;
        return box;
    }
    return arvel_shared_clone_slow(box);
}

static inline void arvel_shared_drop_fast(ArvelSharedBox* box) {
    if (!box) return;
    uint64_t self = g_arvel_tls_tid;
    if (__builtin_expect(box->owner_tid == self && self != 0 && box->local_rc > 1, 1)) {
        box->local_rc -= 1;
        return;
    }
    arvel_shared_drop_slow(box);
}
int64_t         arvel_shared_get(const ArvelSharedBox* box);
uint32_t        arvel_shared_local_rc(const ArvelSharedBox* box);
uint32_t        arvel_shared_shared_rc(const ArvelSharedBox* box);

/* Weak[T] */
ArvelSharedBox* arvel_shared_downgrade(ArvelSharedBox* box);
ArvelSharedBox* arvel_weak_upgrade(ArvelSharedBox* box);
void            arvel_weak_drop(ArvelSharedBox* box);

/* Uniform 64-bit source-level BRC shims */
int64_t rt_shared_new(int64_t val);
int64_t rt_shared_clone(int64_t box_i64);
int64_t rt_shared_drop(int64_t box_i64);
int64_t rt_shared_get(int64_t box_i64);
int64_t rt_shared_downgrade(int64_t box_i64);
int64_t rt_weak_upgrade(int64_t box_i64);
int64_t rt_weak_drop(int64_t box_i64);

/* ---- 2. Colorless Structured Concurrency (task.scope + CancelToken) ---- */

#define ARVEL_BUDGET_QUANTUM 1024

typedef struct ArvelCancelToken ArvelCancelToken;
typedef struct ArvelTaskScope   ArvelTaskScope;
typedef int64_t (*ArvelTaskFn)(ArvelCancelToken* cancel, void* arg);

ArvelCancelToken* arvel_cancel_new(void);
void              arvel_cancel_drop(ArvelCancelToken* tok);
void              arvel_cancel_trigger(ArvelCancelToken* tok);
bool              arvel_cancel_is_cancelled(const ArvelCancelToken* tok);
void              arvel_cancel_link(ArvelCancelToken* parent, ArvelCancelToken* child);
typedef void (*ArvelWakerFn)(void* ctx);
int32_t           arvel_cancel_register_waker(ArvelCancelToken* tok, ArvelWakerFn fn, void* ctx);
void              arvel_cancel_unregister_waker(ArvelCancelToken* tok, int32_t slot);

/* Cooperative 1024-tick task budget poll: returns true if cancelled */
bool arvel_task_poll_budget(const ArvelCancelToken* tok, uint32_t* budget_counter);

ArvelTaskScope*   arvel_scope_new(void);
ArvelCancelToken* arvel_scope_cancel_token(ArvelTaskScope* scope);
void              arvel_scope_cancel(ArvelTaskScope* scope);
int32_t           arvel_scope_spawn(ArvelTaskScope* scope, ArvelTaskFn fn, void* arg);
int64_t           arvel_scope_join_all(ArvelTaskScope* scope);
int64_t           arvel_scope_race(ArvelTaskScope* scope,
                                   ArvelTaskFn fn1, void* arg1,
                                   ArvelTaskFn fn2, void* arg2,
                                   int32_t* out_winner);
void              arvel_scope_drop(ArvelTaskScope* scope);

/* Uniform 64-bit source-level concurrency shims */
int64_t rt_cancel_new(void);
int64_t rt_cancel_drop(int64_t tok);
int64_t rt_cancel_trigger(int64_t tok);
int64_t rt_cancel_is_cancelled(int64_t tok);

#ifdef __cplusplus
}
#endif

#endif /* ARVEL_V1_H */
