#include <stdint.h>
typedef int64_t (*scan)(int64_t, int64_t);

// Use the same indirect call per row, even for the C implementation.
void batch(scan fn, const float *p, int64_t rows, int64_t width, int64_t *out, int reps) {
    for (int k = 0; k < reps; ++k)
        for (int64_t j = 0; j < rows; ++j)
            out[j] = fn((intptr_t)(p + j * width), width);
}
