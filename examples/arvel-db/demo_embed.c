#include <stdio.h>
#include <stdlib.h>
#include "arvel_db.h"

int main(void) {
    int64_t olap_chk = arvel_db_olap_run(20000, 2);
    int64_t rag_chk = arvel_db_rag_run(4096, 16, 2);
    int64_t wal_chk = arvel_db_wal_kv_run(8, 64, 1000);
    int64_t torn_cnt = arvel_db_wal_torn_tail_test();
    int64_t cancel_ok = arvel_db_wal_cancel_stress();

    if (olap_chk <= 0 || rag_chk == 0 || wal_chk <= 0 || torn_cnt != 3 || cancel_ok != 1) {
        fprintf(stderr, "ARVEL_DB_C_DEMO_FAIL: olap=%lld rag=%lld wal=%lld torn=%lld cancel=%lld\n",
                (long long)olap_chk, (long long)rag_chk, (long long)wal_chk,
                (long long)torn_cnt, (long long)cancel_ok);
        return 1;
    }
    printf("V7_ARVEL_DB_C_DEMO_VERIFIED: OK (olap=%lld, rag=%lld, wal=%lld)\n",
           (long long)olap_chk, (long long)rag_chk, (long long)wal_chk);
    return 0;
}
