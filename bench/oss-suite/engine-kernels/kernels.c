#include <immintrin.h>
#include <stdint.h>
#include <string.h>
#ifdef __cplusplus
extern "C" {
#endif

static inline uint64_t word(const uint8_t *p) {
    uint64_t v;
    memcpy(&v, p, 8);
    return v;
}

int64_t engine_bits(int64_t x, int64_t n) {
    const uint8_t *p = (const uint8_t *)x;
    int64_t i = 0, total = 0;
    for (; n-i >= 32; i += 32) {
        for (int j = 0; j < 32; j += 8)
            total += __builtin_popcountll(word(p+i+j));
    }
    for (; n-i >= 8; i += 8) total += __builtin_popcountll(word(p+i));
    for (; i < n; ++i) total += __builtin_popcount(p[i]);
    return total;
}

static inline __m256i bytes(const uint8_t *p) {
    return _mm256_loadu_si256((const __m256i *)p);
}

static inline uint32_t mask(__m256i a, __m256i b) {
    return _mm256_movemask_epi8(_mm256_cmpeq_epi8(a,b));
}

int64_t engine_prefix(int64_t x, int64_t y, int64_t n) {
    const uint8_t *p = (const uint8_t *)x, *q = (const uint8_t *)y;
    int64_t i = 0;
    for (; n-i >= 32; i += 32) {
        uint32_t diff = ~mask(bytes(p+i), bytes(q+i));
        if (diff) return i + __builtin_ctz(diff);
    }
    for (; n-i >= 8; i += 8) {
        uint64_t diff = word(p+i) ^ word(q+i);
        if (diff) return i + __builtin_ctzll(diff)/8;
    }
    while (i < n && p[i] == q[i]) ++i;
    return i;
}

int64_t engine_find(int64_t x, int64_t n, int64_t y, int64_t k) {
    if (k == 0) return 0;
    if (k > n) return -1;
    const uint8_t *p = (const uint8_t *)x, *q = (const uint8_t *)y;
    __m256i first = _mm256_set1_epi8(q[0]), last = _mm256_set1_epi8(q[k-1]);
    int64_t i = 0;
    for (; n-k+1-i >= 32; i += 32) {
        uint32_t hits = mask(bytes(p+i),first) & mask(bytes(p+i+k-1),last);
        for (; hits; hits &= hits-1) {
            int64_t j = i + __builtin_ctz(hits);
            if (memcmp(p+j,q,k) == 0) return j;
        }
    }
    for (; i <= n-k; ++i)
        if (p[i] == q[0] && memcmp(p+i,q,k) == 0) return i;
    return -1;
}

int64_t engine_find_duck(int64_t rows, int64_t count, int64_t key, int64_t k, int64_t out) {
    const uint8_t *p = (const uint8_t *)rows;
    for (int64_t i = 0; i < count; ++i, p += 16) {
        uint32_t n;
        memcpy(&n, p, sizeof n);
        const uint8_t *text = n <= 12 ? p + 4 : (const uint8_t *)word(p + 8);
        ((int64_t *)out)[i] = engine_find((intptr_t)text, n, key, k);
    }
    return count;
}

int64_t engine_dot(int64_t x, int64_t y, int64_t n) {
    int64_t blocks = n/32;
    const float *a = (const float *)x, *b = (const float *)y;
    __m256 s[4] = {0};
    for (int64_t i = 0; i < blocks; ++i) {
        for (int j = 0; j < 4; ++j) {
            int64_t off = i*32 + j*8;
            s[j] = _mm256_fmadd_ps(_mm256_loadu_ps(a+off),_mm256_loadu_ps(b+off),s[j]);
        }
    }
    __m256 v = _mm256_add_ps(_mm256_add_ps(s[0],s[2]),_mm256_add_ps(s[1],s[3]));
    __m128 h = _mm_add_ps(_mm256_castps256_ps128(v),_mm256_extractf128_ps(v,1));
    h = _mm_hadd_ps(h,h);
    float total = _mm_cvtss_f32(_mm_hadd_ps(h,h));
    for (int64_t i = blocks*32; i < n; ++i) total += a[i]*b[i];
    uint32_t bits;
    memcpy(&bits, &total, 4);
    return bits;
}

#ifdef __cplusplus
}
#endif
