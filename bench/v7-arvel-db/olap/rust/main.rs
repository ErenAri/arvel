use std::arch::x86_64::*;
use std::env;
use std::thread;
use std::time::Instant;

fn read_env_usize(name: &str, def_v: usize) -> usize {
    env::var(name)
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(def_v)
}

#[derive(Default)]
struct WorkerOut {
    q6_rev: f64,
    cnt: [i64; 4],
    sum_qty: [i64; 4],
    sum_base: [f64; 4],
    sum_disc: [f64; 4],
    sum_chg: [f64; 4],
}

#[target_feature(enable = "avx2")]
unsafe fn q6_avx2(
    sd: &[i64],
    qty: &[i64],
    ep: &[f64],
    disc: &[f64],
    start: usize,
    end: usize,
) -> f64 {
    let v_sd_lo = _mm256_set1_epi64x(19940100);
    let v_sd_hi = _mm256_set1_epi64x(19950101);
    let v_qty_hi = _mm256_set1_epi64x(24);
    let v_d_lo = _mm256_set1_pd(0.049999);
    let v_d_hi = _mm256_set1_pd(0.070001);
    let v_zero = _mm256_setzero_pd();
    let mut v_acc = _mm256_setzero_pd();

    let mut i = start;
    while i + 4 <= end {
        let vsd = _mm256_loadu_si256(sd.as_ptr().add(i) as *const __m256i);
        let vqt = _mm256_loadu_si256(qty.as_ptr().add(i) as *const __m256i);
        let vdc = _mm256_loadu_pd(disc.as_ptr().add(i));
        let vep = _mm256_loadu_pd(ep.as_ptr().add(i));

        let m_sd = _mm256_and_si256(
            _mm256_cmpgt_epi64(vsd, v_sd_lo),
            _mm256_cmpgt_epi64(v_sd_hi, vsd),
        );
        let m_qt = _mm256_cmpgt_epi64(v_qty_hi, vqt);
        let m_int = _mm256_castsi256_pd(_mm256_and_si256(m_sd, m_qt));
        let m_dc = _mm256_and_pd(
            _mm256_cmp_pd::<_CMP_GE_OQ>(vdc, v_d_lo),
            _mm256_cmp_pd::<_CMP_LE_OQ>(vdc, v_d_hi),
        );
        let mask = _mm256_and_pd(m_int, m_dc);
        let prod = _mm256_mul_pd(vep, vdc);
        v_acc = _mm256_add_pd(v_acc, _mm256_blendv_pd(v_zero, prod, mask));
        i += 4;
    }
    let mut tmp = [0.0f64; 4];
    _mm256_storeu_pd(tmp.as_mut_ptr(), v_acc);
    let mut q6 = (tmp[0] + tmp[1]) + (tmp[2] + tmp[3]);
    while i < end {
        if sd[i] >= 19940101
            && sd[i] < 19950101
            && qty[i] < 24
            && disc[i] >= 0.049999
            && disc[i] <= 0.070001
        {
            q6 += ep[i] * disc[i];
        }
        i += 1;
    }
    q6
}

fn main() {
    let n = read_env_usize("V7_OLAP_N", 10_000_000);
    let nt = read_env_usize("V7_THREADS", 4);

    let mut shipdate = vec![0i64; n];
    let mut quantity = vec![0i64; n];
    let mut extendedprice = vec![0.0f64; n];
    let mut discount = vec![0.0f64; n];
    let mut tax = vec![0.0f64; n];
    let mut flag_status = vec![0usize; n];

    for i in 0..n {
        let ii = i as i64;
        let yr = 1992 + (ii % 7);
        let mo = 1 + ((ii / 7) % 12);
        let dy = 1 + ((ii / 84) % 28);
        shipdate[i] = yr * 10000 + mo * 100 + dy;
        quantity[i] = 1 + ((ii * 17 + 3) % 50);
        extendedprice[i] = (100 + ((ii * 31 + 7) % 9900)) as f64;
        discount[i] = ((ii % 11) as f64) / 100.0;
        tax[i] = ((ii % 9) as f64) / 100.0;
        flag_status[i] = i % 4;
    }

    let t0 = Instant::now();
    let mut outs: Vec<WorkerOut> = (0..nt).map(|_| WorkerOut::default()).collect();
    thread::scope(|s| {
        for (t, out) in outs.iter_mut().enumerate() {
            let start = (t * n) / nt;
            let end = ((t + 1) * n) / nt;
            let sd = &shipdate;
            let qty = &quantity;
            let ep = &extendedprice;
            let disc = &discount;
            let tx = &tax;
            let fs = &flag_status;
            s.spawn(move || {
                out.q6_rev = unsafe { q6_avx2(sd, qty, ep, disc, start, end) };
                for j in start..end {
                    if sd[j] <= 19980902 {
                        let b = fs[j];
                        let e = ep[j];
                        let d = disc[j];
                        let dp = e * (1.0 - d);
                        out.cnt[b] += 1;
                        out.sum_qty[b] += qty[j];
                        out.sum_base[b] += e;
                        out.sum_disc[b] += dp;
                        out.sum_chg[b] += dp * (1.0 + tx[j]);
                    }
                }
            });
        }
    });

    let mut total_q6 = 0.0f64;
    let mut total_cnt = 0i64;
    let mut total_qty = 0i64;
    let mut total_base = 0.0f64;
    let mut total_disc = 0.0f64;
    let mut total_chg = 0.0f64;
    for o in &outs {
        total_q6 += o.q6_rev;
        for b in 0..4 {
            total_cnt += o.cnt[b];
            total_qty += o.sum_qty[b];
            total_base += o.sum_base[b];
            total_disc += o.sum_disc[b];
            total_chg += o.sum_chg[b];
        }
    }
    let chk = ((total_q6 * 100.0 + 0.5) as i64)
        .wrapping_add(total_cnt)
        .wrapping_add(total_qty)
        .wrapping_add((total_base / 100.0 + 0.5) as i64)
        .wrapping_add((total_disc / 100.0 + 0.5) as i64)
        .wrapping_add((total_chg / 100.0 + 0.5) as i64);
    let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("{dt_ms:.6}\n0x{:016x}", chk as u64);
}
