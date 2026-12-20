use std::env;

fn matgen(n: usize) -> Vec<f64> {
    let mut a = vec![0.0_f64; n * n];
    let tmp = 1.0 / (n as f64) / (n as f64);
    for i in 0..n {
        let row = &mut a[i * n..(i + 1) * n];
        for j in 0..n {
            row[j] = tmp * ((i as isize - j as isize) as f64) * ((i + j) as f64);
        }
    }
    a
}

fn matmul(n: usize, a: &[f64], b: &[f64]) -> Vec<f64> {
    let mut bt = vec![0.0_f64; n * n];
    for i in 0..n {
        for j in 0..n {
            bt[j * n + i] = b[i * n + j];
        }
    }
    let mut c = vec![0.0_f64; n * n];
    for i in 0..n {
        let ai = &a[i * n..(i + 1) * n];
        let ci = &mut c[i * n..(i + 1) * n];
        for j in 0..n {
            let bj = &bt[j * n..(j + 1) * n];
            let mut sum = 0.0;
            for k in 0..n {
                sum += ai[k] * bj[k];
            }
            ci[j] = sum;
        }
    }
    c
}

fn main() {
    let mut n: usize = env::args()
        .nth(1)
        .or_else(|| env::var("GLOBAL_MATMUL_N").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(1000);
    n = (n / 2) * 2;
    let a = matgen(n);
    let b = matgen(n);
    let c = matmul(n, &a, &b);
    println!("{:.6}", c[(n / 2) * n + (n / 2)]);
}
