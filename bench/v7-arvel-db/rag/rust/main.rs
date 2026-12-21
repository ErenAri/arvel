use std::arch::x86_64::*;
use std::env;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

fn read_env_usize(name: &str, def_v: usize) -> usize {
    env::var(name)
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(def_v)
}

#[target_feature(enable = "avx2,fma")]
unsafe fn dot128_avx2_fma(a: *const f32, b: *const f32) -> f32 {
    let mut acc0 = _mm256_setzero_ps();
    let mut acc1 = _mm256_setzero_ps();
    let mut i = 0usize;
    while i < 128 {
        acc0 = _mm256_fmadd_ps(_mm256_loadu_ps(a.add(i)), _mm256_loadu_ps(b.add(i)), acc0);
        acc1 = _mm256_fmadd_ps(
            _mm256_loadu_ps(a.add(i + 8)),
            _mm256_loadu_ps(b.add(i + 8)),
            acc1,
        );
        i += 16;
    }
    let sum = _mm256_add_ps(acc0, acc1);
    let mut t = [0.0f32; 8];
    _mm256_storeu_ps(t.as_mut_ptr(), sum);
    ((t[0] + t[1]) + (t[2] + t[3])) + ((t[4] + t[5]) + (t[6] + t[7]))
}

fn main() {
    let n_docs = read_env_usize("V7_RAG_N", 65536);
    let n_queries = read_env_usize("V7_RAG_Q", 64);
    let nt = read_env_usize("V7_THREADS", 4);
    let reps = read_env_usize("V7_RAG_REPS", 1);

    let mut tenant = vec![0i64; n_docs];
    let mut category = vec![0i64; n_docs];
    let mut timestamp = vec![0i64; n_docs];
    let mut boost = vec![0.0f32; n_docs];
    let mut emb = vec![0.0f32; n_docs * 128];
    let mut qemb = vec![0.0f32; n_queries * 128];

    for i in 0..n_docs {
        let ii = i as i64;
        tenant[i] = ii % 16;
        category[i] = (ii / 16) % 8;
        timestamp[i] = 1700000000 + (ii % 100000);
        boost[i] = ((ii % 17) as f32) * 0.015625f32;
        for d in 0..128usize {
            let dd = d as i64;
            emb[i * 128 + d] = ((((ii * 131 + dd * 17) % 64) - 32) as f32) * 0.03125f32;
        }
    }
    for q in 0..n_queries {
        let qq = q as i64;
        for d in 0..128usize {
            let dd = d as i64;
            qemb[q * 128 + d] = ((((qq * 73 + dd * 29) % 32) - 16) as f32) * 0.0625f32;
        }
    }

    let run_slice = |qs: usize, qe: usize, ten: &[i64], cat: &[i64], ts: &[i64], bst: &[f32], em: &[f32], qm: &[f32]| -> u64 {
        let mut top_ids = [0i64; 10];
        let mut top_sc = [0.0f32; 10];
        let mut local_chk = 0u64;
        for q in qs..qe {
            let qq = q as i64;
            let qt = qq % 16;
            let qc = (qq / 16) % 8;
            let qts = 1700000000 + (qq % 5) * 10000;
            let qv = unsafe { qm.as_ptr().add(q * 128) };
            let mut top_n = 0usize;
            let mut min_idx = 0usize;
            let mut min_sc = 0.0f32;
            let mut min_id = 0i64;
            for d in 0..n_docs {
                if ten[d] == qt && cat[d] == qc && ts[d] >= qts {
                    let sc = unsafe { dot128_avx2_fma(em.as_ptr().add(d * 128), qv) } + bst[d];
                    let di = d as i64;
                    if top_n < 10 {
                        top_ids[top_n] = di;
                        top_sc[top_n] = sc;
                        top_n += 1;
                        if top_n == 10 {
                            min_idx = 0; min_sc = top_sc[0]; min_id = top_ids[0];
                            for k in 1..10 {
                                if top_sc[k] < min_sc || (top_sc[k] == min_sc && top_ids[k] > min_id) {
                                    min_idx = k; min_sc = top_sc[k]; min_id = top_ids[k];
                                }
                            }
                        }
                    } else if sc > min_sc || (sc == min_sc && di < min_id) {
                        top_ids[min_idx] = di;
                        top_sc[min_idx] = sc;
                        min_idx = 0; min_sc = top_sc[0]; min_id = top_ids[0];
                        for k in 1..10 {
                            if top_sc[k] < min_sc || (top_sc[k] == min_sc && top_ids[k] > min_id) {
                                min_idx = k; min_sc = top_sc[k]; min_id = top_ids[k];
                            }
                        }
                    }
                }
            }
            for a in 1..top_n {
                let kid = top_ids[a];
                let ksc = top_sc[a];
                let mut j = a;
                while j > 0 && (top_sc[j - 1] < ksc || (top_sc[j - 1] == ksc && top_ids[j - 1] > kid)) {
                    top_ids[j] = top_ids[j - 1];
                    top_sc[j] = top_sc[j - 1];
                    j -= 1;
                }
                top_ids[j] = kid;
                top_sc[j] = ksc;
            }
            for r in 0..top_n {
                let qsc = ((top_sc[r] as f64) * 64.0) as i64;
                local_chk = local_chk
                    .wrapping_add((top_ids[r] as u64).wrapping_mul(1000003))
                    .wrapping_add(qsc as u64);
            }
        }
        local_chk
    };

    let mut total_chk = 0u64;
    let dt_ms: f64;
    if reps <= 1 {
        let t0 = Instant::now();
        let mut outs = vec![0u64; nt];
        thread::scope(|s| {
            for (t, out) in outs.iter_mut().enumerate() {
                let qs = (t * n_queries) / nt;
                let qe = ((t + 1) * n_queries) / nt;
                let ten = &tenant;
                let cat = &category;
                let ts = &timestamp;
                let bst = &boost;
                let em = &emb;
                let qm = &qemb;
                s.spawn(move || {
                    *out = run_slice(qs, qe, ten, cat, ts, bst, em, qm);
                });
            }
        });
        for x in outs {
            total_chk = total_chk.wrapping_add(x);
        }
        dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
    } else {
        let epoch = AtomicUsize::new(0);
        let done_cnt = AtomicUsize::new(0);
        let stop = AtomicBool::new(false);
        let outs: Vec<std::sync::atomic::AtomicU64> = (0..nt).map(|_| std::sync::atomic::AtomicU64::new(0)).collect();
        let mut measured = 0.0f64;
        thread::scope(|s| {
            for t in 0..nt {
                let qs = (t * n_queries) / nt;
                let qe = ((t + 1) * n_queries) / nt;
                let ten = &tenant;
                let cat = &category;
                let ts = &timestamp;
                let bst = &boost;
                let em = &emb;
                let qm = &qemb;
                let ep = &epoch;
                let dc = &done_cnt;
                let st = &stop;
                let out_slot = &outs[t];
                s.spawn(move || {
                    let mut seen = 0usize;
                    loop {
                        let e = loop {
                            let cur = ep.load(Ordering::Acquire);
                            if cur != seen { break cur; }
                            if st.load(Ordering::Acquire) { return; }
                            thread::yield_now();
                        };
                        seen = e;
                        let c = run_slice(qs, qe, ten, cat, ts, bst, em, qm);
                        out_slot.store(c, Ordering::Relaxed);
                        dc.fetch_add(1, Ordering::Release);
                    }
                });
            }
            let run_one = || -> u64 {
                done_cnt.store(0, Ordering::Relaxed);
                epoch.fetch_add(1, Ordering::Release);
                while done_cnt.load(Ordering::Acquire) < nt {
                    thread::yield_now();
                }
                let mut sum = 0u64;
                for o in &outs {
                    sum = sum.wrapping_add(o.load(Ordering::Relaxed));
                }
                sum
            };
            let _ = run_one(); // warmup
            let t0 = Instant::now();
            for _ in 0..reps {
                total_chk = run_one();
            }
            measured = t0.elapsed().as_secs_f64() * 1000.0;
            stop.store(true, Ordering::Release);
        });
        dt_ms = measured;
    }
    println!("{dt_ms:.6}\n0x{total_chk:016x}");
}
