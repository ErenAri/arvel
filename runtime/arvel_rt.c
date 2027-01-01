/*
 * ARVEL V0 Minimal Native Runtime Implementation (C11)
 */

#ifndef _WIN32
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE
#endif
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#endif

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
    uint32_t new_cap = arena->cap ? arena->cap : 16U;
    while (new_cap < min_cap) {
        if (new_cap > UINT32_MAX / 2U) {
            new_cap = UINT32_MAX;
            break;
        }
        new_cap *= 2U;
    }
    size_t stride = arena->elem_size > sizeof(uint32_t) ? arena->elem_size : sizeof(uint32_t);
    if (new_cap > SIZE_MAX / stride) {
        fputs("ARVEL_TRAP:OOM\n", stderr);
        exit(105);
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
            if (arena->len == UINT32_MAX) {
                fputs("ARVEL_TRAP:OOM\n", stderr);
                exit(105);
            }
            /* Rebase a borrowed element if realloc moves the backing store. */
            size_t used = (size_t)arena->len * arena->elem_size;
            uintptr_t offset = (uintptr_t)elem_ptr - (uintptr_t)arena->values;
            bool internal = elem_ptr && offset < used;
            if (internal && used - offset < arena->elem_size) arvel_trap_arena_stale();
            arena_grow(arena, arena->len + 1U);
            if (internal) elem_ptr = arena->values + offset;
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
        memmove(out_elem, arena->values + (size_t)idx * (size_t)arena->elem_size, arena->elem_size);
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
    if (!out1 || !out2 || out1 == out2 || h1 == h2) return false;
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
    if (!arena || ph >= arena->len || !(arena->meta[ph] & ARVEL_GEN_LIVE_BIT)) {
        arvel_trap_arena_stale();
    }
    return arena->values + (size_t)ph * (size_t)arena->elem_size;
}

ArvelHandle arvel_arena_insert_words(ArvelArena* arena, int64_t w0, int64_t w1, int64_t w2, int64_t w3) {
    int64_t tmp[4] = { w0, w1, w2, w3 };
    if (!arena || arena->elem_size > sizeof(tmp)) arvel_trap_arena_stale();
    return arvel_arena_insert(arena, tmp);
}

/* Slots may have a non-word stride. Use memcpy for unaligned addresses. */
static size_t arena_word_offset(const ArvelArena* arena, uint32_t word) {
    if (!arena || word >= arena->elem_size / sizeof(int64_t)) arvel_trap_arena_stale();
    return (size_t)word * sizeof(int64_t);
}

int64_t arvel_arena_get_word(ArvelArena* arena, ArvelHandle h, uint32_t word_idx) {
    const uint8_t* p = arvel_arena_get_checked(arena, h);
    int64_t value;
    memcpy(&value, p + arena_word_offset(arena, word_idx), sizeof(value));
    return value;
}

void arvel_arena_set_word(ArvelArena* arena, ArvelHandle h, uint32_t word_idx, int64_t val) {
    uint8_t* p = arvel_arena_get_checked(arena, h);
    memcpy(p + arena_word_offset(arena, word_idx), &val, sizeof(val));
}

int64_t arvel_arena_get_pinned_word(const ArvelArena* arena, ArvelPinnedHandle ph, uint32_t word_idx) {
    const uint8_t* p = arvel_arena_get_pinned(arena, ph);
    int64_t value;
    memcpy(&value, p + arena_word_offset(arena, word_idx), sizeof(value));
    return value;
}

bool arvel_arena_swap_words_2(ArvelArena* arena, ArvelHandle h1, ArvelHandle h2,
                              uint32_t w1_idx, int64_t new_w1,
                              uint32_t w2_idx, int64_t new_w2) {
    void* p1 = NULL;
    void* p2 = NULL;
    if (!arvel_arena_try_get2(arena, h1, h2, &p1, &p2)) {
        return false;
    }
    if (w1_idx >= arena->elem_size / 8 || w2_idx >= arena->elem_size / 8) return false;
    memcpy((uint8_t*)p1 + 8u * w1_idx, &new_w1, sizeof(new_w1));
    memcpy((uint8_t*)p2 + 8u * w2_idx, &new_w2, sizeof(new_w2));
    return true;
}

