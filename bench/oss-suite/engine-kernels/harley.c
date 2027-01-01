// Matched AVX2 Harley-Seal control for the Arvel block reduction.
#include <immintrin.h>
#include <stdint.h>
#include <string.h>

typedef __m256i Vec;

static inline Vec carry(Vec *low, Vec b, Vec c) {
    Vec a = *low, x = a ^ b;
    *low = x ^ c;
    return (a & b) | (x & c);
}

static inline Vec count(Vec x) {
    const Vec lut = _mm256_broadcastsi128_si256(
        _mm_setr_epi8(0,1,1,2,1,2,2,3,1,2,2,3,2,3,3,4));
    const Vec mask = _mm256_set1_epi8(15);
    Vec lo = _mm256_shuffle_epi8(lut, x & mask);
    Vec hi = _mm256_shuffle_epi8(lut, _mm256_srli_epi16(x, 4) & mask);
    return _mm256_sad_epu8(_mm256_add_epi8(lo, hi), _mm256_setzero_si256());
}

int64_t engine_bits(int64_t addr, int64_t n) {
    const uint8_t *p = (const uint8_t *)addr;
    uint64_t total = 0;
    if (n >= 2048) {
        Vec ones = {0}, twos = {0}, fours = {0}, eights = {0}, sum = {0};
        for (; n >= 512; n -= 512, p += 512) {
            Vec eight[2];
            for (int i = 0; i < 2; ++i) {
                Vec four[2];
                for (int j = 0; j < 2; ++j) {
                    Vec x[4];
                    memcpy(x, p + i*256 + j*128, sizeof x);
                    Vec a = carry(&ones, x[0], x[1]);
                    Vec b = carry(&ones, x[2], x[3]);
                    four[j] = carry(&twos, a, b);
                }
                eight[i] = carry(&fours, four[0], four[1]);
            }
            sum += count(carry(&eights, eight[0], eight[1]));
        }
        sum = (sum << 4) + (count(eights) << 3) + (count(fours) << 2)
            + (count(twos) << 1) + count(ones);
        total = sum[0] + sum[1] + sum[2] + sum[3];
    }
    for (; n >= 8; n -= 8, p += 8) {
        uint64_t word;
        memcpy(&word, p, sizeof word);
        total += __builtin_popcountll(word);
    }
    for (; n > 0; --n) total += __builtin_popcount(*p++);
    return total;
}
