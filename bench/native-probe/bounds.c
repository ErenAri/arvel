// The final i32 ends immediately before the protected page. Test the
// complete vector body, every tail and a zero-length range.
#include <assert.h>
#include <stdint.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

extern int64_t sum_i32(const unsigned char *, int64_t);
int main(void) {
    long size = sysconf(_SC_PAGESIZE);
    assert(size >= 4096);
    unsigned char *p = mmap(NULL, size * 2, PROT_READ | PROT_WRITE,
                            MAP_ANONYMOUS | MAP_PRIVATE, -1, 0);
    assert(p != MAP_FAILED && mprotect(p + size, size, PROT_NONE) == 0);
    for (int kind = 0; kind < 3; ++kind) {
        int64_t expected = 0;
        for (int n = 0; n <= 1024; ++n) {
            unsigned char *start = p + size - 4*n;
            if (n) {
                int32_t x = kind == 0 ? INT32_MIN : kind == 1 ? INT32_MAX : n%2 ? -n : 2*n;
                memcpy(start, &x, 4);
                expected += x;
            }
            assert(sum_i32(start, n) == expected);
        }
    }
    return munmap(p, size * 2);
}
