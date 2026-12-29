/*
 * ARVEL V0 Minimal Native Runtime (C11)
 *
 * Strictly scoped to V0 (RL-5):
 *   1. Built-in 64-bit generational Arena[T] & Handle[T] + PinnedHandle[T] (Spec 02 Section 2.2)
 *   2. Deterministic trap handlers (INV-10, Spec 04 Section 1)
 *   3. Minimal stdout printing helpers for native verification & benchmarks
 *
 * Explicitly EXCLUDED from V0 (deferred to V1):
 *   - Shared[T] Biased Reference Counting (BRC) runtime
 *   - task.scope / CancelToken / cooperative-budget concurrency runtime
 */

#ifndef ARVEL_RT_H
#define ARVEL_RT_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 64-bit Handle[T] bit layout (Spec 02 Section 2.2):
 *   bits  0..31 : index (u32)
 *   bits 32..55 : generation (24-bit; bit 0 = 1 means LIVE, 0 means FREE)
 *   bits 56..63 : tag (8-bit arena/type tag)
 */
typedef uint64_t ArvelHandle;
typedef uint32_t ArvelPinnedHandle;

#define ARVEL_HANDLE_INVALID  ((ArvelHandle)0ULL)
#define ARVEL_PINNED_INVALID  ((ArvelPinnedHandle)0xFFFFFFFFU)
#define ARVEL_GEN_MASK        ((uint32_t)0x00FFFFFFU)
#define ARVEL_GEN_LIVE_BIT    ((uint32_t)0x00000001U)
#define ARVEL_GEN_MAX_LIVE    ((uint32_t)0x00FFFFFFU)
#define ARVEL_FREE_NONE       ((uint32_t)0xFFFFFFFFU)

/* Deterministic trap exit codes (Spec 04 / M3+M4 Verification) */
#define ARVEL_EXIT_TRAP_OVERFLOW    101
#define ARVEL_EXIT_TRAP_DIV_ZERO    102
#define ARVEL_EXIT_TRAP_ARENA_STALE 103
#define ARVEL_EXIT_TRAP_UNREACHABLE 104

/* SoA Generational Arena[T] */
typedef struct ArvelArena {
    uint8_t*  values;     /* Contiguous element storage: cap * elem_size */
    uint32_t* meta;       /* Parallel metadata: [tag:8 | gen:24] per slot */
    uint32_t* free_next;  /* Intrusive free-list next index per slot */
    uint32_t  len;        /* High-water allocated slot count */
    uint32_t  cap;        /* Allocated capacity in slots */
    uint32_t  elem_size;  /* Element byte size (>= 1) */
    uint32_t  free_head;  /* Head of intrusive free list (ARVEL_FREE_NONE if empty) */
    uint32_t  live_count; /* Number of currently live elements */
    uint8_t   tag;        /* 8-bit arena tag */
    uint8_t   _pad[3];
} ArvelArena;

/* Deterministic Trap Handlers (noreturn) */
void arvel_trap_overflow(void);
void arvel_trap_div_zero(void);
void arvel_trap_arena_stale(void);
void arvel_trap_unreachable(void);

/* Generational Arena API */
/* Single owner. Exclude writers and drop until all concurrent readers finish.
 * Slot pointers expire on removal, growth or drop. insert copies elem_size
 * readable bytes (including from a live slot in the same arena) before
 * returning. NULL requests zero fill. No ownership of the source is taken.
 * try_get2 needs distinct writable output cells outside the arena. */
ArvelArena* arvel_arena_new(uint32_t elem_size, uint32_t initial_cap, uint8_t tag);
void        arvel_arena_drop(ArvelArena* arena);
ArvelHandle arvel_arena_insert(ArvelArena* arena, const void* elem_ptr);
bool        arvel_arena_remove(ArvelArena* arena, ArvelHandle h, void* out_elem);
bool        arvel_arena_contains(const ArvelArena* arena, ArvelHandle h);

/* Checked indexing: traps with ARVEL_EXIT_TRAP_ARENA_STALE on stale/OOB handle */
void*       arvel_arena_get_checked(ArvelArena* arena, ArvelHandle h);

/* Fallible single/dual accessors backing with_ref / with_mut / with2_mut */
void*       arvel_arena_try_get(ArvelArena* arena, ArvelHandle h);
bool        arvel_arena_try_get2(ArvelArena* arena, ArvelHandle h1, ArvelHandle h2,
                                 void** out1, void** out2);

/* A pin is an index valid only in its original frozen arena. Reads check bounds
 * and liveness, but cannot distinguish a recycled slot or a different arena. */
ArvelPinnedHandle arvel_arena_pin(const ArvelArena* arena, ArvelHandle h);
const void*       arvel_arena_get_pinned(const ArvelArena* arena, ArvelPinnedHandle ph);

/* Convenience typed 64-bit / multi-word Arena slot helpers for source-compiled code */
ArvelHandle arvel_arena_insert_words(ArvelArena* arena, int64_t w0, int64_t w1, int64_t w2, int64_t w3);
int64_t     arvel_arena_get_word(ArvelArena* arena, ArvelHandle h, uint32_t word_idx);
void        arvel_arena_set_word(ArvelArena* arena, ArvelHandle h, uint32_t word_idx, int64_t val);
int64_t     arvel_arena_get_pinned_word(const ArvelArena* arena, ArvelPinnedHandle ph, uint32_t word_idx);
bool        arvel_arena_swap_words_2(ArvelArena* arena, ArvelHandle h1, ArvelHandle h2,
                                     uint32_t w1_idx, int64_t new_w1,
                                     uint32_t w2_idx, int64_t new_w2);

/* Minimal bounds-checked dynamic i64/u8 buffer backing V0 real-world programs */
typedef struct ArvelBuf {
    int64_t* data;
    uint64_t len;
    uint64_t cap;
} ArvelBuf;

ArvelBuf* arvel_buf_new(uint64_t initial_cap);
ArvelBuf* arvel_buf_zeros(uint64_t count);
void      arvel_buf_drop(ArvelBuf* buf);
uint64_t  arvel_buf_len(const ArvelBuf* buf);
void      arvel_buf_push(ArvelBuf* buf, int64_t val);
int64_t   arvel_buf_pop(ArvelBuf* buf);
int64_t   arvel_buf_get(const ArvelBuf* buf, uint64_t idx);
void      arvel_buf_set(ArvelBuf* buf, uint64_t idx, int64_t val);

/* Minimal I/O & IEEE-754 bit-inspection helpers for native verification & benchmarks */
void     arvel_print_i64(int64_t v);
void     arvel_print_u64_hex(uint64_t v);
void     arvel_print_f64(double v);
int64_t  arvel_f64_to_bits(double v);
double   arvel_bits_to_f64(int64_t bits);

#ifdef __cplusplus
}
#endif

#endif /* ARVEL_RT_H */
