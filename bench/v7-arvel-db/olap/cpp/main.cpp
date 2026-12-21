#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <immintrin.h>
#include <thread>
#include <vector>

static int64_t read_env_i64(const char* name, int64_t def_v) {
    const char* s = std::getenv(name);
    if (!s || !*s) return def_v;
    int64_t v = std::atoll(s);
    return v > 0 ? v : def_v;
}

template <typename T>
static T* alloc32(size_t n) {
#ifdef _WIN32
    return static_cast<T*>(_aligned_malloc(n * sizeof(T), 32));
#else
    void* p = nullptr;
    if (posix_memalign(&p, 32, n * sizeof(T)) != 0) std::abort();
    return static_cast<T*>(p);
#endif
}
static void free32(void* p) {
#ifdef _WIN32
    _aligned_free(p);
#else
    std::free(p);
#endif
}

struct WorkerOut {
    double q6_rev = 0.0;
    int64_t cnt[4]{};
    int64_t sum_qty[4]{};
    double sum_base[4]{};
    double sum_disc[4]{};
    double sum_chg[4]{};
};

int main() {
    int64_t n = read_env_i64("V7_OLAP_N", 10000000);
    int64_t nt = read_env_i64("V7_THREADS", 4);

    int64_t* shipdate = alloc32<int64_t>(n);
    int64_t* quantity = alloc32<int64_t>(n);
    double* extendedprice = alloc32<double>(n);
    double* discount = alloc32<double>(n);
    double* tax = alloc32<double>(n);
    int64_t* flag_status = alloc32<int64_t>(n);

    for (int64_t i = 0; i < n; i++) {
        int64_t yr = 1992 + (i % 7);
        int64_t mo = 1 + ((i / 7) % 12);
        int64_t dy = 1 + ((i / 84) % 28);
        shipdate[i] = yr * 10000 + mo * 100 + dy;
        quantity[i] = 1 + ((i * 17 + 3) % 50);
        extendedprice[i] = static_cast<double>(100 + ((i * 31 + 7) % 9900));
        discount[i] = static_cast<double>(i % 11) / 100.0;
        tax[i] = static_cast<double>(i % 9) / 100.0;
        flag_status[i] = i % 4;
    }

    auto t0 = std::chrono::steady_clock::now();
    std::vector<WorkerOut> outs(static_cast<size_t>(nt));
    std::vector<std::thread> pool;
    pool.reserve(static_cast<size_t>(nt));

    for (int64_t t = 0; t < nt; t++) {
        int64_t start = (t * n) / nt;
        int64_t end = ((t + 1) * n) / nt;
        pool.emplace_back([&, t, start, end]() {
            WorkerOut& o = outs[static_cast<size_t>(t)];
            __m256i v_sd_lo = _mm256_set1_epi64x(19940100);
            __m256i v_sd_hi = _mm256_set1_epi64x(19950101);
            __m256i v_qty_hi = _mm256_set1_epi64x(24);
            __m256d v_d_lo = _mm256_set1_pd(0.049999);
            __m256d v_d_hi = _mm256_set1_pd(0.070001);
            __m256d v_zero = _mm256_setzero_pd();
            __m256d v_acc = _mm256_setzero_pd();

            int64_t i = start;
            for (; i + 4 <= end; i += 4) {
                __m256i sd = _mm256_loadu_si256(reinterpret_cast<const __m256i*>(shipdate + i));
                __m256i qt = _mm256_loadu_si256(reinterpret_cast<const __m256i*>(quantity + i));
                __m256d dc = _mm256_loadu_pd(discount + i);
                __m256d ep = _mm256_loadu_pd(extendedprice + i);

                __m256i m_sd = _mm256_and_si256(_mm256_cmpgt_epi64(sd, v_sd_lo),
                                                _mm256_cmpgt_epi64(v_sd_hi, sd));
                __m256i m_qt = _mm256_cmpgt_epi64(v_qty_hi, qt);
                __m256d m_int = _mm256_castsi256_pd(_mm256_and_si256(m_sd, m_qt));
                __m256d m_dc = _mm256_and_pd(_mm256_cmp_pd(dc, v_d_lo, _CMP_GE_OQ),
                                             _mm256_cmp_pd(dc, v_d_hi, _CMP_LE_OQ));
                __m256d mask = _mm256_and_pd(m_int, m_dc);
                __m256d prod = _mm256_mul_pd(ep, dc);
                v_acc = _mm256_add_pd(v_acc, _mm256_blendv_pd(v_zero, prod, mask));
            }
            alignas(32) double tmp[4];
            _mm256_store_pd(tmp, v_acc);
            double q6 = (tmp[0] + tmp[1]) + (tmp[2] + tmp[3]);
            for (; i < end; i++) {
                if (shipdate[i] >= 19940101 && shipdate[i] < 19950101 &&
                    quantity[i] < 24 && discount[i] >= 0.049999 && discount[i] <= 0.070001) {
                    q6 += extendedprice[i] * discount[i];
                }
            }
            o.q6_rev = q6;

            for (int64_t j = start; j < end; j++) {
                if (shipdate[j] <= 19980902) {
                    int64_t b = flag_status[j];
                    double ep = extendedprice[j];
                    double d = discount[j];
                    double dp = ep * (1.0 - d);
                    o.cnt[b] += 1;
                    o.sum_qty[b] += quantity[j];
                    o.sum_base[b] += ep;
                    o.sum_disc[b] += dp;
                    o.sum_chg[b] += dp * (1.0 + tax[j]);
                }
            }
        });
    }
    for (auto& th : pool) th.join();

    double total_q6 = 0.0, total_base = 0.0, total_disc = 0.0, total_chg = 0.0;
    int64_t total_cnt = 0, total_qty = 0;
    for (const auto& o : outs) {
        total_q6 += o.q6_rev;
        for (int b = 0; b < 4; b++) {
            total_cnt += o.cnt[b];
            total_qty += o.sum_qty[b];
            total_base += o.sum_base[b];
            total_disc += o.sum_disc[b];
            total_chg += o.sum_chg[b];
        }
    }
    int64_t chk = static_cast<int64_t>(total_q6 * 100.0 + 0.5)
                + total_cnt + total_qty
                + static_cast<int64_t>(total_base / 100.0 + 0.5)
                + static_cast<int64_t>(total_disc / 100.0 + 0.5)
                + static_cast<int64_t>(total_chg / 100.0 + 0.5);

    auto t1 = std::chrono::steady_clock::now();
    double dt_ms = std::chrono::duration<double, std::milli>(t1 - t0).count();
    std::printf("%.6f\n0x%016llx\n", dt_ms, static_cast<unsigned long long>(chk));

    free32(shipdate); free32(quantity); free32(extendedprice);
    free32(discount); free32(tax); free32(flag_status);
    return 0;
}
