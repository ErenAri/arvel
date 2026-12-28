#define _POSIX_C_SOURCE 200809L
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <zlib.h>
#include "adler.h"

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "line %d failed: %s\n", __LINE__, #x); exit(1); } } while (0)

extern uLong __real_adler32(uLong, const Bytef *, uInt);
static int use_arvel;
static unsigned long calls;

static uLong candidate(uLong seed, const Bytef *p, uInt n) {
    return arvel_adler32((uint32_t)seed, (intptr_t)p, n);
}

// GNU ld redirects references in the real zlib archive through this switch.
uLong __wrap_adler32(uLong seed, const Bytef *p, uInt n) {
    ++calls;
    return use_arvel ? candidate(seed, p, n) : __real_adler32(seed, p, n);
}

static void boundaries(void) {
    static Byte buf[131072 + 32];
    const unsigned sizes[] = {5551, 5552, 5553, 65535, 65536, 65537, 131072};
    CHECK(candidate(0, NULL, 0) == 1);
    for (unsigned pattern = 0; pattern < 3; ++pattern) {
        for (unsigned i = 0; i < sizeof buf; ++i)
            buf[i] = pattern == 0 ? 0 : pattern == 1 ? 255 : (Byte)(i * 37 + i / 11);
        for (unsigned off = 0; off < 32; ++off) {
            const Byte *p = buf + off;
            uLong seed = __real_adler32(1, buf, off);
            for (unsigned n = 0; n <= 128; ++n)
                CHECK(candidate(seed, p, n) == __real_adler32(seed, p, n));
            for (unsigned j = 0; j < sizeof sizes / sizeof *sizes; ++j) {
                unsigned n = sizes[j];
                CHECK(candidate(candidate(seed, p, 17), p + 17, n - 17)
                      == __real_adler32(seed, p, n));
                CHECK(candidate(seed, p, n) == __real_adler32(seed, p, n));
            }
        }
    }
}

enum operation { SUM, COMPRESS, DECOMPRESS };
static Byte *input, *packed, *scratch;
static uLong size, bound, packed_size;
static volatile uLong sink;

static void run(enum operation op) {
    uLong n = bound;
    if (op == SUM) {
        sink = __wrap_adler32(1, input, size);
    } else if (op == COMPRESS) {
        CHECK(compress2(scratch, &n, input, size, 6) == Z_OK && n == packed_size);
    } else {
        CHECK(uncompress(scratch, &n, packed, packed_size) == Z_OK && n == size);
    }
}

static double now(void) {
    struct timespec t;
    CHECK(clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    return t.tv_sec + t.tv_nsec * 1e-9;
}

static int compare(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static void measure(enum operation op, const char *label) {
    enum { SAMPLES = 9 };
    double times[2][SAMPLES];
    unsigned reps = 1 + (op == SUM ? 16777216 : 524288) / size;
    if (reps > 10000) reps = 10000;
    for (int i = 0; i < SAMPLES; ++i) {
        for (int j = 0; j < 2; ++j) {
            use_arvel = (i + j) % 2;
            double start = now();
            for (unsigned r = 0; r < reps; ++r) run(op);
            times[use_arvel][i] = (now() - start) / reps;
        }
    }
    for (int k = 0; k < 2; ++k) qsort(times[k], SAMPLES, sizeof(double), compare);
    double base = times[0][SAMPLES/2], test = times[1][SAMPLES/2];
    printf("%-12s %10.2f %10.2f %7.3fx\n", label, base*1e6, test*1e6, base/test);
}

int main(int argc, char **argv) {
    CHECK(argc == 2);
    boundaries();
    FILE *f = fopen(argv[1], "rb");
    CHECK(f && fseek(f, 0, SEEK_END) == 0);
    long bytes = ftell(f);
    CHECK(bytes > 0 && bytes <= 64 * 1024 * 1024);
    rewind(f);
    size = bytes;
    bound = compressBound(size);
    input = malloc(size);
    packed = malloc(bound);
    scratch = malloc(bound);
    CHECK(input && packed && scratch && fread(input, 1, size, f) == size);
    fclose(f);
    packed_size = bound;
    CHECK(compress2(packed, &packed_size, input, size, 6) == Z_OK);
    for (use_arvel = 0; use_arvel <= 1; ++use_arvel) {
        calls = 0;
        run(COMPRESS);
        CHECK(calls && memcmp(scratch, packed, packed_size) == 0);
        calls = 0;
        run(DECOMPRESS);
        CHECK(calls && memcmp(scratch, input, size) == 0);
        packed[packed_size-1] ^= 1;
        uLong n = bound;
        CHECK(uncompress(scratch, &n, packed, packed_size) == Z_DATA_ERROR);
        packed[packed_size-1] ^= 1;
    }
    printf("PASS zlib %s, %lu bytes -> %lu bytes\n", zlibVersion(), size, packed_size);
    puts("Median us       original      Arvel  speedup");
    measure(SUM, "adler32");
    measure(COMPRESS, "compress2");
    measure(DECOMPRESS, "uncompress");
    free(input);
    free(packed);
    free(scratch);
    return 0;
}
