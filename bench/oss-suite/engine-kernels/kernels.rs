use std::arch::x86_64::*;

#[no_mangle]
pub unsafe extern "C" fn engine_find_duck(rows: i64, count: i64, key: i64, k: i64, out: i64) -> i64 {
    for i in 0..count as usize {
        let p = (rows as *const u8).add(i * 16);
        let n = p.cast::<u32>().read_unaligned();
        let text = if n <= 12 { p.add(4) } else { p.add(8).cast::<*const u8>().read_unaligned() };
        (out as *mut i64).add(i).write(engine_find(text as i64, n as i64, key, k));
    }
    count
}

unsafe fn word(p: *const u8) -> u64 {
    (p as *const u64).read_unaligned()
}

#[no_mangle]
pub unsafe extern "C" fn engine_bits(x: i64, len: i64) -> i64 {
    let p = x as *const u8;
    let n = len as usize;
    let (mut i, mut total) = (0, 0i64);
    while n - i >= 32 {
        for j in 0..4 {
            total += word(p.add(i + j * 8)).count_ones() as i64;
        }
        i += 32;
    }
    while n - i >= 8 {
        total += word(p.add(i)).count_ones() as i64;
        i += 8;
    }
    while i < n {
        total += (*p.add(i)).count_ones() as i64;
        i += 1;
    }
    total
}

unsafe fn bytes(p: *const u8) -> __m256i {
    _mm256_loadu_si256(p.cast())
}

unsafe fn mask(a: __m256i, b: __m256i) -> u32 {
    _mm256_movemask_epi8(_mm256_cmpeq_epi8(a, b)) as u32
}

#[no_mangle]
pub unsafe extern "C" fn engine_prefix(x: i64, y: i64, len: i64) -> i64 {
    let (p, q, n) = (x as *const u8, y as *const u8, len as usize);
    let mut i = 0;
    while n - i >= 32 {
        let diff = !mask(bytes(p.add(i)), bytes(q.add(i)));
        if diff != 0 { return i as i64 + diff.trailing_zeros() as i64; }
        i += 32;
    }
    while n - i >= 8 {
        let diff = word(p.add(i)) ^ word(q.add(i));
        if diff != 0 { return i as i64 + (diff.trailing_zeros() / 8) as i64; }
        i += 8;
    }
    while i < n && *p.add(i) == *q.add(i) { i += 1; }
    i as i64
}

#[no_mangle]
pub unsafe extern "C" fn engine_find(x: i64, len: i64, y: i64, size: i64) -> i64 {
    if size == 0 { return 0; }
    if size > len { return -1; }
    let (p, q) = (x as *const u8, y as *const u8);
    let (n, k) = (len as usize, size as usize);
    let key = std::slice::from_raw_parts(q, k);
    let first = _mm256_set1_epi8(*q as i8);
    let last = _mm256_set1_epi8(*q.add(k - 1) as i8);
    let mut i = 0;
    while n-k+1-i >= 32 {
        let mut hits = mask(bytes(p.add(i)), first) & mask(bytes(p.add(i+k-1)), last);
        while hits != 0 {
            let j = i + hits.trailing_zeros() as usize;
            if std::slice::from_raw_parts(p.add(j), k) == key { return j as i64; }
            hits &= hits - 1;
        }
        i += 32;
    }
    while i <= n-k {
        if *p.add(i) == *q && std::slice::from_raw_parts(p.add(i), k) == key { return i as i64; }
        i += 1;
    }
    -1
}

#[no_mangle]
pub unsafe extern "C" fn engine_dot(x: i64, y: i64, n: i64) -> i64 {
    let blocks = n / 32;
    let (a, b) = (x as *const f32, y as *const f32);
    let mut s = [_mm256_setzero_ps(); 4];
    for i in 0..blocks as usize {
        for j in 0..4 {
            let off = 32*i + 8*j;
            s[j] = _mm256_fmadd_ps(_mm256_loadu_ps(a.add(off)), _mm256_loadu_ps(b.add(off)), s[j]);
        }
    }
    let v = _mm256_add_ps(_mm256_add_ps(s[0],s[2]), _mm256_add_ps(s[1],s[3]));
    let h = _mm_add_ps(_mm256_castps256_ps128(v), _mm256_extractf128_ps::<1>(v));
    let h = _mm_hadd_ps(h,h);
    let mut total = _mm_cvtss_f32(_mm_hadd_ps(h,h));
    for i in (blocks*32) as usize..n as usize {
        total += *a.add(i) * *b.add(i);
    }
    total.to_bits() as i64
}