/* ---- Minimal Bounds-Checked Dynamic Buffer (ArvelBuf) ---- */

static void buf_grow(ArvelBuf* buf, uint64_t min_cap) {
    uint64_t new_cap = buf->cap ? buf->cap * 2ULL : 16ULL;
    while (new_cap < min_cap) new_cap *= 2ULL;
    int64_t* nd = (int64_t*)realloc(buf->data, (size_t)new_cap * sizeof(int64_t));
    if (!nd) {
        fputs("ARVEL_TRAP:OOM\n", stderr);
        exit(105);
    }
    buf->data = nd;
    buf->cap = new_cap;
}

ArvelBuf* arvel_buf_new(uint64_t initial_cap) {
    ArvelBuf* b = (ArvelBuf*)calloc(1, sizeof(ArvelBuf));
    if (!b) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    if (initial_cap > 0) buf_grow(b, initial_cap);
    return b;
}

ArvelBuf* arvel_buf_zeros(uint64_t count) {
    ArvelBuf* b = arvel_buf_new(count > 0 ? count : 1);
    if (count > 0) {
        memset(b->data, 0, (size_t)count * sizeof(int64_t));
        b->len = count;
    }
    return b;
}

void arvel_buf_drop(ArvelBuf* buf) {
    if (!buf) return;
    free(buf->data);
    free(buf);
}

uint64_t arvel_buf_len(const ArvelBuf* buf) {
    return buf ? buf->len : 0ULL;
}

void arvel_buf_push(ArvelBuf* buf, int64_t val) {
    if (buf->len == buf->cap) buf_grow(buf, buf->len + 1ULL);
    buf->data[buf->len++] = val;
}

int64_t arvel_buf_pop(ArvelBuf* buf) {
    if (!buf || buf->len == 0) arvel_trap_unreachable();
    return buf->data[--buf->len];
}

int64_t arvel_buf_get(const ArvelBuf* buf, uint64_t idx) {
    if (!buf || idx >= buf->len) arvel_trap_unreachable();
    return buf->data[idx];
}

void arvel_buf_set(ArvelBuf* buf, uint64_t idx, int64_t val) {
    if (!buf || idx >= buf->len) arvel_trap_unreachable();
    buf->data[idx] = val;
}

/* ---- Minimal Native Verification I/O & IEEE-754 Bit Helpers ---- */

void arvel_print_i64(int64_t v) {
    printf("%lld\n", (long long)v);
}

void arvel_print_u64_hex(uint64_t v) {
    printf("0x%016llx\n", (unsigned long long)v);
}

void arvel_print_f64(double v) {
    printf("%.17g\n", v);
}

int64_t arvel_f64_to_bits(double v) {
    int64_t bits = 0;
    memcpy(&bits, &v, sizeof(bits));
    return bits;
}

double arvel_bits_to_f64(int64_t bits) {
    double v = 0.0;
    memcpy(&v, &bits, sizeof(v));
    return v;
}

/* ---- Source-Level Uniform 64-Bit ABI Runtime Shims (V0.5) ---- */

