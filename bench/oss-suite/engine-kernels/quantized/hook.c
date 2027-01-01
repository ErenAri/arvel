// Process-local probe loaded before libggml-cpu. Single-thread runs only.
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <stdlib.h>

typedef void (*dot)(int, float *, size_t, const void *, size_t, const void *, size_t, int);
dot native_dot;
int64_t (*arvel_dot)(const void *, const void *, int64_t);
int enabled;
uint64_t calls;

void ggml_vec_dot_q4_0_q8_0(int n, float *s, size_t bs, const void *x, size_t bx,
                            const void *y, size_t by, int rows) {
    ++calls;
    if (!enabled) {
        native_dot(n, s, bs, x, bx, y, by, rows);
        return;
    }
    if (rows != 1 || n <= 0 || n % 32) abort();
    uint32_t bits = arvel_dot(x, y, n);
    memcpy(s, &bits, sizeof bits);
}
