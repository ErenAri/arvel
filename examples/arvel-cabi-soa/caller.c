#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include "arvel_soa_engine.h"

int main(void) {
    const int64_t n = 1024;
    const double scale = 0.5;
    double got_sum = arvel_soa_weighted_sum(n, scale);
    int64_t got_chk = arvel_soa_checksum(n);

    double exp_sum = 0.0;
    int64_t exp_chk = 0;
    for (int64_t i = 0; i < n; i++) {
        double w = (double)((i % 7) + 1);
        double v = (double)((i % 13) + 1) * scale;
        exp_sum += w * v;
        exp_chk += (i + 1);
    }

    if (fabs(got_sum - exp_sum) > 1e-6 || got_chk != exp_chk) {
        fprintf(stderr, "C_EMBED_FAIL: got_sum=%.6f exp_sum=%.6f got_chk=%lld exp_chk=%lld\n",
                got_sum, exp_sum, (long long)got_chk, (long long)exp_chk);
        return 1;
    }
    printf("V7_CABI_C_CALLER_OK: sum=%.6f checksum=%lld\n", got_sum, (long long)got_chk);
    return 0;
}
