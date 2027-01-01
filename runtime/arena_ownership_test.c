#include "arvel_rt.h"
#include <assert.h>
#include <pthread.h>
#include <string.h>

struct reader {
    const ArvelArena *arena;
    ArvelPinnedHandle pin;
};

static void *read_slot(void *input) {
    const struct reader *r = input;
    for (int i = 0; i < 10000; ++i) {
        assert(arvel_arena_get_pinned_word(r->arena, r->pin, 0) == 42);
    }
    return NULL;
}

int main(void) {
    ArvelArena *arena = arvel_arena_new(9, 1, 3);
    ArvelHandle old = arvel_arena_insert_words(arena, 42, 7, 0, 0);
    ArvelHandle current = old;
    while (arena->len < 1025) {
        /* Use a live interior pointer as the source across seven growths. */
        current = arvel_arena_insert(arena, arvel_arena_get_checked(arena, current));
    }
    void *first = NULL, *last = NULL;
    assert(!arvel_arena_try_get2(arena, old, current, &first, &first));
    assert(!arvel_arena_try_get2(arena, old, current, NULL, &last));
    assert(arvel_arena_try_get2(arena, old, current, &first, &last));
    assert(first != last && memcmp(first, last, 9) == 0);
    struct reader shared = { arena, arvel_arena_pin(arena, current) };
    pthread_t threads[4];
    for (int i = 0; i < 4; ++i) assert(pthread_create(&threads[i], NULL, read_slot, &shared) == 0);
    for (int i = 0; i < 4; ++i) assert(pthread_join(threads[i], NULL) == 0);
    assert(arvel_arena_remove(arena, current, last));
    ArvelHandle next = arvel_arena_insert_words(arena, 99, 0, 0, 0);
    assert((uint32_t)next == (uint32_t)current && next != current);
    assert(!arvel_arena_contains(arena, current));
    assert(arvel_arena_get_word(arena, next, 0) == 99);
    arvel_arena_drop(arena);
    return 0;
}