int64_t rt_arena_new(int64_t elem_size, int64_t cap, int64_t tag) {
    if ((uint64_t)elem_size > UINT32_MAX || (uint64_t)cap > UINT32_MAX ||
        (uint64_t)tag > UINT8_MAX) arvel_trap_arena_stale();
    return (int64_t)(uintptr_t)arvel_arena_new((uint32_t)elem_size, (uint32_t)cap, (uint8_t)tag);
}
int64_t rt_arena_drop(int64_t a) {
    arvel_arena_drop((ArvelArena*)(uintptr_t)a);
    return 0;
}
int64_t rt_arena_insert4(int64_t a, int64_t w0, int64_t w1, int64_t w2, int64_t w3) {
    return (int64_t)arvel_arena_insert_words((ArvelArena*)(uintptr_t)a, w0, w1, w2, w3);
}
int64_t rt_arena_remove(int64_t a, int64_t h) {
    return arvel_arena_remove((ArvelArena*)(uintptr_t)a, (ArvelHandle)h, NULL) ? 1 : 0;
}
int64_t rt_arena_contains(int64_t a, int64_t h) {
    return arvel_arena_contains((const ArvelArena*)(uintptr_t)a, (ArvelHandle)h) ? 1 : 0;
}
int64_t rt_arena_get(int64_t a, int64_t h, int64_t word) {
    if ((uint64_t)word > UINT32_MAX) arvel_trap_arena_stale();
    return arvel_arena_get_word((ArvelArena*)(uintptr_t)a, (ArvelHandle)h, (uint32_t)word);
}
int64_t rt_arena_set(int64_t a, int64_t h, int64_t word, int64_t val) {
    if ((uint64_t)word > UINT32_MAX) arvel_trap_arena_stale();
    arvel_arena_set_word((ArvelArena*)(uintptr_t)a, (ArvelHandle)h, (uint32_t)word, val);
    return 0;
}
int64_t rt_arena_pin(int64_t a, int64_t h) {
    ArvelPinnedHandle ph = arvel_arena_pin((const ArvelArena*)(uintptr_t)a, (ArvelHandle)h);
    return (ph == ARVEL_PINNED_INVALID) ? -1 : (int64_t)ph;
}
int64_t rt_arena_get_pinned(int64_t a, int64_t ph, int64_t word) {
    if ((uint64_t)ph > UINT32_MAX || (uint64_t)word > UINT32_MAX) arvel_trap_arena_stale();
    return arvel_arena_get_pinned_word((const ArvelArena*)(uintptr_t)a, (ArvelPinnedHandle)ph, (uint32_t)word);
}
int64_t rt_arena_with2_swap(int64_t a, int64_t h1, int64_t h2,
                            int64_t w1, int64_t v1, int64_t w2, int64_t v2) {
    if ((uint64_t)w1 > UINT32_MAX || (uint64_t)w2 > UINT32_MAX) return 0;
    return arvel_arena_swap_words_2((ArvelArena*)(uintptr_t)a, (ArvelHandle)h1, (ArvelHandle)h2,
                                    (uint32_t)w1, v1, (uint32_t)w2, v2) ? 1 : 0;
}

int64_t rt_buf_new(int64_t cap) {
    return (int64_t)(uintptr_t)arvel_buf_new((uint64_t)(cap > 0 ? cap : 0));
}
int64_t rt_buf_zeros(int64_t count) {
    return (int64_t)(uintptr_t)arvel_buf_zeros((uint64_t)(count > 0 ? count : 0));
}
int64_t rt_buf_drop(int64_t b) {
    arvel_buf_drop((ArvelBuf*)(uintptr_t)b);
    return 0;
}
int64_t rt_buf_len(int64_t b) {
    return (int64_t)arvel_buf_len((const ArvelBuf*)(uintptr_t)b);
}
int64_t rt_buf_push(int64_t b, int64_t val) {
    arvel_buf_push((ArvelBuf*)(uintptr_t)b, val);
    return 0;
}
int64_t rt_buf_pop(int64_t b) {
    return arvel_buf_pop((ArvelBuf*)(uintptr_t)b);
}
int64_t rt_buf_get(int64_t b, int64_t idx) {
    return arvel_buf_get((const ArvelBuf*)(uintptr_t)b, (uint64_t)idx);
}
int64_t rt_buf_set(int64_t b, int64_t idx, int64_t val) {
    arvel_buf_set((ArvelBuf*)(uintptr_t)b, (uint64_t)idx, val);
    return 0;
}

