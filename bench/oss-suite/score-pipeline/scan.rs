use std::arch::x86_64::*;

#[inline(always)]
unsafe fn maximum(p: *const f32, n: usize) -> f32 {
    let mut acc = [_mm256_set1_ps(*p); 4];
    let mut i = 0;
    while n - i >= 32 {
        for j in 0..4 {
            acc[j] = _mm256_max_ps(acc[j], _mm256_loadu_ps(p.add(i + j*8)));
        }
        i += 32;
    }
    let a = _mm256_max_ps(_mm256_max_ps(acc[0], acc[1]), _mm256_max_ps(acc[2], acc[3]));
    let h = _mm_max_ps(_mm256_castps256_ps128(a), _mm256_extractf128_ps::<1>(a));
    let h = _mm_max_ps(h, _mm_movehl_ps(h,h));
    let mut best = _mm_cvtss_f32(_mm_max_ss(h, _mm_shuffle_ps::<1>(h,h)));
    while i < n {
        if *p.add(i) > best { best = *p.add(i); }
        i += 1;
    }
    best
}

#[no_mangle]
pub unsafe extern "C" fn f32_argmax(addr: i64, n: i64) -> i64 {
    if n <= 0 { return -1; }
    let p = addr as *const f32;
    let n = n as usize;
    let mut i = 0;
    let mut best = f32::NEG_INFINITY;
    let mut pos = 0;
    while n - pos >= 128 {
        let candidate = maximum(p.add(pos), 128);
        if candidate > best {
            best = candidate;
            i = pos;
        }
        pos += 128;
    }
    if pos < n {
        let tail = maximum(p.add(pos), n - pos);
        if tail > best {
            best = tail;
            i = pos;
        }
    }
    let v = _mm256_set1_ps(best);
    while n - i >= 32 {
        let mut hits = 0u32;
        for j in 0..4 {
            let eq = _mm256_cmp_ps::<_CMP_EQ_OQ>(_mm256_loadu_ps(p.add(i + j*8)), v);
            hits |= (_mm256_movemask_ps(eq) as u32) << (8*j);
        }
        if hits != 0 { return (i + hits.trailing_zeros() as usize) as i64; }
        i += 32;
    }
    while n - i >= 8 {
        let mask = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_EQ_OQ>(_mm256_loadu_ps(p.add(i)), v));
        if mask != 0 { return (i + mask.trailing_zeros() as usize) as i64; }
        i += 8;
    }
    while i < n {
        if *p.add(i) == best { return i as i64; }
        i += 1;
    }
    -1
}
