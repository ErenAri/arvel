// One private in-memory database and prepared query per language.
#include <stdint.h>
#include <sqlite3.h>
#include <stdlib.h>
#include <string.h>

typedef int64_t (*selector)(int64_t, int64_t);
typedef struct {
    sqlite3 *db;
    sqlite3_stmt *query;
    selector pick;
    int rows;
    int width;
    float scratch[];
} benchmark;

static void pick_token(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argc;
    benchmark *bench = sqlite3_user_data(ctx);
    const void *blob = sqlite3_value_blob(argv[0]);
    int bytes = sqlite3_value_bytes(argv[0]);
    if (!blob || (size_t)bytes != sizeof(float) * bench->width) {
        sqlite3_result_error(ctx, "invalid float32 row", -1);
        return;
    }
    if ((uintptr_t)blob % _Alignof(float)) {
        memcpy(bench->scratch, blob, bytes);
        blob = bench->scratch;
    }
    sqlite3_result_int64(ctx, bench->pick((intptr_t)blob, bench->width));
}

void scores_close(benchmark *bench) {
    sqlite3_finalize(bench->query);
    sqlite3_close(bench->db);
    free(bench);
}

benchmark *scores_open(selector pick, const float *data, int rows, int width) {
    if (rows <= 0 || width <= 0) return NULL;
    benchmark *bench = calloc(1, sizeof(*bench) + sizeof(float) * width);
    sqlite3_stmt *insert = NULL;
    if (!bench) return NULL;
    bench->rows = rows;
    bench->width = width;
    bench->pick = pick;
    if (sqlite3_open(":memory:", &bench->db) != SQLITE_OK ||
        sqlite3_create_function(bench->db, "pick", 1, SQLITE_UTF8 | SQLITE_DETERMINISTIC,
                                bench, pick_token, NULL, NULL) != SQLITE_OK ||
        sqlite3_exec(bench->db, "CREATE TABLE tokens(pos INTEGER PRIMARY KEY, logits BLOB)",
                     NULL, NULL, NULL) != SQLITE_OK ||
        sqlite3_prepare_v2(bench->db, "INSERT INTO tokens VALUES(?,?)",
                           -1, &insert, NULL) != SQLITE_OK) goto fail;
    for (int i = 0; i < rows; ++i) {
        if (sqlite3_bind_int(insert, 1, i) != SQLITE_OK ||
            sqlite3_bind_blob64(insert, 2, data + (size_t)i * width,
                                sizeof(float) * width, SQLITE_TRANSIENT) != SQLITE_OK ||
            sqlite3_step(insert) != SQLITE_DONE ||
            sqlite3_reset(insert) != SQLITE_OK) goto fail;
    }
    if (sqlite3_prepare_v2(bench->db, "SELECT pick(logits) FROM tokens ORDER BY pos",
                           -1, &bench->query, NULL) != SQLITE_OK) goto fail;
    sqlite3_finalize(insert);
    return bench;

fail:
    sqlite3_finalize(insert);
    scores_close(bench);
    return NULL;
}

int scores_run(benchmark *bench, int64_t *out, int reps) {
    for (int k = 0; k < reps; ++k) {
        for (int i = 0; i < bench->rows; ++i) {
            int rc = sqlite3_step(bench->query);
            if (rc != SQLITE_ROW) return rc;
            out[i] = sqlite3_column_int64(bench->query, 0);
        }
        if (sqlite3_step(bench->query) != SQLITE_DONE ||
            sqlite3_reset(bench->query) != SQLITE_OK) return SQLITE_ERROR;
    }
    return SQLITE_OK;
}
