use std::env;
use std::fs;
use std::time::Instant;

#[inline]
fn rd32(src: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([src[i], src[i + 1], src[i + 2], src[i + 3]])
}

fn lz4_compress_block(src: &[u8], dst: &mut Vec<u8>) {
    dst.clear();
    let mut htab = [-1i32; 4096];
    let src_len = src.len();
    let mflimit = src_len.saturating_sub(12);
    let matchlimit = src_len.saturating_sub(5);
    let mut ip = 0usize;
    let mut anchor = 0usize;

    while ip < mflimit {
        let v = rd32(src, ip);
        let h = (v.wrapping_mul(2654435761) >> 20) as usize;
        let r = htab[h];
        htab[h] = ip as i32;

        if r >= 0 && ip - (r as usize) <= 65535 && rd32(src, r as usize) == v {
            let ref_idx = r as usize;
            let lit_len = ip - anchor;
            let mut match_len = 4usize;
            while ip + match_len < matchlimit && src[ref_idx + match_len] == src[ip + match_len] {
                match_len += 1;
            }
            let ml_code = match_len - 4;
            let tok = (((lit_len.min(15)) << 4) | ml_code.min(15)) as u8;
            dst.push(tok);
            if lit_len >= 15 {
                let mut rem = lit_len - 15;
                while rem >= 255 { dst.push(255); rem -= 255; }
                dst.push(rem as u8);
            }
            if lit_len > 0 {
                dst.extend_from_slice(&src[anchor..anchor + lit_len]);
            }
            let off = (ip - ref_idx) as u16;
            dst.push((off & 0xFF) as u8);
            dst.push((off >> 8) as u8);
            if ml_code >= 15 {
                let mut rem = ml_code - 15;
                while rem >= 255 { dst.push(255); rem -= 255; }
                dst.push(rem as u8);
            }
            ip += match_len;
            anchor = ip;
        } else {
            ip += 1;
        }
    }

    let last_lit = src_len - anchor;
    dst.push(((last_lit.min(15)) << 4) as u8);
    if last_lit >= 15 {
        let mut rem = last_lit - 15;
        while rem >= 255 { dst.push(255); rem -= 255; }
        dst.push(rem as u8);
    }
    if last_lit > 0 {
        dst.extend_from_slice(&src[anchor..src_len]);
    }
}

fn lz4_decompress_block(src: &[u8], dst: &mut [u8]) -> Result<usize, ()> {
    let mut ip = 0usize;
    let mut op = 0usize;
    let src_len = src.len();
    let dst_cap = dst.len();

    while ip < src_len {
        let tok = src[ip];
        ip += 1;
        let mut lit_len = (tok >> 4) as usize;
        if lit_len == 15 {
            loop {
                if ip >= src_len { return Err(()); }
                let s = src[ip] as usize;
                ip += 1;
                lit_len += s;
                if s != 255 { break; }
            }
        }
        if ip + lit_len > src_len || op + lit_len > dst_cap { return Err(()); }
        if lit_len > 0 {
            dst[op..op + lit_len].copy_from_slice(&src[ip..ip + lit_len]);
            ip += lit_len;
            op += lit_len;
        }
        if ip >= src_len { break; }
        if ip + 2 > src_len { return Err(()); }
        let off = (src[ip] as usize) | ((src[ip + 1] as usize) << 8);
        ip += 2;
        if off == 0 || off > op { return Err(()); }
        let mut match_len = (tok & 0x0F) as usize + 4;
        if (tok & 0x0F) == 15 {
            loop {
                if ip >= src_len { return Err(()); }
                let s = src[ip] as usize;
                ip += 1;
                match_len += s;
                if s != 255 { break; }
            }
        }
        if op + match_len > dst_cap { return Err(()); }
        let msrc = op - off;
        for i in 0..match_len {
            dst[op + i] = dst[msrc + i];
        }
        op += match_len;
    }
    Ok(op)
}

fn main() {
    let mode = env::var("OSS_LZ4_MODE").unwrap_or_else(|_| "bench".into());
    let in_path = env::args()
        .nth(1)
        .or_else(|| env::var("OSS_LZ4_IN").ok())
        .expect("missing input");
    let in_buf = fs::read(&in_path).expect("read input");

    if mode == "compress" {
        let out_path = env::args().nth(2).or_else(|| env::var("OSS_LZ4_OUT").ok()).unwrap();
        let mut comp = Vec::with_capacity(in_buf.len() + in_buf.len() / 255 + 64);
        lz4_compress_block(&in_buf, &mut comp);
        fs::write(out_path, &comp).unwrap();
        return;
    }
    if mode == "decompress" {
        let out_path = env::args().nth(2).or_else(|| env::var("OSS_LZ4_OUT").ok()).unwrap();
        let cap: usize = env::var("OSS_LZ4_ORIG_LEN")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(in_buf.len() * 8 + 65536);
        let mut out = vec![0u8; cap];
        let dlen = lz4_decompress_block(&in_buf, &mut out).expect("bad lz4");
        fs::write(out_path, &out[..dlen]).unwrap();
        return;
    }

    let mut comp = Vec::with_capacity(in_buf.len() + in_buf.len() / 255 + 64);
    let mut decomp = vec![0u8; in_buf.len()];
    let mut best_c = f64::INFINITY;
    let mut best_d = f64::INFINITY;
    for _ in 0..5 {
        let t0 = Instant::now();
        lz4_compress_block(&in_buf, &mut comp);
        let dt = t0.elapsed().as_secs_f64();
        if dt < best_c { best_c = dt; }
    }
    let mut dlen = 0usize;
    for _ in 0..5 {
        let t0 = Instant::now();
        dlen = lz4_decompress_block(&comp, &mut decomp).unwrap();
        let dt = t0.elapsed().as_secs_f64();
        if dt < best_d { best_d = dt; }
    }
    let ok = dlen == in_buf.len() && decomp == in_buf;
    let mb = in_buf.len() as f64 / (1024.0 * 1024.0);
    println!(
        "LZ4: comp_bytes={} comp_mb_s={:.2} decomp_mb_s={:.2} ok={}",
        comp.len(),
        mb / best_c,
        mb / best_d,
        if ok { 1 } else { 0 }
    );
    if !ok { std::process::exit(1); }
}