/* Strict IEEE-754 FMA & Canonical NaN helpers (bit-exact across Tier-1 & Tier-2) */
#include <math.h>
int64_t rt_fma_bits(int64_t a_bits, int64_t b_bits, int64_t c_bits) {
    double a = arvel_bits_to_f64(a_bits);
    double b = arvel_bits_to_f64(b_bits);
    double c = arvel_bits_to_f64(c_bits);
    double r = fma(a, b, c);
    if (isnan(r)) return 0x7ff8000000000000LL;
    return arvel_f64_to_bits(r);
}
int64_t rt_fadd_bits(int64_t a_bits, int64_t b_bits) {
    double r = arvel_bits_to_f64(a_bits) + arvel_bits_to_f64(b_bits);
    if (isnan(r)) return 0x7ff8000000000000LL;
    return arvel_f64_to_bits(r);
}
int64_t rt_fdiv_bits(int64_t a_bits, int64_t b_bits) {
    double r = arvel_bits_to_f64(a_bits) / arvel_bits_to_f64(b_bits);
    if (isnan(r)) return 0x7ff8000000000000LL;
    return arvel_f64_to_bits(r);
}

/* ---- V2-BOOTSTRAP-01 Minimal I/O & Bump-Memory Parity Shims ---- */
int64_t rt_print_i64(int64_t v) {
    printf("%lld\n", (long long)v);
    fflush(stdout);
    return 0;
}
int64_t rt_print_u64_hex(int64_t v) {
    printf("0x%016llx\n", (unsigned long long)(uint64_t)v);
    fflush(stdout);
    return 0;
}
int64_t rt_read_byte(void) {
    int c = fgetc(stdin);
    return (c == EOF) ? -1 : (int64_t)(uint8_t)c;
}
int64_t rt_write_byte(int64_t b) {
    fputc((int)(b & 0xFF), stdout);
    return 0;
}
int64_t rt_write_err_byte(int64_t b) {
    fputc((int)(b & 0xFF), stderr);
    return 0;
}
int64_t rt_exit(int64_t code) {
    fflush(stdout);
    fflush(stderr);
    exit((int)code);
}
int64_t rt_alloc(int64_t bytes) {
    size_t n = (bytes > 0) ? (size_t)bytes : 8;
    void* p = calloc(1, n);
    if (!p) {
        fputs("ARVEL_TRAP:OOM\n", stderr);
        exit(105);
    }
    return (int64_t)(uintptr_t)p;
}
int64_t rt_load_u8(int64_t addr) {
    return (int64_t)(*(const uint8_t*)(uintptr_t)addr);
}
int64_t rt_store_u8(int64_t addr, int64_t val) {
    *(uint8_t*)(uintptr_t)addr = (uint8_t)(val & 0xFF);
    return 0;
}
int64_t rt_load_i64(int64_t addr) {
    return *(const int64_t*)(uintptr_t)addr;
}
int64_t rt_store_i64(int64_t addr, int64_t val) {
    *(int64_t*)(uintptr_t)addr = val;
    return 0;
}

/* ---- V4-OSS-BENCH-1 Dense Contiguous u8 & f32 Buffers + f32 Math Shims ---- */
typedef struct ArvelU8Buf {
    uint8_t* data;
    size_t   len;
    size_t   cap;
} ArvelU8Buf;

int64_t rt_u8buf_new(int64_t init_cap) {
    ArvelU8Buf* b = (ArvelU8Buf*)malloc(sizeof(ArvelU8Buf));
    if (!b) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    size_t cap = (init_cap > 0) ? (size_t)init_cap : 64;
    b->data = (uint8_t*)malloc(cap);
    if (!b->data) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    b->len = 0;
    b->cap = cap;
    return (int64_t)(uintptr_t)b;
}

int64_t rt_u8buf_zeros(int64_t len) {
    ArvelU8Buf* b = (ArvelU8Buf*)malloc(sizeof(ArvelU8Buf));
    if (!b) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    size_t n = (len > 0) ? (size_t)len : 1;
    b->data = (uint8_t*)calloc(n, 1);
    if (!b->data) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    b->len = (len > 0) ? (size_t)len : 0;
    b->cap = n;
    return (int64_t)(uintptr_t)b;
}

int64_t rt_u8buf_drop(int64_t b_i64) {
    ArvelU8Buf* b = (ArvelU8Buf*)(uintptr_t)b_i64;
    if (b) { free(b->data); free(b); }
    return 0;
}

