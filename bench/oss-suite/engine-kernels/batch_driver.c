// Single-threaded DuckDB BLOB UDF. Positions are zero-based byte offsets,
// with -1 for missing. SQL NULL is propagated separately.
#include <duckdb.h>
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>

_Static_assert(sizeof(duckdb_string_t) == 16 &&
               offsetof(duckdb_string_t, value.inlined.inlined) == 4 &&
               offsetof(duckdb_string_t, value.pointer.ptr) == 8 &&
               __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__, "unexpected DuckDB layout");

typedef int64_t (*one_row)(int64_t, int64_t, int64_t, int64_t);
typedef int64_t (*many_rows)(int64_t, int64_t, int64_t, int64_t, int64_t);
typedef struct {
    duckdb_database db;
    duckdb_connection conn;
    duckdb_prepared_statement query;
    one_row one;
    many_rows many, direct;
    int64_t key, len, calls, chunks, borrowed;
    idx_t rows;
    int64_t descriptors[];
} scan;

static void find_bytes(duckdb_function_info info, duckdb_data_chunk chunk, duckdb_vector result) {
    scan *s = duckdb_scalar_function_get_extra_info(info);
    duckdb_vector input = duckdb_data_chunk_get_vector(chunk, 0);
    duckdb_string_t *strings = duckdb_vector_get_data(input);
    uint64_t *valid = duckdb_vector_get_validity(input);
    int64_t *out = duckdb_vector_get_data(result);
    idx_t n = duckdb_data_chunk_get_size(chunk);
    if (n > duckdb_vector_size()) {
        duckdb_scalar_function_set_error(info, "chunk exceeds descriptor capacity");
        return;
    }
    ++s->chunks;
    if (s->direct) {
        idx_t i = 0;
        if (valid) {
            while (i < n && (i % 64 == 0) && n-i >= 64 && valid[i/64] == UINT64_MAX) i += 64;
            while (i < n && duckdb_validity_row_is_valid(valid, i)) ++i;
        }
        if (!valid || i == n) {
            ++s->calls;
            ++s->borrowed;
            if (s->direct((intptr_t)strings, n, s->key, s->len, (intptr_t)out) != (int64_t)n)
                duckdb_scalar_function_set_error(info, "incomplete native batch");
            return;
        }
    }
    for (idx_t i = 0; i < n; ++i) {
        int64_t ptr = 0, len = 0;
        if (valid && !duckdb_validity_row_is_valid(valid, i)) {
            duckdb_vector_ensure_validity_writable(result);
            duckdb_validity_set_row_invalid(duckdb_vector_get_validity(result), i);
        } else {
            ptr = (intptr_t)duckdb_string_t_data(&strings[i]);
            len = duckdb_string_t_length(strings[i]);
        }
        if (s->many) {
            s->descriptors[2*i] = ptr;
            s->descriptors[2*i+1] = len;
        } else {
            out[i] = s->one(ptr, len, s->key, s->len);
            ++s->calls;
        }
    }
    if (s->many) {
        ++s->calls;
        if (s->many((intptr_t)s->descriptors, n, s->key, s->len, (intptr_t)out) != (int64_t)n)
            duckdb_scalar_function_set_error(info, "incomplete Arvel batch");
    }
}

void scan_close(scan *s) {
    duckdb_destroy_prepare(&s->query);
    duckdb_disconnect(&s->conn);
    duckdb_close(&s->db);
    free(s);
}

static duckdb_state register_scan(scan *s) {
    duckdb_scalar_function f = duckdb_create_scalar_function();
    duckdb_logical_type blob = duckdb_create_logical_type(DUCKDB_TYPE_BLOB);
    duckdb_logical_type id = duckdb_create_logical_type(DUCKDB_TYPE_BIGINT);
    duckdb_scalar_function_set_name(f, "scan_bytes");
    duckdb_scalar_function_add_parameter(f, blob);
    duckdb_scalar_function_set_return_type(f, id);
    duckdb_scalar_function_set_extra_info(f, s, NULL);
    duckdb_scalar_function_set_special_handling(f);
    duckdb_scalar_function_set_volatile(f);
    duckdb_scalar_function_set_function(f, find_bytes);
    duckdb_state rc = duckdb_register_scalar_function(s->conn, f);
    duckdb_destroy_scalar_function(&f);
    duckdb_destroy_logical_type(&blob);
    duckdb_destroy_logical_type(&id);
    return rc;
}

scan *scan_open(const void **data, const int64_t *lengths, idx_t rows) {
    scan *s = calloc(1, sizeof(scan) + 2*duckdb_vector_size()*sizeof(int64_t));
    if (!s) return NULL;
    s->rows = rows;
    duckdb_appender writer = NULL;
    duckdb_config cfg = NULL;
    if (duckdb_create_config(&cfg) || duckdb_set_config(cfg, "threads", "1") ||
        duckdb_open_ext(NULL, &s->db, cfg, NULL) || duckdb_connect(s->db, &s->conn) ||
        register_scan(s) || duckdb_query(s->conn, "CREATE TABLE files(pos BIGINT, code BLOB)", NULL) ||
        duckdb_appender_create(s->conn, NULL, "files", &writer)) goto fail;
    for (idx_t i = 0; i < rows; ++i) {
        if (duckdb_append_int64(writer, i) ||
            (data[i] ? duckdb_append_blob(writer, data[i], lengths[i]) : duckdb_append_null(writer)) ||
            duckdb_appender_end_row(writer)) goto fail;
    }
    if (duckdb_appender_close(writer) ||
        duckdb_prepare(s->conn, "SELECT scan_bytes(code) FROM files ORDER BY pos", &s->query)) goto fail;
    duckdb_appender_destroy(&writer);
    duckdb_destroy_config(&cfg);
    return s;
fail:
    duckdb_appender_destroy(&writer);
    duckdb_destroy_config(&cfg);
    scan_close(s);
    return NULL;
}

int scan_run(scan *s, one_row one, many_rows many, many_rows direct, const void *key, int64_t len,
             int64_t *out, int64_t *stats) {
    if ((!one == !many) || len < 0 || (!key && len)) return 1;
    s->one = one;
    s->many = many;
    s->direct = direct;
    s->key = (intptr_t)key;
    s->len = len;
    s->calls = s->chunks = s->borrowed = 0;
    duckdb_result result = {0};
    int failed = duckdb_execute_prepared(s->query, &result) != DuckDBSuccess;
    idx_t seen = 0;
    duckdb_data_chunk chunk;
    while (!failed && (chunk = duckdb_fetch_chunk(result))) {
        idx_t n = duckdb_data_chunk_get_size(chunk);
        duckdb_vector v = duckdb_data_chunk_get_vector(chunk, 0);
        uint64_t *valid = duckdb_vector_get_validity(v);
        int64_t *values = duckdb_vector_get_data(v);
        if (n > s->rows - seen) failed = 1;
        for (idx_t i = 0; !failed && i < n; ++i)
            out[seen++] = valid && !duckdb_validity_row_is_valid(valid, i) ? -2 : values[i];
        duckdb_destroy_data_chunk(&chunk);
    }
    failed |= seen != s->rows || duckdb_result_error(&result) != NULL;
    duckdb_destroy_result(&result);
    stats[0] = s->calls;
    stats[1] = s->chunks;
    stats[2] = s->borrowed;
    s->direct = NULL;
    s->one = NULL;
    s->many = NULL;
    s->key = 0;
    return failed;
}
