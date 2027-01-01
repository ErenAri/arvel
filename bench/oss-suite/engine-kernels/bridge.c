// Process-local ELF symbol overrides for the pinned Linux benchmark builds.
// The harness selects a library before each single-threaded query/evaluation.
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef int64_t (*ternary)(int64_t, int64_t, int64_t);
typedef int64_t (*search)(int64_t, int64_t, int64_t, int64_t);
typedef size_t (*duck_search)(const unsigned char *, size_t, const unsigned char *, size_t);
typedef void (*ggml_dot)(int, float *, size_t, const void *, size_t, const void *, size_t, int);

static ternary dot, prefix;
static search find;
static duck_search original_find;
static ggml_dot original_dot;
static uint64_t calls, skipped;

void select_kernels(ternary d, ternary p, search f, ggml_dot gd, duck_search ds) {
    dot = d;
    prefix = p;
    find = f;
    original_dot = gd;
    original_find = ds;
    calls = skipped = 0;
}
uint64_t kernel_calls(void) { return calls; }
uint64_t kernel_skips(void) { return skipped; }

void ggml_vec_dot_f32(int n, float *out, size_t bs, const void *x, size_t bx,
                      const void *y, size_t by, int rows) {
    if (!dot || rows != 1 || n <= 0 || n % 4) {
        ++skipped;
        if (!original_dot) abort();
        original_dot(n, out, bs, x, bx, y, by, rows);
        return;
    }
    ++calls;
    uint32_t bits = dot((intptr_t)x, (intptr_t)y, n);
    memcpy(out, &bits, sizeof bits);
}

size_t _ZN6duckdb12FindStrInStrEPKhmS1_m(const unsigned char *src, size_t n,
                                         const unsigned char *key, size_t k) {
    if (!find) {
        if (!original_find) abort();
        return original_find(src, n, key, k);
    }
    ++calls;
    return find((intptr_t)src, n, (intptr_t)key, k);
}

size_t bench_long_match(const unsigned char *x, const unsigned char *y, size_t n) {
    ++calls;
    return prefix((intptr_t)x, (intptr_t)y, n);
}
