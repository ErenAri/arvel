/*
 * Spec-compliant LZ4 Block Format compressor & decompressor (lz4/lz4 block spec).
 * Modes via env OSS_LZ4_MODE: bench (default), compress, decompress.
 */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
static double now_sec(void) {
    static LARGE_INTEGER freq;
    if (!freq.QuadPart) QueryPerformanceFrequency(&freq);
    LARGE_INTEGER t;
    QueryPerformanceCounter(&t);
    return (double)t.QuadPart / (double)freq.QuadPart;
}
#else
#include <time.h>
static double now_sec(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}
#endif

static inline uint32_t rd32(const uint8_t *p) {
    uint32_t v;
    memcpy(&v, p, 4);
    return v;
}

static size_t lz4_compress_block(const uint8_t *src, size_t src_len, uint8_t *dst, size_t dst_cap) {
    int32_t htab[4096];
    for (int i = 0; i < 4096; i++) htab[i] = -1;

    size_t ip = 0, anchor = 0, op = 0;
    size_t mflimit = src_len >= 12 ? src_len - 12 : 0;
    size_t matchlimit = src_len >= 5 ? src_len - 5 : 0;

    while (ip < mflimit) {
        uint32_t v = rd32(src + ip);
        uint32_t h = (v * 2654435761U) >> 20;
        int32_t ref = htab[h];
        htab[h] = (int32_t)ip;

        if (ref >= 0 && ip - (size_t)ref <= 65535 && rd32(src + ref) == v) {
            size_t lit_len = ip - anchor;
            size_t match_len = 4;
            while (ip + match_len < matchlimit && src[(size_t)ref + match_len] == src[ip + match_len]) {
                match_len++;
            }
            size_t ml_code = match_len - 4;
            uint8_t tok = (uint8_t)(((lit_len < 15 ? lit_len : 15) << 4) | (ml_code < 15 ? ml_code : 15));
            if (op + 1 + lit_len + (lit_len / 255) + 4 + (ml_code / 255) > dst_cap) return 0;
            dst[op++] = tok;
            if (lit_len >= 15) {
                size_t rem = lit_len - 15;
                while (rem >= 255) { dst[op++] = 255; rem -= 255; }
                dst[op++] = (uint8_t)rem;
            }
            if (lit_len > 0) {
                memcpy(dst + op, src + anchor, lit_len);
                op += lit_len;
            }
            uint16_t off = (uint16_t)(ip - (size_t)ref);
            dst[op++] = (uint8_t)(off & 0xFF);
            dst[op++] = (uint8_t)(off >> 8);
            if (ml_code >= 15) {
                size_t rem = ml_code - 15;
                while (rem >= 255) { dst[op++] = 255; rem -= 255; }
                dst[op++] = (uint8_t)rem;
            }
            ip += match_len;
            anchor = ip;
        } else {
            ip++;
        }
    }

    size_t last_lit = src_len - anchor;
    if (op + 1 + last_lit + (last_lit / 255) + 1 > dst_cap) return 0;
    dst[op++] = (uint8_t)((last_lit < 15 ? last_lit : 15) << 4);
    if (last_lit >= 15) {
        size_t rem = last_lit - 15;
        while (rem >= 255) { dst[op++] = 255; rem -= 255; }
        dst[op++] = (uint8_t)rem;
    }
    if (last_lit > 0) {
        memcpy(dst + op, src + anchor, last_lit);
        op += last_lit;
    }
    return op;
}