void arvel_u8buf_push(ArvelU8Buf* b, int64_t val) {
    if (b->len == b->cap) {
        size_t ncap = b->cap ? b->cap * 2 : 64;
        uint8_t* nd = (uint8_t*)realloc(b->data, ncap);
        if (!nd) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
        b->data = nd;
        b->cap = ncap;
    }
    b->data[b->len++] = (uint8_t)(val & 0xFF);
}

typedef struct ArvelF32Buf {
    float* data;
    size_t len;
    size_t cap;
} ArvelF32Buf;

int64_t rt_f32buf_new(int64_t init_cap) {
    ArvelF32Buf* b = (ArvelF32Buf*)malloc(sizeof(ArvelF32Buf));
    if (!b) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    size_t cap = (init_cap > 0) ? (size_t)init_cap : 64;
    b->data = (float*)malloc(cap * sizeof(float));
    if (!b->data) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    b->len = 0;
    b->cap = cap;
    return (int64_t)(uintptr_t)b;
}

int64_t rt_f32buf_zeros(int64_t len) {
    ArvelF32Buf* b = (ArvelF32Buf*)malloc(sizeof(ArvelF32Buf));
    if (!b) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    size_t n = (len > 0) ? (size_t)len : 1;
    b->data = (float*)calloc(n, sizeof(float));
    if (!b->data) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    b->len = (len > 0) ? (size_t)len : 0;
    b->cap = n;
    return (int64_t)(uintptr_t)b;
}

int64_t rt_f32buf_drop(int64_t b_i64) {
    ArvelF32Buf* b = (ArvelF32Buf*)(uintptr_t)b_i64;
    if (b) { free(b->data); free(b); }
    return 0;
}

static inline float bits_to_f32(int64_t bits) {
    uint32_t u = (uint32_t)(uint64_t)bits;
    float f;
    memcpy(&f, &u, sizeof(float));
    return f;
}

static inline int64_t f32_to_bits(float f) {
    uint32_t u;
    memcpy(&u, &f, sizeof(uint32_t));
    return (int64_t)(uint64_t)u;
}

int64_t rt_f32_exp(int64_t a) { return f32_to_bits(expf(bits_to_f32(a))); }
int64_t rt_f32_sin(int64_t a) { return f32_to_bits(sinf(bits_to_f32(a))); }
int64_t rt_f32_cos(int64_t a) { return f32_to_bits(cosf(bits_to_f32(a))); }
int64_t rt_f32_pow(int64_t a, int64_t b) { return f32_to_bits(powf(bits_to_f32(a), bits_to_f32(b))); }
int64_t rt_f32_to_i64_round(int64_t a) { return (int64_t)llroundf(bits_to_f32(a)); }

/* ---- V6-GLOBAL-BENCH Dense f64 & i32 Buffers + f64 Formatting ---- */
typedef struct ArvelF64Buf {
    double* data;
    size_t len;
    size_t cap;
} ArvelF64Buf;

int64_t rt_f64buf_new(int64_t init_cap) {
    ArvelF64Buf* b = (ArvelF64Buf*)malloc(sizeof(ArvelF64Buf));
    if (!b) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    size_t cap = (init_cap > 0) ? (size_t)init_cap : 64;
    b->data = (double*)malloc(cap * sizeof(double));
    if (!b->data) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    b->len = 0;
    b->cap = cap;
    return (int64_t)(uintptr_t)b;
}

int64_t rt_f64buf_zeros(int64_t len) {
    ArvelF64Buf* b = (ArvelF64Buf*)malloc(sizeof(ArvelF64Buf));
    if (!b) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    size_t n = (len > 0) ? (size_t)len : 1;
    b->data = (double*)calloc(n, sizeof(double));
    if (!b->data) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    b->len = (len > 0) ? (size_t)len : 0;
    b->cap = n;
    return (int64_t)(uintptr_t)b;
}

