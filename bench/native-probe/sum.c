#include <stdint.h>
#include <string.h>
#ifdef __cplusplus
extern "C"
#endif
int64_t sum_i32(const unsigned char *p, int64_t n) {
    int64_t s = 0;
    for (int64_t i = 0; i < n; ++i) {
        int32_t x;
        memcpy(&x, p + 4*i, sizeof x);
        s += x;
    }
    return s;
}
