#include <stdio.h>
#include <stdlib.h>

static double *matgen(int n) {
    double *a = (double *)malloc((size_t)n * (size_t)n * sizeof(double));
    double tmp = 1.0 / (double)n / (double)n;
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < n; j++) {
            a[(size_t)i * (size_t)n + (size_t)j] = tmp * (double)(i - j) * (double)(i + j);
        }
    }
    return a;
}

static double *matmul(int n, const double *a, const double *b) {
    double *bt = (double *)malloc((size_t)n * (size_t)n * sizeof(double));
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < n; j++) {
            bt[(size_t)j * (size_t)n + (size_t)i] = b[(size_t)i * (size_t)n + (size_t)j];
        }
    }
    double *c = (double *)malloc((size_t)n * (size_t)n * sizeof(double));
    for (int i = 0; i < n; i++) {
        const double *ai = a + (size_t)i * (size_t)n;
        double *ci = c + (size_t)i * (size_t)n;
        for (int j = 0; j < n; j++) {
            const double *bj = bt + (size_t)j * (size_t)n;
            double sum = 0.0;
            for (int k = 0; k < n; k++) sum += ai[k] * bj[k];
            ci[j] = sum;
        }
    }
    free(bt);
    return c;
}

int main(int argc, char **argv) {
    int n = 1000;
    const char *env = getenv("GLOBAL_MATMUL_N");
    if (argc > 1) n = atoi(argv[1]);
    else if (env && *env) n = atoi(env);
    n = (n / 2) * 2;

    double *a = matgen(n);
    double *b = matgen(n);
    double *c = matmul(n, a, b);
    printf("%.6f\n", c[(size_t)(n / 2) * (size_t)n + (size_t)(n / 2)]);
    free(c);
    free(b);
    free(a);
    return 0;
}
