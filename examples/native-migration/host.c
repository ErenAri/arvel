#include "legacy.h"
#ifdef USE_ARVEL
#include <generated.h>
#endif
#include <stdio.h>

int main(void) {
    const int64_t inputs[] = {INT64_MIN, -11, -10, -1, 0, 9, 10, 11, INT64_MAX};
    for (unsigned i = 0; i < sizeof inputs / sizeof *inputs; ++i) {
        int64_t v = inputs[i];
        int64_t expected = v < -10 ? -10 : (v > 10 ? 10 : v);
        if (limit_value(v, -10, 10) != expected) return 1;
    }
    puts("C host passed");
    return 0;
}
