// Compile as C and C++ with the same four independent AVX2 accumulators.
#include <immintrin.h>
#include <stdint.h>
static inline float maximum(const float *p, int64_t n) {
    __m256 a = _mm256_set1_ps(*p), b = a, c = a, d = a;
    int64_t i = 0;
    for (; n-i >= 32; i += 32) {
        a = _mm256_max_ps(a, _mm256_loadu_ps(p+i));
        b = _mm256_max_ps(b, _mm256_loadu_ps(p+i+8));
        c = _mm256_max_ps(c, _mm256_loadu_ps(p+i+16));
        d = _mm256_max_ps(d, _mm256_loadu_ps(p+i+24));
    }
    a = _mm256_max_ps(_mm256_max_ps(a,b), _mm256_max_ps(c,d));
    __m128 h = _mm_max_ps(_mm256_castps256_ps128(a), _mm256_extractf128_ps(a,1));
    h = _mm_max_ps(h, _mm_movehl_ps(h,h));
    h = _mm_max_ss(h, _mm_shuffle_ps(h,h,1));
    float best = _mm_cvtss_f32(h);
    for (; i < n; ++i) if (p[i] > best) best = p[i];
    return best;
}

#ifdef __cplusplus
extern "C"
#endif
int64_t f32_argmax(int64_t addr, int64_t n) {
    if (n <= 0) return -1;
    const float *p = (const float *)(intptr_t)addr;
    int64_t i = 0;
    float best = -__builtin_inff();
    int64_t pos = 0;
    for (; n - pos >= 128; pos += 128) {
        float candidate = maximum(p + pos, 128);
        if (candidate > best) {
            best = candidate;
            i = pos;
        }
    }
    if (pos < n) {
        float tail = maximum(p + pos, n - pos);
        if (tail > best) {
            best = tail;
            i = pos;
        }
    }
    __m256 v = _mm256_set1_ps(best);
    for (; n-i >= 32; i += 32) {
        unsigned hits = 0;
        for (int j = 0; j < 32; j += 8) {
            __m256 eq = _mm256_cmp_ps(_mm256_loadu_ps(p+i+j), v, _CMP_EQ_OQ);
            hits |= (unsigned)_mm256_movemask_ps(eq) << j;
        }
        if (hits) return i + __builtin_ctz(hits);
    }
    for (; n-i >= 8; i += 8) {
        unsigned mask = _mm256_movemask_ps(_mm256_cmp_ps(_mm256_loadu_ps(p+i), v, _CMP_EQ_OQ));
        if (mask) return i + __builtin_ctz(mask);
    }
    for (; i < n; ++i) if (p[i] == best) return i;
    return -1;
}
