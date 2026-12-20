use std::env;
use std::io::{self, Write};
use std::thread;

const NTHREADS: usize = 4;

fn main() {
    let n: usize = env::args()
        .nth(1)
        .or_else(|| env::var("GLOBAL_MANDEL_N").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(4000);

    let row_bytes = (n + 7) / 8;
    let mut buf = vec![0u8; n * row_bytes];
    let inv_n = 2.0 / (n as f64);
    let chunk_rows = (n + NTHREADS - 1) / NTHREADS;

    thread::scope(|s| {
        for (t, slice) in buf.chunks_mut(chunk_rows * row_bytes).enumerate() {
            let start_y = t * chunk_rows;
            s.spawn(move || {
                let rows = slice.len() / row_bytes;
                for dy in 0..rows {
                    let y = start_y + dy;
                    let row = &mut slice[dy * row_bytes..(dy + 1) * row_bytes];
                    let ci = (y as f64) * inv_n - 1.0;
                    let mut bit_num = 0u32;
                    let mut byte_acc = 0u8;
                    let mut out_idx = 0usize;
                    for x in 0..n {
                        let cr = (x as f64) * inv_n - 1.5;
                        let (mut zr, mut zi, mut tr, mut ti) = (0.0, 0.0, 0.0, 0.0);
                        let mut i = 0;
                        while i < 50 && tr + ti <= 4.0 {
                            zi = 2.0 * zr * zi + ci;
                            zr = tr - ti + cr;
                            tr = zr * zr;
                            ti = zi * zi;
                            i += 1;
                        }
                        byte_acc = (byte_acc << 1) | if tr + ti <= 4.0 { 1 } else { 0 };
                        bit_num += 1;
                        if bit_num == 8 {
                            row[out_idx] = byte_acc;
                            out_idx += 1;
                            byte_acc = 0;
                            bit_num = 0;
                        } else if x == n - 1 {
                            byte_acc <<= 8 - (n & 7);
                            row[out_idx] = byte_acc;
                            out_idx += 1;
                            byte_acc = 0;
                            bit_num = 0;
                        }
                    }
                }
            });
        }
    });

    let stdout = io::stdout();
    let mut out = stdout.lock();
    write!(out, "P4\n{} {}\n", n, n).unwrap();
    out.write_all(&buf).unwrap();
}
