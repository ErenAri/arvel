/*
 * ARVEL V0 Minimal Native Runtime Implementation (C11)
 */

#include "arvel_rt.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* ---- Deterministic Trap Handlers ---- */

void arvel_trap_overflow(void) {
    fputs("ARVEL_TRAP:OVERFLOW\n", stderr);
    fflush(stderr);
    exit(ARVEL_EXIT_TRAP_OVERFLOW);
}

void arvel_trap_div_zero(void) {
    fputs("ARVEL_TRAP:DIV_ZERO\n", stderr);
    fflush(stderr);
    exit(ARVEL_EXIT_TRAP_DIV_ZERO);
}

void arvel_trap_arena_stale(void) {
    fputs("ARVEL_TRAP:ARENA_STALE\n", stderr);
    fflush(stderr);
    exit(ARVEL_EXIT_TRAP_ARENA_STALE);
}

void arvel_trap_unreachable(void) {
    fputs("ARVEL_TRAP:UNREACHABLE\n", stderr);
    fflush(stderr);
    exit(ARVEL_EXIT_TRAP_UNREACHABLE);
}

/* ---- 64-bit Generational Handle Helpers ---- */

static inline uint32_t handle_index(ArvelHandle h) {
    return (uint32_t)(h & 0xFFFFFFFFULL);
}

static inline uint32_t handle_meta(ArvelHandle h) {
    return (uint32_t)(h >> 32);
}

static inline ArvelHandle make_handle(uint32_t index, uint32_t meta) {
    return ((uint64_t)meta << 32) | (uint64_t)index;
}

/* ---- Generational Arena[T] ---- */

static void arena_grow(ArvelArena* arena, uint32_t min_cap) {
    uint32_t new_cap = arena->cap ? arena->cap * 2U : 16U;
    while (new_cap < min_cap) {
        new_cap *= 2U;
    }
    uint8_t*  new_vals = (uint8_t*)realloc(arena->values, (size_t)new_cap * (size_t)arena->elem_size);
    uint32_t* new_meta = (uint32_t*)realloc(arena->meta, (size_t)new_cap * sizeof(uint32_t));
    uint32_t* new_free = (uint32_t*)realloc(arena->free_next, (size_t)new_cap * sizeof(uint32_t));
    if (!new_vals || !new_meta || !new_free) {
        fputs("ARVEL_TRAP:OOM\n", stderr);
        exit(105);
    }
    arena->values = new_vals;
    arena->meta = new_meta;
    arena->free_next = new_free;
    arena->cap = new_cap;
}

ArvelArena* arvel_arena_new(uint32_t elem_size, uint32_t initial_cap, uint8_t tag) {
    ArvelArena* a = (ArvelArena*)calloc(1, sizeof(ArvelArena));
    if (!a) {
        fputs("ARVEL_TRAP:OOM\n", stderr);
        exit(105);
    }
    a->elem_size = elem_size > 0 ? elem_size : 1U;
    a->free_head = ARVEL_FREE_NONE;
    a->tag = tag;
    if (initial_cap > 0) {
        arena_grow(a, initial_cap);
    }
    return a;
}

void arvel_arena_drop(ArvelArena* arena) {
    if (!arena) return;
    free(arena->values);
    free(arena->meta);
    free(arena->free_next);
    free(arena);
}

ArvelHandle arvel_arena_insert(ArvelArena* arena, const void* elem_ptr) {
    uint32_t idx;
    uint32_t meta;
    if (arena->free_head != ARVEL_FREE_NONE) {
        idx = arena->free_head;
        arena->free_head = arena->free_next[idx];
        uint32_t old_gen = arena->meta[idx] & ARVEL_GEN_MASK;
        uint32_t new_gen = (old_gen + 1U) | ARVEL_GEN_LIVE_BIT; /* odd = live */
        meta = ((uint32_t)arena->tag << 24) | (new_gen & ARVEL_GEN_MASK);
        arena->meta[idx] = meta;
    } else {
        if (arena->len == arena->cap) {
            arena_grow(arena, arena->len + 1U);
        }
        idx = arena->len++;
        meta = ((uint32_t)arena->tag << 24) | ARVEL_GEN_LIVE_BIT; /* gen = 1 (odd = live) */
        arena->meta[idx] = meta;
        arena->free_next[idx] = ARVEL_FREE_NONE;
    }
    if (elem_ptr) {
        memcpy(arena->values + (size_t)idx * (size_t)arena->elem_size, elem_ptr, arena->elem_size);
    } else {
        memset(arena->values + (size_t)idx * (size_t)arena->elem_size, 0, arena->elem_size);
    }
    arena->live_count++;
    return make_handle(idx, meta);
}

