// White-box boundary fixture. Do not add a test hook to the public ABI.
#include "arvel_rt.c"
#include <assert.h>

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "capacity") == 0) {
        rt_soa_arena_new(1, INT64_C(4294967297), 0);
        return 1;
    }
    int64_t arena = rt_soa_arena_new(1, 1, 0);
    ArvelSoaArena *a = (ArvelSoaArena *)(uintptr_t)arena;
    int64_t row = 17, dst = 0;
    if (argc == 2 && strcmp(argv[1], "column") == 0) {
        int64_t slice[2];
        rt_soa_arena_col_slice(arena, INT64_C(4294967296), (intptr_t)slice);
        return 1;
    }
    if (argc == 2 && strcmp(argv[1], "growth") == 0) {
        a->cap = UINT32_MAX / 2u + 1u;
        soa_arena_grow(a);
        return 1;
    }
    int64_t first = rt_soa_arena_insert(arena, (intptr_t)&row, 1);
    assert(first == (INT64_C(1) << 32));
    // Advance this live slot to its final generation without 2^31 inserts.
    a->gen[0] = UINT32_MAX;
    int64_t last = (int64_t)((uint64_t)UINT32_MAX << 32);
    rt_soa_arena_remove(arena, last);
    assert(a->live_cnt == 0 && a->free_head == UINT32_MAX);
    int64_t second = rt_soa_arena_insert(arena, (intptr_t)&row, 1);
    assert(second != first && (uint32_t)second == 1 && a->gen[0] == 0);
    rt_soa_arena_remove(arena, second);
    row = 42;
    int64_t third = rt_soa_arena_insert(arena, (intptr_t)&row, 1);
    assert(third != second && (uint32_t)third == 1 && a->live_cnt == 1);
    rt_soa_arena_get(arena, third, (intptr_t)&dst);
    assert(dst == row);
    rt_soa_arena_drop(arena);
    return 0;
}
