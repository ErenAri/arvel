// Independent layout oracle for the AVX2 GGML Q4_0 x Q8_0 eight-row path.
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "panel.h"

static uint32_t state = 1501;
static unsigned byte(void) {
    state = state * 1664525u + 1013904223u;
    return state >> 24;
}

static void scale(uint8_t *p) {
    // Finite binary16 with varied signs and mantissas.
    p[0] = byte();
    p[1] = (byte() & 0x80) | (0x20 + byte() % 32);
}

static float read_scale(const uint8_t *p) {
    _Float16 value;
    memcpy(&value, p, 2);
    return value;
}

int main(void) {
    uint8_t weights[1 + 144 * 64 * 4], input[3 + 34 * 64], result[2 + 32 * 4];
    uint8_t *x = weights + 1, *y = input + 3;
    for (int blocks = 1; blocks <= 64; ++blocks) {
        for (int b = 0; b < blocks; ++b) {
            scale(y + 34*b);
            for (int i = 2; i < 34; ++i)
                y[34*b+i] = (uint8_t)((int)(byte() % 255) - 127);
        }
        for (int panels = 1; panels <= 4; ++panels) {
            for (int b = 0; b < panels*blocks; ++b) {
                for (int i = 0; i < 16; i += 2) scale(x + 144*b+i);
                for (int i = 16; i < 144; ++i) x[144*b+i] = byte();
            }
            memset(result, 0xaa, sizeof result);
            if (qgemv((intptr_t)x, (intptr_t)y, blocks*32, (intptr_t)(result+1), panels*8) != panels*8
                || result[0] != 0xaa || result[1+panels*32] != 0xaa) return 1;
            for (int row = 0; row < panels*8; ++row) {
                float sum = 0;
                for (int b = 0; b < blocks; ++b) {
                    uint8_t *a = x + 144*((row/8)*blocks+b), *v = y + 34*b;
                    int dot = 0;
                    for (int i = 0; i < 32; ++i) {
                        unsigned packed = a[16 + (i/8%2)*64 + (row%8)*8 + i%8];
                        int nibble = (packed >> (4*(i/16))) & 15;
                        dot += (nibble < 8 ? nibble : nibble-16) * (int8_t)v[i+2];
                    }
                    sum = fmaf(dot, read_scale(a + 2*(row%8))*read_scale(v), sum);
                }
                if (memcmp(result+1+4*row, &sum, 4)) {
                    fprintf(stderr, "Mismatch at %d blocks, %d panels, row %d\n", blocks, panels, row);
                    return 1;
                }
            }
        }
    }
    puts("256 unaligned Q4 panel cases passed");
}
