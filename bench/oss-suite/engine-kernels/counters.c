// Optional Linux user-space counters for the calling thread only.
#define _GNU_SOURCE
#include <errno.h>
#include <linux/perf_event.h>
#include <sys/ioctl.h>
#include <sys/syscall.h>
#include <unistd.h>
#include "replay.c"

static int begin_event(unsigned event, int *fd) {
    const unsigned kinds[] = {PERF_COUNT_HW_CPU_CYCLES, PERF_COUNT_HW_INSTRUCTIONS,
                              PERF_COUNT_HW_BRANCH_INSTRUCTIONS, PERF_COUNT_HW_BRANCH_MISSES,
                              PERF_COUNT_HW_CACHE_REFERENCES, PERF_COUNT_HW_CACHE_MISSES};
    if (event >= sizeof(kinds)/sizeof(*kinds)) return EINVAL;
    struct perf_event_attr attr = {
        .size = sizeof(attr), .type = PERF_TYPE_HARDWARE, .config = kinds[event],
        .disabled = 1, .exclude_kernel = 1, .exclude_hv = 1,
        .read_format = PERF_FORMAT_TOTAL_TIME_ENABLED | PERF_FORMAT_TOTAL_TIME_RUNNING
    };
    *fd = syscall(SYS_perf_event_open, &attr, 0, -1, -1, PERF_FLAG_FD_CLOEXEC);
    if (*fd < 0) return errno;
    if (ioctl(*fd, PERF_EVENT_IOC_ENABLE, 0) == 0) return 0;
    int error = errno;
    close(*fd);
    return error;
}

static int end_event(int fd, uint64_t *value) {
    int error = 0;
    struct { uint64_t total, enabled, running; } result;
    if (ioctl(fd, PERF_EVENT_IOC_DISABLE, 0) < 0) error = errno;
    else if (read(fd, &result, sizeof(result)) != sizeof(result)) error = EIO;
    else if (!result.running || result.running != result.enabled) error = EAGAIN;
    else *value = result.total;
    close(fd);
    return error;
}

int count_replay(kernel fn, const struct sample *samples, size_t count,
                 unsigned event, uint64_t *value) {
    int fd;
    int error = begin_event(event, &fd);
    if (error) return error;
    size_t checked = replay(fn, samples, count);
    error = end_event(fd, value);
    return checked == count ? error : EDOM;
}

typedef size_t (*compress_fn)(void *, size_t, const void *, size_t, int);

int count_compression(compress_fn fn, void *dst, size_t cap, const void *src,
                      size_t len, size_t *written, unsigned event, uint64_t *value) {
    int fd;
    int error = begin_event(event, &fd);
    if (error) return error;
    *written = fn(dst, cap, src, len, 3);
    return end_event(fd, value);
}
