// Zstandard 1.5.7 no-dictionary DoubleFast. See LICENSE.zstd.
// Pointers and table sizes are owned by the private adapter.
use std::ptr::{copy_nonoverlapping, read_unaligned, write_unaligned};

#[inline(always)]
unsafe fn word(p: usize) -> u64 {
    read_unaligned(p as *const u64)
}
#[inline(always)]
unsafe fn four(p: usize) -> u32 {
    read_unaligned(p as *const u32)
}
#[inline(always)]
unsafe fn extend(mut x: usize, mut y: usize, end: usize) -> usize {
    let start = x;
    while end - x >= 8 {
        let diff = word(x) ^ word(y);
        if diff != 0 {
            return x - start + (diff.trailing_zeros() / 8) as usize;
        }
        x += 8;
        y += 8;
    }
    while x < end && *(x as *const u8) == *(y as *const u8) {
        x += 1;
        y += 1;
    }
    x - start
}

#[inline(always)]
unsafe fn emit(
    c: &mut [usize; 15],
    seq: usize,
    dst: usize,
    src: usize,
    end: usize,
    lit: usize,
    code: usize,
    len: usize,
) {
    let count = if lit <= 16 && end - src >= 16 {
        16
    } else {
        lit
    };
    copy_nonoverlapping(src as *const u8, dst as *mut u8, count);
    let ml = len - 3;
    if lit | ml > 65535 {
        c[14] = (((seq - c[13]) / 8) << 32) | if lit > 65535 { 1 } else { 2 };
    }
    write_unaligned(seq as *mut usize, code | ((lit & 65535) << 32) | (ml << 48));
}

#[no_mangle]
pub unsafe extern "C" fn arvel_double_fast(c: &mut [usize; 15]) -> usize {
    let [base, start, end, low, max_rep, large, small, lb, sb, prime, r1, r2, mut lit, mut seq, _] =
        *c;
    let long = |w: u64| {
        (large as *mut u32).add((w.wrapping_mul(0xcf1bbcdcb7a56463) >> (64 - lb)) as usize)
    };
    let short =
        |w: u64| (small as *mut u32).add((w.wrapping_mul(prime as u64) >> (64 - sb)) as usize);
    let mut rep1 = if r1 <= max_rep { r1 } else { 0 };
    let mut rep2 = if r2 <= max_rep { r2 } else { 0 };
    let mut ip = start + (start == low) as usize;
    let mut anchor = start;
    let limit = end.saturating_sub(8);
    let dummy = c.as_ptr() as usize;
    'outer: while ip < limit {
        let mut step = 1;
        let mut threshold = ip + 256;
        let mut next = ip + 1;
        let mut slot = long(word(base + ip));
        let mut idx = *slot as usize;
        let (mut curr, mut len, code);
        loop {
            if next > limit {
                break 'outer;
            }
            curr = ip;
            let p = base + ip;
            let w = word(p);
            let s = short(w);
            let si = *s as usize;
            *s = ip as u32;
            *slot = ip as u32;
            if rep1 > 0 && four(p + 1 - rep1) == four(p + 1) {
                ip += 1;
                len = 4 + extend(p + 5, p + 5 - rep1, base + end);
                code = 1;
                break;
            }
            let ahead = word(base + next);
            let next_slot = long(ahead);
            let mut candidate = idx;
            if word(if idx >= low { base + idx } else { dummy }) == w && idx >= low {
                len = 8 + extend(p + 8, base + idx + 8, base + end);
            } else {
                let future = *next_slot as usize;
                if four(if si >= low { base + si } else { dummy }) != w as u32 || si < low {
                    idx = future;
                    slot = next_slot;
                    if next >= threshold {
                        step += 1;
                        threshold += 256;
                    }
                    ip = next;
                    next += step;
                    continue;
                }
                candidate = si;
                len = 4 + extend(p + 4, base + si + 4, base + end);
                if future > low && word(base + future) == ahead {
                    let longer = 8 + extend(base + next + 8, base + future + 8, base + end);
                    if longer > len {
                        ip = next;
                        len = longer;
                        candidate = future;
                    }
                }
            }
            rep2 = rep1;
            rep1 = ip - candidate;
            code = rep1 + 3;
            while ip > anchor
                && candidate > low
                && *((base + ip - 1) as *const u8) == *((base + candidate - 1) as *const u8)
            {
                ip -= 1;
                candidate -= 1;
                len += 1;
            }
            if step < 4 {
                *next_slot = next as u32;
            }
            break;
        }
        emit(
            c,
            seq,
            lit,
            base + anchor,
            base + end,
            ip - anchor,
            code,
            len,
        );
        seq += 8;
        lit += ip - anchor;
        ip += len;
        anchor = ip;
        if ip <= limit {
            let insert = curr + 2;
            *long(word(base + insert)) = insert as u32;
            *long(word(base + ip - 2)) = (ip - 2) as u32;
            *short(word(base + insert)) = insert as u32;
            *short(word(base + ip - 1)) = (ip - 1) as u32;
            while ip <= limit && rep2 > 0 && four(base + ip) == four(base + ip - rep2) {
                let size = 4 + extend(base + ip + 4, base + ip + 4 - rep2, base + end);
                std::mem::swap(&mut rep1, &mut rep2);
                *short(word(base + ip)) = ip as u32;
                *long(word(base + ip)) = ip as u32;
                emit(c, seq, lit, base + ip, base + end, 0, 1, size);
                seq += 8;
                ip += size;
                anchor = ip;
            }
        }
    }
    c[10] = if rep1 != 0 { rep1 } else { r1 };
    c[11] = if rep2 != 0 {
        rep2
    } else if r1 > max_rep && rep1 != 0 {
        r1
    } else {
        r2
    };
    c[12] = lit;
    c[13] = seq;
    end - anchor
}
