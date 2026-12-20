#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <fcntl.h>
#include <io.h>
#else
#include <pthread.h>
#endif

#define NTHREADS 4

typedef struct {
    uint8_t *buf;
    int n;
    int row_bytes;
    int start_y;
    int end_y;
} Task;

static void *worker(void *arg) {
    Task *t = (Task *)arg;
    int n = t->n;
    int row_bytes = t->row_bytes;
    double inv_n = 2.0 / (double)n;
    for (int y = t->start_y; y < t->end_y; y++) {
        uint8_t *row = t->buf + (size_t)y * (size_t)row_bytes;
        double ci = (double)y * inv_n - 1.0;
        int bit_num = 0;
        uint8_t byte_acc = 0;
        int out_idx = 0;
        for (int x = 0; x < n; x++) {
            double cr = (double)x * inv_n - 1.5;
            double zr = 0.0, zi = 0.0, tr = 0.0, ti = 0.0;
            for (int i = 0; i < 50 && (tr + ti <= 4.0); i++) {
                zi = 2.0 * zr * zi + ci;
                zr = tr - ti + cr;
                tr = zr * zr;
                ti = zi * zi;
            }
            byte_acc = (uint8_t)((byte_acc << 1) | ((tr + ti <= 4.0) ? 1 : 0));
            bit_num++;
            if (bit_num == 8) {
                row[out_idx++] = byte_acc;
                byte_acc = 0;
                bit_num = 0;
            } else if (x == n - 1) {
                byte_acc = (uint8_t)(byte_acc << (8 - (n & 7)));
                row[out_idx++] = byte_acc;
                byte_acc = 0;
                bit_num = 0;
            }
        }
    }
    return NULL;
}

#ifdef _WIN32
static DWORD WINAPI worker_win(LPVOID arg) {
    worker(arg);
    return 0;
}
#endif

int main(int argc, char **argv) {
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    int n = 4000;
    const char *env = getenv("GLOBAL_MANDEL_N");
    if (argc > 1) n = atoi(argv[1]);
    else if (env && *env) n = atoi(env);

    int row_bytes = (n + 7) / 8;
    size_t total = (size_t)n * (size_t)row_bytes;
    uint8_t *buf = (uint8_t *)malloc(total);

    Task tasks[NTHREADS];
    int chunk = (n + NTHREADS - 1) / NTHREADS;
#ifdef _WIN32
    HANDLE th[NTHREADS];
    for (int t = 0; t < NTHREADS; t++) {
        int s = t * chunk;
        int e = s + chunk;
        if (s > n) s = n;
        if (e > n) e = n;
        tasks[t] = (Task){ buf, n, row_bytes, s, e };
        th[t] = CreateThread(NULL, 0, worker_win, &tasks[t], 0, NULL);
    }
    WaitForMultipleObjects(NTHREADS, th, TRUE, INFINITE);
    for (int t = 0; t < NTHREADS; t++) CloseHandle(th[t]);
#else
    pthread_t th[NTHREADS];
    for (int t = 0; t < NTHREADS; t++) {
        int s = t * chunk;
        int e = s + chunk;
        if (s > n) s = n;
        if (e > n) e = n;
        tasks[t] = (Task){ buf, n, row_bytes, s, e };
        pthread_create(&th[t], NULL, worker, &tasks[t]);
    }
    for (int t = 0; t < NTHREADS; t++) pthread_join(th[t], NULL);
#endif

    printf("P4\n%d %d\n", n, n);
    fwrite(buf, 1, total, stdout);
    free(buf);
    return 0;
}