static int64_t lz4_decompress_block(const uint8_t *src, size_t src_len, uint8_t *dst, size_t dst_cap) {
    size_t ip = 0, op = 0;
    while (ip < src_len) {
        uint8_t tok = src[ip++];
        size_t lit_len = (size_t)(tok >> 4);
        if (lit_len == 15) {
            while (1) {
                if (ip >= src_len) return -1;
                uint8_t s = src[ip++];
                lit_len += s;
                if (s != 255) break;
            }
        }
        if (ip + lit_len > src_len || op + lit_len > dst_cap) return -1;
        if (lit_len > 0) {
            memcpy(dst + op, src + ip, lit_len);
            ip += lit_len;
            op += lit_len;
        }
        if (ip >= src_len) break;
        if (ip + 2 > src_len) return -1;
        size_t off = (size_t)src[ip] | ((size_t)src[ip + 1] << 8);
        ip += 2;
        if (off == 0 || off > op) return -1;
        size_t match_len = (size_t)(tok & 0x0F) + 4;
        if ((tok & 0x0F) == 15) {
            while (1) {
                if (ip >= src_len) return -1;
                uint8_t s = src[ip++];
                match_len += s;
                if (s != 255) break;
            }
        }
        if (op + match_len > dst_cap) return -1;
        size_t msrc = op - off;
        for (size_t i = 0; i < match_len; i++) {
            dst[op + i] = dst[msrc + i];
        }
        op += match_len;
    }
    return (int64_t)op;
}

static uint8_t *read_all(const char *path, size_t *out_len) {
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    uint8_t *buf = (uint8_t *)malloc((size_t)sz + 16);
    if (!buf) { fclose(f); return NULL; }
    *out_len = fread(buf, 1, (size_t)sz, f);
    fclose(f);
    return buf;
}

int main(int argc, char **argv) {
    const char *mode = getenv("OSS_LZ4_MODE");
    if (!mode) mode = "bench";
    const char *in_path = argc > 1 ? argv[1] : getenv("OSS_LZ4_IN");
    if (!in_path) { fprintf(stderr, "missing input\n"); return 1; }

    size_t in_len = 0;
    uint8_t *in_buf = read_all(in_path, &in_len);
    if (!in_buf) { fprintf(stderr, "read failed\n"); return 1; }

    if (strcmp(mode, "compress") == 0) {
        const char *out_path = argc > 2 ? argv[2] : getenv("OSS_LZ4_OUT");
        size_t cap = in_len + (in_len / 255) + 64;
        uint8_t *out = (uint8_t *)malloc(cap);
        size_t clen = lz4_compress_block(in_buf, in_len, out, cap);
        if (clen == 0) return 2;
        FILE *f = fopen(out_path, "wb");
        fwrite(out, 1, clen, f);
        fclose(f);
        free(out); free(in_buf);
        return 0;
    }
    if (strcmp(mode, "decompress") == 0) {
        const char *out_path = argc > 2 ? argv[2] : getenv("OSS_LZ4_OUT");
        const char *olen_s = getenv("OSS_LZ4_ORIG_LEN");
        size_t cap = olen_s ? (size_t)atoll(olen_s) : in_len * 8 + 65536;
        uint8_t *out = (uint8_t *)malloc(cap + 16);
        int64_t dlen = lz4_decompress_block(in_buf, in_len, out, cap);
        if (dlen < 0) { free(out); free(in_buf); return 3; }
        FILE *f = fopen(out_path, "wb");
        fwrite(out, 1, (size_t)dlen, f);
        fclose(f);
        free(out); free(in_buf);
        return 0;
    }

    size_t cap = in_len + (in_len / 255) + 64;
    uint8_t *comp = (uint8_t *)malloc(cap);
    uint8_t *decomp = (uint8_t *)malloc(in_len + 16);

    int iters = 5;
    size_t clen = 0;
    double best_c = 1e9, best_d = 1e9;
    for (int it = 0; it < iters; it++) {
        double t0 = now_sec();
        clen = lz4_compress_block(in_buf, in_len, comp, cap);
        double dt = now_sec() - t0;
        if (dt < best_c) best_c = dt;
    }
    int64_t dlen = 0;
    for (int it = 0; it < iters; it++) {
        double t0 = now_sec();
        dlen = lz4_decompress_block(comp, clen, decomp, in_len);
        double dt = now_sec() - t0;
        if (dt < best_d) best_d = dt;
    }
    int ok = (dlen == (int64_t)in_len) && (memcmp(in_buf, decomp, in_len) == 0);
    double mb = (double)in_len / (1024.0 * 1024.0);
    printf("LZ4: comp_bytes=%zu comp_mb_s=%.2f decomp_mb_s=%.2f ok=%d\n",
           clen, mb / best_c, mb / best_d, ok);
    free(in_buf); free(comp); free(decomp);
    return ok ? 0 : 1;
}
