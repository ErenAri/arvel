/*
 * ARVEL V1 Microbenchmark: Biased Reference Counting (`Shared[T]`) vs Atomic `Arc`-Style RC
 *
 * Measures 50,000,000 single-threaded clone+drop cycles (the ~95% common case) with a noinline
 * call barrier so neither implementation is folded away by the optimizer.
 */

#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <stdatomic.h>
#include <time.h>
#include "arvel_v1.h"

#define ITERATIONS 50000000ULL

static double now_ms(void) {
    struct timespec ts;
    timespec_get(&ts, TIME_UTC);
    return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

typedef struct {
    _Atomic uint32_t strong_rc;
    int64_t          value;
} AtomicArcBox;

static inline AtomicArcBox* atomic_arc_clone(AtomicArcBox* box) {
    atomic_fetch_add_explicit(&box->strong_rc, 1, memory_order_relaxed);
    return box;
}

static inline void atomic_arc_drop(AtomicArcBox* box) {
    if (atomic_fetch_sub_explicit(&box->strong_rc, 1, memory_order_acq_rel) == 1) {
        free(box);
    }
}

int main(void) {
    /* 1. ARVEL Inlined BRC Fast Path (0 atomic RMWs, 0 call overhead on owning thread!) */
    ArvelSharedBox* brc = arvel_shared_new(42, NULL);
    double t0 = now_ms();
    int64_t brc_sink = 0;
    for (uint64_t i = 0; i < ITERATIONS; ++i) {
        ArvelSharedBox* c = arvel_shared_clone_fast(brc);
        __asm__ volatile("" : "+r"(c) : : "memory");
        brc_sink += c->value;
        arvel_shared_drop_fast(c);
    }
    double brc_ms = now_ms() - t0;
    arvel_shared_drop(brc);

    /* 2. Standard Inlined Atomic Arc (LOCK XADD / atomic RMW every op) */
    AtomicArcBox* arc = (AtomicArcBox*)malloc(sizeof(AtomicArcBox));
    atomic_init(&arc->strong_rc, 1);
    arc->value = 42;
    double t1 = now_ms();
    int64_t arc_sink = 0;
    for (uint64_t i = 0; i < ITERATIONS; ++i) {
        AtomicArcBox* c = atomic_arc_clone(arc);
        __asm__ volatile("" : "+r"(c) : : "memory");
        arc_sink += c->value;
        atomic_arc_drop(c);
    }
    double arc_ms = now_ms() - t1;
    atomic_arc_drop(arc);

    double brc_ns = (brc_ms * 1e6) / (double)ITERATIONS;
    double arc_ns = (arc_ms * 1e6) / (double)ITERATIONS;
    printf("BENCH: brc-microbench (iters=%llu, checksum_eq=%d)\n",
           (unsigned long long)ITERATIONS, brc_sink == arc_sink);
    printf("  ARVEL BRC (0 atomic RMW):  %7.2f ms  (%5.2f ns/clone+drop)\n", brc_ms, brc_ns);
    printf("  Atomic Arc (LOCK XADD):    %7.2f ms  (%5.2f ns/clone+drop)\n", arc_ms, arc_ns);
    printf("  BRC Speedup vs Atomic Arc: %5.2fx\n", arc_ms / brc_ms);
    return (brc_sink == arc_sink) ? 0 : 1;
}
