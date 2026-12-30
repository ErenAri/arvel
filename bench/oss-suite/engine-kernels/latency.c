// Dependent, randomized 64-byte line walk to calibrate PMU cycles/load.
// The final index must return to the start after an integer number of laps.
#include "counters.c"
#include <stdio.h>
#include <stdlib.h>

int main(void) {
    puts("bytes,round,loads,cycles");
    const unsigned loads = 1u << 21;
    for (unsigned n = 512; n <= 1u << 20; n *= 8) {
        unsigned *order = malloc(n * sizeof *order);
        volatile unsigned *lines = aligned_alloc(64, n * 64);
        if (!order || !lines) return 1;
        srand(1401);
        for (unsigned i = 0; i < n; ++i) order[i] = i * 16;
        for (unsigned i = n - 1; i; --i) {
            unsigned j = (unsigned)rand() % (i + 1);
            unsigned tmp = order[i];
            order[i] = order[j];
            order[j] = tmp;
        }
        for (unsigned i = 0; i < n; ++i)
            lines[order[i]] = order[(i + 1) % n];
        for (int r = 0; r <= 9; ++r) {
            unsigned index = 0;
            int fd;
            uint64_t cycles;
            int error = begin_event(0, &fd);
            if (error) return error;
            for (unsigned i = 0; i < loads; ++i) index = lines[index];
            error = end_event(fd, &cycles);
            if (error || index) return error ? error : EDOM;
            if (r) printf("%u,%d,%u,%llu\n", n*64, r, loads, (unsigned long long)cycles);
        }
        free(order);
        free((void *)lines);
    }
}
