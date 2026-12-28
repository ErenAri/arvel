// Same callable interface as sqlite_driver.c, with DuckDB's vectorized scalar API.
#include <duckdb.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef int64_t (*selector)(int64_t, int64_t);
typedef struct {
    duckdb_database db;
    duckdb_connection conn;
    duckdb_prepared_statement query;
    selector pick;
    idx_t rows, width;
    float scratch[];
} benchmark;

static void pick_token(duckdb_function_info info, duckdb_data_chunk input, duckdb_vector output) {
    benchmark *b = duckdb_scalar_function_get_extra_info(info);
    duckdb_string_t *scores = duckdb_vector_get_data(duckdb_data_chunk_get_vector(input, 0));
    int64_t *ids = duckdb_vector_get_data(output);
    idx_t count = duckdb_data_chunk_get_size(input);
    for (idx_t i = 0; i < count; ++i) {
        const void *p = duckdb_string_t_data(&scores[i]);
        size_t bytes = duckdb_string_t_length(scores[i]);
        if (!p || bytes != b->width * sizeof(float)) {
            duckdb_scalar_function_set_error(info, "invalid float32 row");
            return;
        }
        if ((uintptr_t)p % _Alignof(float)) {
            memcpy(b->scratch, p, bytes);
            p = b->scratch;
        }
        ids[i] = b->pick((intptr_t)p, b->width);
    }
}

void scores_close(benchmark *b) {
    duckdb_destroy_prepare(&b->query);
    duckdb_disconnect(&b->conn);
    duckdb_close(&b->db);
    free(b);
}

static duckdb_state register_pick(benchmark *b) {
    duckdb_scalar_function f = duckdb_create_scalar_function();
    duckdb_logical_type blob = duckdb_create_logical_type(DUCKDB_TYPE_BLOB);
    duckdb_logical_type id = duckdb_create_logical_type(DUCKDB_TYPE_BIGINT);
    duckdb_scalar_function_set_name(f, "pick");
    duckdb_scalar_function_add_parameter(f, blob);
    duckdb_scalar_function_set_return_type(f, id);
    duckdb_scalar_function_set_extra_info(f, b, NULL);
    duckdb_scalar_function_set_function(f, pick_token);
    duckdb_state rc = duckdb_register_scalar_function(b->conn, f);
    duckdb_destroy_scalar_function(&f);
    duckdb_destroy_logical_type(&blob);
    duckdb_destroy_logical_type(&id);
    return rc;
}

benchmark *scores_open(selector pick, const float *data, int rows, int width) {
    if (rows <= 0 || width <= 0) return NULL;
    benchmark *b = calloc(1, sizeof(*b) + sizeof(float) * width);
    if (!b) return NULL;
    b->pick = pick;
    b->rows = rows;
    b->width = width;
    duckdb_appender writer = NULL;
    duckdb_config config = NULL;
    // Single-threaded execution also keeps the alignment buffer private to the callback.
    if (duckdb_create_config(&config) ||
        duckdb_set_config(config, "threads", "1") ||
        duckdb_open_ext(NULL, &b->db, config, NULL) ||
        duckdb_connect(b->db, &b->conn) ||
        register_pick(b) ||
        duckdb_query(b->conn, "CREATE TABLE tokens(pos INTEGER PRIMARY KEY, logits BLOB)", NULL) ||
        duckdb_appender_create(b->conn, NULL, "tokens", &writer)) goto fail;
    for (int i = 0; i < rows; ++i) {
        if (duckdb_append_int32(writer, i) ||
            duckdb_append_blob(writer, data + (size_t)i * width, sizeof(float) * width) ||
            duckdb_appender_end_row(writer)) goto fail;
    }
    if (duckdb_appender_close(writer) ||
        duckdb_prepare(b->conn, "SELECT pick(logits) FROM tokens ORDER BY pos", &b->query)) goto fail;
    duckdb_appender_destroy(&writer);
    duckdb_destroy_config(&config);
    return b;
fail:
    duckdb_appender_destroy(&writer);
    duckdb_destroy_config(&config);
    scores_close(b);
    return NULL;
}

int scores_run(benchmark *b, int64_t *out, int reps) {
    for (int r = 0; r < reps; ++r) {
        duckdb_result result = {0};
        if (duckdb_execute_prepared(b->query, &result)) {
            duckdb_destroy_result(&result);
            return 1;
        }
        idx_t n = 0;
        duckdb_data_chunk chunk;
        while ((chunk = duckdb_fetch_chunk(result))) {
            idx_t count = duckdb_data_chunk_get_size(chunk);
            if (count > b->rows - n) {
                duckdb_destroy_data_chunk(&chunk);
                duckdb_destroy_result(&result);
                return 1;
            }
            memcpy(out + n, duckdb_vector_get_data(duckdb_data_chunk_get_vector(chunk, 0)),
                   count * sizeof(*out));
            n += count;
            duckdb_destroy_data_chunk(&chunk);
        }
        int failed = n != b->rows || duckdb_result_error(&result) != NULL;
        duckdb_destroy_result(&result);
        if (failed) return 1;
    }
    return 0;
}
