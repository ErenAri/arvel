// Share the engine harness's per-thread, user-only perf_event implementation.
#include "../oss-suite/engine-kernels/counters.c"
typedef int64_t (*sum_fn)(const void *, int64_t);
int count_sum(sum_fn fn, const void *p, int64_t n, int64_t expected,
              unsigned event, uint64_t *value) {
    int fd;
    int error = begin_event(event, &fd);
    if (error) return error;
    int64_t result = fn(p, n);
    error = end_event(fd, value);
    return result == expected ? error : EDOM;
}