int64_t rt_f64buf_drop(int64_t b_i64) {
    ArvelF64Buf* b = (ArvelF64Buf*)(uintptr_t)b_i64;
    if (b) { free(b->data); free(b); }
    return 0;
}

int64_t rt_f64buf_push_bits(int64_t b_i64, int64_t bits) {
    ArvelF64Buf* b = (ArvelF64Buf*)(uintptr_t)b_i64;
    if (b->len == b->cap) {
        size_t ncap = b->cap ? b->cap * 2 : 64;
        double* nd = (double*)realloc(b->data, ncap * sizeof(double));
        if (!nd) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
        b->data = nd;
        b->cap = ncap;
    }
    double d;
    memcpy(&d, &bits, sizeof(double));
    b->data[b->len++] = d;
    return 0;
}

int64_t rt_f32buf_push_bits(int64_t b_i64, int64_t bits) {
    ArvelF32Buf* b = (ArvelF32Buf*)(uintptr_t)b_i64;
    if (b->len == b->cap) {
        size_t ncap = b->cap ? b->cap * 2 : 64;
        float* nd = (float*)realloc(b->data, ncap * sizeof(float));
        if (!nd) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
        b->data = nd;
        b->cap = ncap;
    }
    uint32_t u = (uint32_t)(uint64_t)bits;
    float f;
    memcpy(&f, &u, sizeof(float));
    b->data[b->len++] = f;
    return 0;
}

typedef struct ArvelI32Buf {
    int32_t* data;
    size_t len;
    size_t cap;
} ArvelI32Buf;

int64_t rt_i32buf_new(int64_t init_cap) {
    ArvelI32Buf* b = (ArvelI32Buf*)malloc(sizeof(ArvelI32Buf));
    if (!b) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    size_t cap = (init_cap > 0) ? (size_t)init_cap : 64;
    b->data = (int32_t*)malloc(cap * sizeof(int32_t));
    if (!b->data) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    b->len = 0;
    b->cap = cap;
    return (int64_t)(uintptr_t)b;
}

int64_t rt_i32buf_zeros(int64_t len) {
    ArvelI32Buf* b = (ArvelI32Buf*)malloc(sizeof(ArvelI32Buf));
    if (!b) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    size_t n = (len > 0) ? (size_t)len : 1;
    b->data = (int32_t*)calloc(n, sizeof(int32_t));
    if (!b->data) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    b->len = (len > 0) ? (size_t)len : 0;
    b->cap = n;
    return (int64_t)(uintptr_t)b;
}

int64_t rt_i32buf_push(int64_t b_i64, int64_t val) {
    ArvelI32Buf* b = (ArvelI32Buf*)(uintptr_t)b_i64;
    if (b->len == b->cap) {
        size_t ncap = b->cap ? b->cap * 2 : 64;
        int32_t* nd = (int32_t*)realloc(b->data, ncap * sizeof(int32_t));
        if (!nd) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
        b->data = nd;
        b->cap = ncap;
    }
    b->data[b->len++] = (int32_t)val;
    return 0;
}

int64_t rt_i32buf_drop(int64_t b_i64) {
    ArvelI32Buf* b = (ArvelI32Buf*)(uintptr_t)b_i64;
    if (b) { free(b->data); free(b); }
    return 0;
}

int64_t rt_print_f64_fixed9(int64_t bits) {
    double d;
    memcpy(&d, &bits, sizeof(double));
    printf("%.9f\n", d);
    return 0;
}

int64_t rt_print_f64_fixed6(int64_t bits) {
    double d;
    memcpy(&d, &bits, sizeof(double));
    printf("%.6f\n", d);
    return 0;
}

/* ---- V7-BATCH-1 Pillar 2: First-Class 32-Byte SIMD-Aligned Generational SoaArena ---- */
static void* arvel_aligned32_calloc(size_t bytes) {
    size_t sz = bytes > 0 ? ((bytes + 31) & ~(size_t)31) : 32;
#ifdef _WIN32
    void* p = _aligned_malloc(sz, 32);
    if (!p) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    memset(p, 0, sz);
    return p;
#else
    void* p = NULL;
    if (posix_memalign(&p, 32, sz) != 0 || !p) {
        fputs("ARVEL_TRAP:OOM\n", stderr);
        exit(105);
    }
    memset(p, 0, sz);
    return p;
#endif
}

