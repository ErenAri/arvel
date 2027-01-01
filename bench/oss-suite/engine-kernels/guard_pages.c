// Linux boundary check. The first byte after each input is inaccessible.
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

extern int64_t engine_prefix(int64_t, int64_t, int64_t);
extern int64_t engine_dot(int64_t, int64_t, int64_t);

static unsigned char *guarded(size_t page) {
    unsigned char *p = mmap(NULL, page * 2, PROT_READ | PROT_WRITE,
                            MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    assert(p != MAP_FAILED);
    int rc = mprotect(p + page, page, PROT_NONE);
    assert(rc == 0);
    return p + page;
}

int main(void) {
    long page = sysconf(_SC_PAGESIZE);
    assert(page >= 4096);
    unsigned char *a = guarded(page), *b = guarded(page);
    unsigned cases = 0;
    for (int n = 0; n <= 1024; ++n) {
        unsigned char *x = a - n, *y = b - n;
        for (int i = 0; i < n; ++i) x[i] = y[i] = i * 17;
        for (int i = 0; i <= n; ++i) {
            if (i < n) y[i] ^= 1;
            assert(engine_prefix((intptr_t)x, (intptr_t)y, n) == i);
            if (i < n) y[i] ^= 1;
            ++cases;
        }
    }
    for (int n = 0; n <= 1024; ++n) {
        float *x = (float *)a - n, *y = (float *)b - n;
        for (int i = 0; i < n; ++i) x[i] = y[i] = 1;
        float sum = n;
        uint32_t bits;
        memcpy(&bits, &sum, sizeof(bits));
        assert(engine_dot((intptr_t)x, (intptr_t)y, n) == bits);
    }
    munmap(a - page, 2 * page);
    munmap(b - page, 2 * page);
    printf("Guarded comparisons %u, dot lengths 1025\n", cases);
}
