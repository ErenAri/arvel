/*
 * ARVEL V1 Benchmark: Parallel Read-Only Graph Queries via `task.scope` + `freeze PinnedHandle[T]`
 *
 * Demonstrates linear multi-core scaling with ZERO locks, ZERO atomics, and ZERO generation checks
 * on the read hot path (`arvel_arena_get_pinned` inside a frozen arena region).
 */

#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <time.h>
#include "arvel_rt.h"
#include "arvel_v1.h"

#define NUM_NODES   20000
#define DEG         8
#define NUM_QUERIES 2400
#define WALK_STEPS  4000

typedef struct {
    int64_t  weight;
    uint64_t neighbors[DEG]; /* Pinned handles after freeze */
} GraphNode;

typedef struct {
    ArvelArena* arena;
    uint64_t*   pinned;
    int         q_start;
    int         q_end;
} WorkerCtx;

static double now_ms(void) {
    struct timespec ts;
    timespec_get(&ts, TIME_UTC);
    return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

static int64_t query_worker(ArvelCancelToken* cancel, void* arg) {
    (void)cancel;
    WorkerCtx* ctx = (WorkerCtx*)arg;
    int64_t total_hash = 0;
    for (int q = ctx->q_start; q < ctx->q_end; ++q) {
        uint64_t cur = ctx->pinned[(size_t)(q * 97) % NUM_NODES];
        uint64_t acc = (uint64_t)q * 0x9E3779B97F4A7C15ULL;
        for (int step = 0; step < WALK_STEPS; ++step) {
            const GraphNode* n = (const GraphNode*)arvel_arena_get_pinned(ctx->arena, cur);
            acc = (acc * 1315423911ULL) ^ (uint64_t)n->weight;
            cur = n->neighbors[(acc >> 17) & (DEG - 1)];
        }
        total_hash += (int64_t)acc;
    }
    return total_hash;
}

static void run_with_threads(ArvelArena* arena, uint64_t* pinned, int nthreads, double* out_ms, int64_t* out_xor) {
    WorkerCtx ctxs[16];
    int chunk = NUM_QUERIES / nthreads;
    double t0 = now_ms();
    if (nthreads == 1) {
        ctxs[0].arena = arena;
        ctxs[0].pinned = pinned;
        ctxs[0].q_start = 0;
        ctxs[0].q_end = NUM_QUERIES;
        *out_xor = query_worker(NULL, &ctxs[0]);
    } else {
        ArvelTaskScope* sc = arvel_scope_new();
        for (int t = 0; t < nthreads; ++t) {
            ctxs[t].arena = arena;
            ctxs[t].pinned = pinned;
            ctxs[t].q_start = t * chunk;
            ctxs[t].q_end = (t == nthreads - 1) ? NUM_QUERIES : (t + 1) * chunk;
            arvel_scope_spawn(sc, query_worker, &ctxs[t]);
        }
        /* arvel_scope_join_all sums task return values; deterministic across thread counts! */
        *out_xor = arvel_scope_join_all(sc);
        arvel_scope_drop(sc);
    }
    *out_ms = now_ms() - t0;
}

int main(void) {
    ArvelArena* arena = arvel_arena_new(sizeof(GraphNode), NUM_NODES, 1);
    uint64_t* handles = (uint64_t*)malloc(NUM_NODES * sizeof(uint64_t));
    uint64_t* pinned = (uint64_t*)malloc(NUM_NODES * sizeof(uint64_t));

    /* 1. Build graph in mutable Arena[GraphNode] */
    for (int i = 0; i < NUM_NODES; ++i) {
        GraphNode node;
        node.weight = (int64_t)((uint64_t)(i + 1) * 2654435761ULL);
        for (int d = 0; d < DEG; ++d) node.neighbors[d] = 0;
        handles[i] = arvel_arena_insert(arena, &node);
    }
    /* 2. Freeze: pin all handles once (`freeze arena as ro`) */
    for (int i = 0; i < NUM_NODES; ++i) {
        pinned[i] = arvel_arena_pin(arena, handles[i]);
    }
    /* Wire deterministic edges using pinned handles */
    uint64_t rng = 0x123456789ABCDEF0ULL;
    for (int i = 0; i < NUM_NODES; ++i) {
        GraphNode* n = (GraphNode*)arvel_arena_get_pinned(arena, pinned[i]);
        for (int d = 0; d < DEG; ++d) {
            rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17;
            n->neighbors[d] = pinned[rng % NUM_NODES];
        }
    }

    int thread_counts[] = { 1, 2, 4, 6 };
    double base_ms = 0.0;
    printf("BENCH: parallel-graph-query (nodes=%d, queries=%d, walk_steps=%d)\n",
           NUM_NODES, NUM_QUERIES, WALK_STEPS);
    for (int i = 0; i < 4; ++i) {
        int nt = thread_counts[i];
        double ms = 0.0;
        int64_t checksum = 0;
        run_with_threads(arena, pinned, nt, &ms, &checksum);
        if (i == 0) base_ms = ms;
        printf("  threads=%d  time_ms=%7.2f  speedup=%5.2fx  checksum=0x%016llx\n",
               nt, ms, base_ms / ms, (unsigned long long)checksum);
    }

    free(handles);
    free(pinned);
    arvel_arena_drop(arena);
    return 0;
}