bool arvel_arena_contains(const ArvelArena* arena, ArvelHandle h) {
    if (!arena || h == ARVEL_HANDLE_INVALID) return false;
    uint32_t idx = handle_index(h);
    uint32_t hm  = handle_meta(h);
    if (idx >= arena->len) return false;
    if ((hm & ARVEL_GEN_LIVE_BIT) == 0U) return false;
    return arena->meta[idx] == hm;
}

bool arvel_arena_remove(ArvelArena* arena, ArvelHandle h, void* out_elem) {
    if (!arvel_arena_contains(arena, h)) return false;
    uint32_t idx = handle_index(h);
    if (out_elem) {
        memcpy(out_elem, arena->values + (size_t)idx * (size_t)arena->elem_size, arena->elem_size);
    }
    uint32_t old_gen = arena->meta[idx] & ARVEL_GEN_MASK;
    if (old_gen >= ARVEL_GEN_MAX_LIVE) {
        /* Slot retirement: ABA impossibility guarantee (Spec 02 Section 2.2) */
        arena->meta[idx] = ((uint32_t)arena->tag << 24) | 0U; /* permanently dead, not pushed to free list */
    } else {
        uint32_t dead_gen = (old_gen + 1U) & ARVEL_GEN_MASK; /* even = free */
        arena->meta[idx] = ((uint32_t)arena->tag << 24) | dead_gen;
        arena->free_next[idx] = arena->free_head;
        arena->free_head = idx;
    }
    arena->live_count--;
    return true;
}

void* arvel_arena_get_checked(ArvelArena* arena, ArvelHandle h) {
    if (!arvel_arena_contains(arena, h)) {
        arvel_trap_arena_stale();
    }
    uint32_t idx = handle_index(h);
    return arena->values + (size_t)idx * (size_t)arena->elem_size;
}

void* arvel_arena_try_get(ArvelArena* arena, ArvelHandle h) {
    if (!arvel_arena_contains(arena, h)) return NULL;
    uint32_t idx = handle_index(h);
    return arena->values + (size_t)idx * (size_t)arena->elem_size;
}

bool arvel_arena_try_get2(ArvelArena* arena, ArvelHandle h1, ArvelHandle h2,
                          void** out1, void** out2) {
    if (h1 == h2) return false; /* Disjointness guard for with2_mut */
    if (!arvel_arena_contains(arena, h1) || !arvel_arena_contains(arena, h2)) {
        return false;
    }
    uint32_t i1 = handle_index(h1);
    uint32_t i2 = handle_index(h2);
    if (i1 == i2) return false;
    *out1 = arena->values + (size_t)i1 * (size_t)arena->elem_size;
    *out2 = arena->values + (size_t)i2 * (size_t)arena->elem_size;
    return true;
}

ArvelPinnedHandle arvel_arena_pin(const ArvelArena* arena, ArvelHandle h) {
    if (!arvel_arena_contains(arena, h)) {
        return ARVEL_PINNED_INVALID;
    }
    return handle_index(h);
}

const void* arvel_arena_get_pinned(const ArvelArena* arena, ArvelPinnedHandle ph) {
    /* Zero generation check overhead: branded Skolem(level, brand_id) proved validity statically! */
    return arena->values + (size_t)ph * (size_t)arena->elem_size;
}

/* ---- Minimal Native Verification I/O ---- */

void arvel_print_i64(int64_t v) {
    printf("%lld\n", (long long)v);
}

void arvel_print_u64_hex(uint64_t v) {
    printf("0x%016llx\n", (unsigned long long)v);
}

void arvel_print_f64(double v) {
    printf("%.17g\n", v);
}
