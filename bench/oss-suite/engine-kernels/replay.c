#include <stdint.h>
#include <stddef.h>

typedef int64_t (*kernel)(int64_t, int64_t, int64_t);
struct sample { int64_t x, y, n, result; };

// Check each call. The same indirect call and comparison apply to all builds.
size_t replay(kernel fn, const struct sample *samples, size_t count) {
    for (size_t i = 0; i < count; ++i) {
        const struct sample *s = samples + i;
        if (fn(s->x, s->y, s->n) != s->result) return i;
    }
    return count;
}
