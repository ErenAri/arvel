/*
 * Faithful port of karpathy/llama2.c forward pass (portable C11 -O3, -ffp-contract=off).
 * Reads exact llama2.c Config + TransformerWeights binary checkpoint and runs 128 greedy steps.
 */
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    int32_t dim;
    int32_t hidden_dim;
    int32_t n_layers;
    int32_t n_heads;
    int32_t n_kv_heads;
    int32_t vocab_size;
    int32_t seq_len;
} Config;

static void rmsnorm(float *o, const float *x, const float *weight, int size) {
    float ss = 0.0f;
    for (int j = 0; j < size; j++) ss += x[j] * x[j];
    ss /= (float)size;
    ss += 1e-5f;
    ss = 1.0f / sqrtf(ss);
    for (int j = 0; j < size; j++) o[j] = weight[j] * (ss * x[j]);
}

static void softmax(float *x, int size) {
    float max_val = x[0];
    for (int i = 1; i < size; i++) if (x[i] > max_val) max_val = x[i];
    float sum = 0.0f;
    for (int i = 0; i < size; i++) {
        x[i] = expf(x[i] - max_val);
        sum += x[i];
    }
    for (int i = 0; i < size; i++) x[i] /= sum;
}

static void matmul(float *restrict xout, const float *restrict x, const float *restrict w, int n, int d) {
    for (int i = 0; i < d; i++) {
        float val = 0.0f;
        const float *row = w + (size_t)i * (size_t)n;
        for (int j = 0; j < n; j++) {
            val = fmaf(row[j], x[j], val);
        }
        xout[i] = val;
    }
}

