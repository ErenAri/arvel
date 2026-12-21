#include <atomic>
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

static inline float dot128_avx2_fma(const float* a, const float* b) {
    __m256 acc0 = _mm256_setzero_ps();
    __m256 acc1 = _mm256_setzero_ps();
    for (int i = 0; i < 128; i += 16) {
        acc0 = _mm256_fmadd_ps(_mm256_loadu_ps(a + i), _mm256_loadu_ps(b + i), acc0);
        acc1 = _mm256_fmadd_ps(_mm256_loadu_ps(a + i + 8), _mm256_loadu_ps(b + i + 8), acc1);
    }
    __m256 sum = _mm256_add_ps(acc0, acc1);
    alignas(32) float t[8];
    _mm256_store_ps(t, sum);
    return ((t[0] + t[1]) + (t[2] + t[3])) + ((t[4] + t[5]) + (t[6] + t[7]));
}

int main() {
    int64_t n_docs = read_env_i64("V7_RAG_N", 65536);
    int64_t n_queries = read_env_i64("V7_RAG_Q", 64);
    int64_t nt = read_env_i64("V7_THREADS", 4);
    int64_t reps = read_env_i64("V7_RAG_REPS", 1);

    std::vector<int64_t> tenant(n_docs), category(n_docs), timestamp(n_docs);
    std::vector<float> boost(n_docs);
    std::vector<float> emb(n_docs * 128);
    std::vector<float> qemb(n_queries * 128);

    for (int64_t i = 0; i < n_docs; i++) {
        tenant[i] = i % 16;
        category[i] = (i / 16) % 8;
        timestamp[i] = 1700000000 + (i % 100000);
        boost[i] = static_cast<float>(i % 17) * 0.015625f;
        for (int64_t d = 0; d < 128; d++) {
            emb[i * 128 + d] = static_cast<float>(((i * 131 + d * 17) % 64) - 32) * 0.03125f;
        }
    }
    for (int64_t q = 0; q < n_queries; q++) {
        for (int64_t d = 0; d < 128; d++) {
            qemb[q * 128 + d] = static_cast<float>(((q * 73 + d * 29) % 32) - 16) * 0.0625f;
        }
    }

    std::vector<int64_t> outs(nt, 0);
    auto run_worker_slice = [&](int64_t t, int64_t qs, int64_t qe) {
        int64_t top_ids[10];
        float top_sc[10];
        uint64_t local_chk = 0;
        for (int64_t q = qs; q < qe; q++) {
            int64_t qt = q % 16;
            int64_t qc = (q / 16) % 8;
            int64_t qts = 1700000000 + (q % 5) * 10000;
            const float* qv = qemb.data() + q * 128;
            int top_n = 0, min_idx = 0;
            float min_sc = 0.0f;
            int64_t min_id = 0;
            for (int64_t d = 0; d < n_docs; d++) {
                if (tenant[d] == qt && category[d] == qc && timestamp[d] >= qts) {
                    float sc = dot128_avx2_fma(emb.data() + d * 128, qv) + boost[d];
                    if (top_n < 10) {
                        top_ids[top_n] = d;
                        top_sc[top_n] = sc;
                        top_n++;
                        if (top_n == 10) {
                            min_idx = 0; min_sc = top_sc[0]; min_id = top_ids[0];
                            for (int k = 1; k < 10; k++) {
                                if (top_sc[k] < min_sc || (top_sc[k] == min_sc && top_ids[k] > min_id)) {
                                    min_idx = k; min_sc = top_sc[k]; min_id = top_ids[k];
                                }
                            }
                        }
                    } else if (sc > min_sc || (sc == min_sc && d < min_id)) {
                        top_ids[min_idx] = d;
                        top_sc[min_idx] = sc;
                        min_idx = 0; min_sc = top_sc[0]; min_id = top_ids[0];
                        for (int k = 1; k < 10; k++) {
                            if (top_sc[k] < min_sc || (top_sc[k] == min_sc && top_ids[k] > min_id)) {
                                min_idx = k; min_sc = top_sc[k]; min_id = top_ids[k];
                            }
                        }
                    }
                }
            }
            for (int a = 1; a < top_n; a++) {
                int64_t kid = top_ids[a];
                float ksc = top_sc[a];
                int j = a - 1;
                while (j >= 0 && (top_sc[j] < ksc || (top_sc[j] == ksc && top_ids[j] > kid))) {
                    top_ids[j + 1] = top_ids[j];
                    top_sc[j + 1] = top_sc[j];
                    j--;
                }
                top_ids[j + 1] = kid;
                top_sc[j + 1] = ksc;
            }
            for (int r = 0; r < top_n; r++) {
                int64_t qsc = static_cast<int64_t>(static_cast<double>(top_sc[r]) * 64.0);
                local_chk += static_cast<uint64_t>(top_ids[r]) * 1000003ULL + static_cast<uint64_t>(qsc);
            }
        }
        outs[t] = static_cast<int64_t>(local_chk);
    };

    uint64_t total_chk = 0;
    double dt_ms = 0.0;
    if (reps <= 1) {
        auto t0 = std::chrono::steady_clock::now();
        std::vector<std::thread> pool;
        for (int64_t t = 0; t < nt; t++) {
            int64_t qs = (t * n_queries) / nt;
            int64_t qe = ((t + 1) * n_queries) / nt;
            pool.emplace_back([&, t, qs, qe]() { run_worker_slice(t, qs, qe); });
        }
        for (auto& th : pool) th.join();
        for (int64_t x : outs) total_chk += static_cast<uint64_t>(x);
        dt_ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    } else {
        // Persistent thread pool (1 warmup batch + reps timed batches)
        std::atomic<int64_t> epoch{0};
        std::atomic<int64_t> done_cnt{0};
        std::atomic<bool> stop{false};
        std::vector<std::thread> pool;
        for (int64_t t = 0; t < nt; t++) {
            int64_t qs = (t * n_queries) / nt;
            int64_t qe = ((t + 1) * n_queries) / nt;
            pool.emplace_back([&, t, qs, qe]() {
                int64_t seen = 0;
                while (true) {
                    int64_t e;
                    while ((e = epoch.load(std::memory_order_acquire)) == seen) {
                        if (stop.load(std::memory_order_acquire)) return;
                        std::this_thread::yield();
                    }
                    seen = e;
                    run_worker_slice(t, qs, qe);
                    done_cnt.fetch_add(1, std::memory_order_release);
                }
            });
        }
        auto run_one_batch = [&]() {
            done_cnt.store(0, std::memory_order_relaxed);
            epoch.fetch_add(1, std::memory_order_release);
            while (done_cnt.load(std::memory_order_acquire) < nt) {
                std::this_thread::yield();
            }
            uint64_t c = 0;
            for (int64_t x : outs) c += static_cast<uint64_t>(x);
            return c;
        };
        (void)run_one_batch(); // warmup
        auto t0 = std::chrono::steady_clock::now();
        for (int64_t r = 0; r < reps; r++) {
            total_chk = run_one_batch();
        }
        dt_ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
        stop.store(true, std::memory_order_release);
        for (auto& th : pool) th.join();
    }
    std::printf("%.6f\n0x%016llx\n", dt_ms, static_cast<unsigned long long>(total_chk));
    return 0;
}