static void arvel_aligned32_free(void* p) {
    if (!p) return;
#ifdef _WIN32
    _aligned_free(p);
#else
    free(p);
#endif
}

typedef struct ArvelSoaArena {
    uint32_t ncols;
    uint32_t cap;
    uint32_t len;       /* high-water mark (dense when no removals) */
    uint32_t live_cnt;
    uint32_t free_head;
    uint8_t  col_strides[32]; /* 8, 4, or 1 bytes per element */
    uint8_t* cols[32];        /* 32-byte SIMD-aligned contiguous column arrays */
    uint32_t* gen;            /* 32-bit generation per slot (odd = live, even = dead) */
    uint32_t* free_next;
} ArvelSoaArena;

int64_t rt_soa_arena_new(int64_t ncols_i64, int64_t init_cap, int64_t stride_mask) {
    if (init_cap > UINT32_MAX) arvel_trap_arena_stale();
    ArvelSoaArena* a = (ArvelSoaArena*)calloc(1, sizeof(ArvelSoaArena));
    if (!a) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    uint32_t ncols = (ncols_i64 > 0 && ncols_i64 <= 32) ? (uint32_t)ncols_i64 : 1;
    uint32_t cap = (init_cap > 0) ? (uint32_t)init_cap : 64;
    a->ncols = ncols;
    a->cap = cap;
    a->len = 0;
    a->live_cnt = 0;
    a->free_head = UINT32_MAX;
    a->gen = (uint32_t*)calloc(cap, sizeof(uint32_t));
    a->free_next = (uint32_t*)malloc(cap * sizeof(uint32_t));
    if (!a->gen || !a->free_next) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    for (uint32_t c = 0; c < ncols; c++) {
        int code = (int)((stride_mask >> (c * 2)) & 3);
        uint8_t st = (code == 1) ? 4 : (code == 2 ? 1 : 8);
        a->col_strides[c] = st;
        a->cols[c] = (uint8_t*)arvel_aligned32_calloc((size_t)cap * (size_t)st);
    }
    return (int64_t)(uintptr_t)a;
}

static void soa_arena_grow(ArvelSoaArena* a) {
    if (a->cap > UINT32_MAX / 2u) arvel_trap_arena_stale();
    uint32_t ncap = a->cap ? a->cap * 2 : 64;
    uint32_t* ngen = (uint32_t*)calloc(ncap, sizeof(uint32_t));
    uint32_t* nfn = (uint32_t*)malloc(ncap * sizeof(uint32_t));
    if (!ngen || !nfn) { fputs("ARVEL_TRAP:OOM\n", stderr); exit(105); }
    memcpy(ngen, a->gen, a->cap * sizeof(uint32_t));
    memcpy(nfn, a->free_next, a->cap * sizeof(uint32_t));
    free(a->gen);
    free(a->free_next);
    a->gen = ngen;
    a->free_next = nfn;
    for (uint32_t c = 0; c < a->ncols; c++) {
        size_t st = a->col_strides[c];
        uint8_t* nc = (uint8_t*)arvel_aligned32_calloc((size_t)ncap * st);
        memcpy(nc, a->cols[c], (size_t)a->cap * st);
        arvel_aligned32_free(a->cols[c]);
        a->cols[c] = nc;
    }
    a->cap = ncap;
}