int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : getenv("OSS_LLAMA2_FILE");
    if (!path) { fprintf(stderr, "missing checkpoint\n"); return 1; }
    FILE *f = fopen(path, "rb");
    if (!f) { perror("fopen llama2"); return 1; }
    Config p;
    if (fread(&p, sizeof(Config), 1, f) != 1) return 1;

    int dim = p.dim, hidden = p.hidden_dim, n_layers = p.n_layers;
    int n_heads = p.n_heads, kv_dim = (p.dim * p.n_kv_heads) / p.n_heads;
    int kv_mul = p.n_heads / p.n_kv_heads;
    int head_size = dim / n_heads;
    int vocab = p.vocab_size, seq_len = p.seq_len;

    size_t n_floats =
        (size_t)vocab * dim + (size_t)n_layers * dim +
        (size_t)n_layers * dim * dim + (size_t)n_layers * dim * kv_dim +
        (size_t)n_layers * dim * kv_dim + (size_t)n_layers * dim * dim +
        (size_t)n_layers * dim + (size_t)n_layers * hidden * dim +
        (size_t)n_layers * dim * hidden + (size_t)n_layers * hidden * dim +
        (size_t)dim;
    float *weights = (float *)malloc(n_floats * sizeof(float));
    if (!weights || fread(weights, sizeof(float), n_floats, f) != n_floats) return 1;
    fclose(f);

    float *ptr = weights;
    float *tok_emb = ptr; ptr += (size_t)vocab * dim;
    float *rms_att = ptr; ptr += (size_t)n_layers * dim;
    float *wq      = ptr; ptr += (size_t)n_layers * dim * dim;
    float *wk      = ptr; ptr += (size_t)n_layers * dim * kv_dim;
    float *wv      = ptr; ptr += (size_t)n_layers * dim * kv_dim;
    float *wo      = ptr; ptr += (size_t)n_layers * dim * dim;
    float *rms_ffn = ptr; ptr += (size_t)n_layers * dim;
    float *w1      = ptr; ptr += (size_t)n_layers * hidden * dim;
    float *w2      = ptr; ptr += (size_t)n_layers * dim * hidden;
    float *w3      = ptr; ptr += (size_t)n_layers * hidden * dim;
    float *rms_fin = ptr;

    float *x      = (float *)calloc((size_t)dim, sizeof(float));
    float *xb     = (float *)calloc((size_t)dim, sizeof(float));
    float *xb2    = (float *)calloc((size_t)dim, sizeof(float));
    float *hb     = (float *)calloc((size_t)hidden, sizeof(float));
    float *hb2    = (float *)calloc((size_t)hidden, sizeof(float));
    float *q      = (float *)calloc((size_t)dim, sizeof(float));
    float *att    = (float *)calloc((size_t)n_heads * seq_len, sizeof(float));
    float *logits = (float *)calloc((size_t)vocab, sizeof(float));
    float *kcache = (float *)calloc((size_t)n_layers * seq_len * kv_dim, sizeof(float));
    float *vcache = (float *)calloc((size_t)n_layers * seq_len * kv_dim, sizeof(float));

    int steps = 128;
    int tokens[128];
    int token = 1;
    float inv_sqrt_head = 1.0f / sqrtf((float)head_size);

    for (int pos = 0; pos < steps; pos++) {
        memcpy(x, tok_emb + (size_t)token * dim, (size_t)dim * sizeof(float));
        for (int l = 0; l < n_layers; l++) {
            rmsnorm(xb, x, rms_att + (size_t)l * dim, dim);
            size_t loff = (size_t)l * seq_len * kv_dim;
            float *k = kcache + loff + (size_t)pos * kv_dim;
            float *v = vcache + loff + (size_t)pos * kv_dim;
            matmul(q, xb, wq + (size_t)l * dim * dim, dim, dim);
            matmul(k, xb, wk + (size_t)l * dim * kv_dim, dim, kv_dim);
            matmul(v, xb, wv + (size_t)l * dim * kv_dim, dim, kv_dim);

            for (int i = 0; i < dim; i += 2) {
                int hd = i % head_size;
                float freq = 1.0f / powf(10000.0f, (float)hd / (float)head_size);
                float val = (float)pos * freq;
                float fcr = cosf(val);
                float fci = sinf(val);
                int rotn = i < kv_dim ? 2 : 1;
                for (int r = 0; r < rotn; r++) {
                    float *vec = r == 0 ? q : k;
                    float v0 = vec[i], v1 = vec[i + 1];
                    vec[i]     = v0 * fcr - v1 * fci;
                    vec[i + 1] = v0 * fci + v1 * fcr;
                }
            }

            for (int h = 0; h < n_heads; h++) {
                float *qh = q + h * head_size;
                float *atth = att + h * seq_len;
                for (int t = 0; t <= pos; t++) {
                    float *kh = kcache + loff + (size_t)t * kv_dim + (h / kv_mul) * head_size;
                    float score = 0.0f;
                    for (int i = 0; i < head_size; i++) score = fmaf(qh[i], kh[i], score);
                    atth[t] = score * inv_sqrt_head;
                }
                softmax(atth, pos + 1);
                float *xbh = xb + h * head_size;
                memset(xbh, 0, (size_t)head_size * sizeof(float));
                for (int t = 0; t <= pos; t++) {
                    float *vh = vcache + loff + (size_t)t * kv_dim + (h / kv_mul) * head_size;
                    float a = atth[t];
                    for (int i = 0; i < head_size; i++) xbh[i] = fmaf(a, vh[i], xbh[i]);
                }
            }

            matmul(xb2, xb, wo + (size_t)l * dim * dim, dim, dim);
            for (int i = 0; i < dim; i++) x[i] += xb2[i];

            rmsnorm(xb, x, rms_ffn + (size_t)l * dim, dim);
            matmul(hb,  xb, w1 + (size_t)l * hidden * dim, dim, hidden);
            matmul(hb2, xb, w3 + (size_t)l * hidden * dim, dim, hidden);
            for (int i = 0; i < hidden; i++) {
                float val = hb[i];
                val *= (1.0f / (1.0f + expf(-val)));
                val *= hb2[i];
                hb[i] = val;
            }
            matmul(xb, hb, w2 + (size_t)l * dim * hidden, hidden, dim);
            for (int i = 0; i < dim; i++) x[i] += xb[i];
        }

        rmsnorm(x, x, rms_fin, dim);
        matmul(logits, x, tok_emb, dim, vocab);

        int best = 0;
        float best_v = logits[0];
        for (int i = 1; i < vocab; i++) {
            if (logits[i] > best_v) { best_v = logits[i]; best = i; }
        }
        token = best;
        tokens[pos] = token;
    }

    int64_t lsum = 0;
    for (int i = 0; i < vocab; i++) lsum += (int64_t)llroundf(logits[i] * 1000.0f);

    printf("TOKENS:");
    for (int i = 0; i < steps; i++) printf(" %d", tokens[i]);
    printf("\nLOGITS_Q1000: %lld\n", (long long)lsum);

    free(weights); free(x); free(xb); free(xb2); free(hb); free(hb2);
    free(q); free(att); free(logits); free(kcache); free(vcache);
    return 0;
}
