// ELF interposition in a single-threaded llama.cpp decode process.
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>

void (*native_panel)(int, float *, size_t, const void *, const void *, int, int);
int64_t (*arvel_panel)(const void *, const void *, int64_t, float *, int64_t);
uint64_t panel_calls;
int use_panel;

void ggml_gemv_q4_0_8x8_q8_0(int n, float *out, size_t stride, const void *x,
                             const void *y, int rows, int cols) {
    ++panel_calls;
    if (!use_panel) {
        native_panel(n, out, stride, x, y, rows, cols);
        return;
    }
    if (rows != 1 || cols <= 0 || arvel_panel(x, y, n, out, cols) != cols)
        abort();
}
