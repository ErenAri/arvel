#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <pthread.h>
#endif

#define NTHREADS 4

static inline double eval_A(int i, int j) {
    int ij = i + j;
    return 1.0 / ((double)(ij * (ij + 1) / 2 + i + 1));
}

typedef struct {
    const double *u;
    double *v;
    int n;
    int start;
    int end;
    int transpose;
} Task;

static void *worker(void *arg) {
    Task *t = (Task *)arg;
    int n = t->n;
    const double *u = t->u;
    double *v = t->v;
    if (!t->transpose) {
        for (int i = t->start; i < t->end; i++) {
            double sum = 0.0;
            for (int j = 0; j < n; j++) sum += eval_A(i, j) * u[j];
            v[i] = sum;
        }
    } else {
        for (int i = t->start; i < t->end; i++) {
            double sum = 0.0;
            for (int j = 0; j < n; j++) sum += eval_A(j, i) * u[j];
            v[i] = sum;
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

static void run_parallel(int n, const double *u, double *v, int transpose) {
    Task tasks[NTHREADS];
    int chunk = (n + NTHREADS - 1) / NTHREADS;
#ifdef _WIN32
    HANDLE th[NTHREADS];
    for (int t = 0; t < NTHREADS; t++) {
        int s = t * chunk;
        int e = s + chunk;
        if (s > n) s = n;
        if (e > n) e = n;
        tasks[t] = (Task){ u, v, n, s, e, transpose };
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
        tasks[t] = (Task){ u, v, n, s, e, transpose };
        pthread_create(&th[t], NULL, worker, &tasks[t]);
    }
    for (int t = 0; t < NTHREADS; t++) pthread_join(th[t], NULL);
#endif
}

static void eval_AtA_times_u(int n, const double *u, double *AtAu, double *tmp) {
    run_parallel(n, u, tmp, 0);
    run_parallel(n, tmp, AtAu, 1);
}

int main(int argc, char **argv) {
    int n = 3500;
    const char *env = getenv("GLOBAL_SN_N");
    if (argc > 1) n = atoi(argv[1]);
    else if (env && *env) n = atoi(env);

    double *u = (double *)malloc((size_t)n * sizeof(double));
    double *v = (double *)malloc((size_t)n * sizeof(double));
    double *tmp = (double *)malloc((size_t)n * sizeof(double));
    for (int i = 0; i < n; i++) u[i] = 1.0;

    for (int i = 0; i < 10; i++) {
        eval_AtA_times_u(n, u, v, tmp);
        eval_AtA_times_u(n, v, u, tmp);
    }

    double vBv = 0.0, vv = 0.0;
    for (int i = 0; i < n; i++) {
        vBv += u[i] * v[i];
        vv += v[i] * v[i];
    }
    printf("%.9f\n", sqrt(vBv / vv));
    free(u);
    free(v);
    free(tmp);
    return 0;
}
