use std::env;
use std::thread;

const NTHREADS: usize = 4;

#[inline(always)]
fn eval_a(i: usize, j: usize) -> f64 {
    let ij = i + j;
    1.0 / ((ij * (ij + 1) / 2 + i + 1) as f64)
}

fn mult_av(u: &[f64], v: &mut [f64], transpose: bool) {
    let n = u.len();
    let chunk = (n + NTHREADS - 1) / NTHREADS;
    thread::scope(|s| {
        for (t, v_chunk) in v.chunks_mut(chunk).enumerate() {
            let start = t * chunk;
            s.spawn(move || {
                for (offset, dst) in v_chunk.iter_mut().enumerate() {
                    let i = start + offset;
                    let mut sum = 0.0;
                    if !transpose {
                        for j in 0..n {
                            sum += eval_a(i, j) * u[j];
                        }
                    } else {
                        for j in 0..n {
                            sum += eval_a(j, i) * u[j];
                        }
                    }
                    *dst = sum;
                }
            });
        }
    });
}

fn main() {
    let n: usize = env::args()
        .nth(1)
        .or_else(|| env::var("GLOBAL_SN_N").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(3500);

    let mut u = vec![1.0_f64; n];
    let mut v = vec![0.0_f64; n];
    let mut tmp = vec![0.0_f64; n];

    for _ in 0..10 {
        mult_av(&u, &mut tmp, false);
        mult_av(&tmp, &mut v, true);
        mult_av(&v, &mut tmp, false);
        mult_av(&tmp, &mut u, true);
    }

    let mut v_bv = 0.0;
    let mut vv = 0.0;
    for i in 0..n {
        v_bv += u[i] * v[i];
        vv += v[i] * v[i];
    }
    println!("{:.9}", (v_bv / vv).sqrt());
}
