use std::env;

fn main() {
    let n: usize = env::args()
        .nth(1)
        .or_else(|| env::var("GLOBAL_FK_N").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(11);

    let mut perm = [0usize; 32];
    let mut perm1 = [0usize; 32];
    let mut count = [0usize; 32];
    for i in 0..n {
        perm1[i] = i;
    }

    let mut r = n;
    let mut max_flips: i32 = 0;
    let mut checksum: i32 = 0;
    let mut perm_count: usize = 0;

    loop {
        while r != 1 {
            count[r - 1] = r;
            r -= 1;
        }
        perm[..n].copy_from_slice(&perm1[..n]);

        let mut flips: i32 = 0;
        loop {
            let k = perm[0];
            if k == 0 {
                break;
            }
            let k2 = (k + 1) >> 1;
            for i in 0..k2 {
                perm.swap(i, k - i);
            }
            flips += 1;
        }
        if flips > max_flips {
            max_flips = flips;
        }
        if (perm_count & 1) == 0 {
            checksum += flips;
        } else {
            checksum -= flips;
        }

        loop {
            if r == n {
                println!("{}\nPfannkuchen({}) = {}", checksum, n, max_flips);
                return;
            }
            let perm0 = perm1[0];
            let mut i = 0;
            while i < r {
                let j = i + 1;
                perm1[i] = perm1[j];
                i = j;
            }
            perm1[r] = perm0;
            count[r] -= 1;
            if count[r] > 0 {
                break;
            }
            r += 1;
        }
        perm_count += 1;
    }
}
