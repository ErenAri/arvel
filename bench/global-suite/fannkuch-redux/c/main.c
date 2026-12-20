#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv) {
    int n = 11;
    const char *env = getenv("GLOBAL_FK_N");
    if (argc > 1) n = atoi(argv[1]);
    else if (env && *env) n = atoi(env);

    int perm[32], perm1[32], count[32];
    for (int i = 0; i < n; i++) perm1[i] = i;

    int r = n;
    int max_flips = 0;
    int checksum = 0;
    int perm_count = 0;

    for (;;) {
        while (r != 1) {
            count[r - 1] = r;
            r--;
        }
        for (int i = 0; i < n; i++) perm[i] = perm1[i];

        int flips = 0;
        int k;
        while ((k = perm[0]) != 0) {
            int k2 = (k + 1) >> 1;
            for (int i = 0; i < k2; i++) {
                int tmp = perm[i];
                perm[i] = perm[k - i];
                perm[k - i] = tmp;
            }
            flips++;
        }
        if (flips > max_flips) max_flips = flips;
        checksum += (perm_count & 1) == 0 ? flips : -flips;

        for (;;) {
            if (r == n) {
                printf("%d\nPfannkuchen(%d) = %d\n", checksum, n, max_flips);
                return 0;
            }
            int perm0 = perm1[0];
            int i = 0;
            while (i < r) {
                int j = i + 1;
                perm1[i] = perm1[j];
                i = j;
            }
            perm1[r] = perm0;
            count[r]--;
            if (count[r] > 0) break;
            r++;
        }
        perm_count++;
    }
}