int64_t rt_soa_arena_insert(int64_t a_i64, int64_t struct_ptr, int64_t ncols_i64) {
    ArvelSoaArena* a = (ArvelSoaArena*)(uintptr_t)a_i64;
    uint32_t slot;
    if (a->free_head != UINT32_MAX) {
        slot = a->free_head;
        a->free_head = a->free_next[slot];
    } else {
        if (a->len == a->cap) soa_arena_grow(a);
        slot = a->len++;
    }
    uint32_t g = (a->gen[slot] + 1u) | 1u; /* odd = live */
    a->gen[slot] = g;
    a->live_cnt++;
    const uint8_t* src = (const uint8_t*)(uintptr_t)struct_ptr;
    uint32_t nc = (uint32_t)ncols_i64;
    if (nc > a->ncols) nc = a->ncols;
    for (uint32_t c = 0; c < nc; c++) {
        size_t st = a->col_strides[c];
        memcpy(a->cols[c] + (size_t)slot * st, src + (size_t)c * 8, st);
    }
    uint64_t handle = ((uint64_t)g << 32) | (uint64_t)slot;
    return (int64_t)handle;
}

int64_t rt_soa_arena_remove(int64_t a_i64, int64_t handle_i64) {
    ArvelSoaArena* a = (ArvelSoaArena*)(uintptr_t)a_i64;
    uint64_t h = (uint64_t)handle_i64;
    uint32_t slot = (uint32_t)(h & 0xFFFFFFFFu);
    uint32_t g = (uint32_t)(h >> 32);
    if (slot >= a->len || (g & 1u) == 0 || a->gen[slot] != g) {
        arvel_trap_arena_stale();
    }
    // Retire exhausted slots permanently. Wrapping back to generation
    // one would make the first handle valid for an unrelated row.
    if (g == UINT32_MAX) {
        a->gen[slot] = 0;
    } else {
        a->gen[slot] = g + 1u;
        a->free_next[slot] = a->free_head;
        a->free_head = slot;
    }
    a->live_cnt--;
    return 1;
}

int64_t rt_soa_arena_get(int64_t a_i64, int64_t handle_i64, int64_t out_struct_ptr) {
    ArvelSoaArena* a = (ArvelSoaArena*)(uintptr_t)a_i64;
    uint64_t h = (uint64_t)handle_i64;
    uint32_t slot = (uint32_t)(h & 0xFFFFFFFFu);
    uint32_t g = (uint32_t)(h >> 32);
    if (slot >= a->len || (g & 1u) == 0 || a->gen[slot] != g) {
        arvel_trap_arena_stale();
    }
    uint8_t* dst = (uint8_t*)(uintptr_t)out_struct_ptr;
    for (uint32_t c = 0; c < a->ncols; c++) {
        size_t st = a->col_strides[c];
        memset(dst + (size_t)c * 8, 0, 8);
        memcpy(dst + (size_t)c * 8, a->cols[c] + (size_t)slot * st, st);
    }
    return 0;
}

int64_t rt_soa_arena_len(int64_t a_i64) {
    ArvelSoaArena* a = (ArvelSoaArena*)(uintptr_t)a_i64;
    return (int64_t)a->len;
}

int64_t rt_soa_arena_col_slice(int64_t a_i64, int64_t col_idx, int64_t out_slice_ptr) {
    ArvelSoaArena* a = (ArvelSoaArena*)(uintptr_t)a_i64;
    if ((uint64_t)col_idx >= a->ncols) {
        arvel_trap_unreachable();
    }
    int64_t* sl = (int64_t*)(uintptr_t)out_slice_ptr;
    sl[0] = (int64_t)(uintptr_t)a->cols[(uint32_t)col_idx];
    sl[1] = (int64_t)a->len;
    return 0;
}

int64_t rt_soa_arena_drop(int64_t a_i64) {
    ArvelSoaArena* a = (ArvelSoaArena*)(uintptr_t)a_i64;
    if (!a) return 0;
    for (uint32_t c = 0; c < a->ncols; c++) {
        arvel_aligned32_free(a->cols[c]);
    }
    free(a->gen);
    free(a->free_next);
    free(a);
    return 0;
}

/* V1 Runtime (Biased RC Shared[T]/Weak[T] + Colorless Structured Concurrency) */
#include "arvel_v1.c"

/* V3-BATCH-2 Minimal OS PAL & Non-Blocking Cancellable Reactor (epoll/WSAPoll) */
#include "arvel_pal.c"
#include "arvel_pal_uring.c"
