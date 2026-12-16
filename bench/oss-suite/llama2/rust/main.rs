use std::convert::TryInto;
use std::env;
use std::fs;

fn rmsnorm(o: &mut [f32], x: &[f32], w: &[f32]) {
    let mut ss = 0.0f32;
    for &v in x { ss += v * v; }
    ss /= x.len() as f32;
    ss += 1e-5f32;
    ss = 1.0f32 / ss.sqrt();
    for j in 0..x.len() {
        o[j] = w[j] * (ss * x[j]);
    }
}

fn softmax(x: &mut [f32]) {
    let mut max_val = x[0];
    for &v in &x[1..] { if v > max_val { max_val = v; } }
    let mut sum = 0.0f32;
    for v in x.iter_mut() {
        *v = (*v - max_val).exp();
        sum += *v;
    }
    for v in x.iter_mut() { *v /= sum; }
}

fn matmul(xout: &mut [f32], x: &[f32], w: &[f32], n: usize, d: usize) {
    for i in 0..d {
        let mut val = 0.0f32;
        let row = &w[i * n..(i + 1) * n];
        for j in 0..n {
            val = row[j].mul_add(x[j], val);
        }
        xout[i] = val;
    }
}

fn main() {
    let path = env::args()
        .nth(1)
        .or_else(|| env::var("OSS_LLAMA2_FILE").ok())
        .expect("missing checkpoint");
    let raw = fs::read(&path).expect("read checkpoint");
    let rd_i32 = |off: usize| i32::from_le_bytes(raw[off..off + 4].try_into().unwrap()) as usize;
    let dim = rd_i32(0);
    let hidden = rd_i32(4);
    let n_layers = rd_i32(8);
    let n_heads = rd_i32(12);
    let n_kv_heads = rd_i32(16);
    let vocab = rd_i32(20);
    let seq_len = rd_i32(24);
    let kv_dim = (dim * n_kv_heads) / n_heads;
    let kv_mul = n_heads / n_kv_heads;
    let head_size = dim / n_heads;

    let fbytes = &raw[28..];
    let n_floats = fbytes.len() / 4;
    let mut weights = Vec::with_capacity(n_floats);
    for c in fbytes.chunks_exact(4) {
        weights.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
    }

    let mut off = 0usize;
    let mut take = |n: usize| -> (usize, usize) { let s = off; off += n; (s, off) };
    let r_emb = take(vocab * dim);
    let r_rms_att = take(n_layers * dim);
    let r_wq = take(n_layers * dim * dim);
    let r_wk = take(n_layers * dim * kv_dim);
    let r_wv = take(n_layers * dim * kv_dim);
    let r_wo = take(n_layers * dim * dim);
    let r_rms_ffn = take(n_layers * dim);
    let r_w1 = take(n_layers * hidden * dim);
    let r_w2 = take(n_layers * dim * hidden);
    let r_w3 = take(n_layers * hidden * dim);
    let r_rms_fin = take(dim);

    let tok_emb = &weights[r_emb.0..r_emb.1];
    let rms_att = &weights[r_rms_att.0..r_rms_att.1];
    let wq = &weights[r_wq.0..r_wq.1];
    let wk = &weights[r_wk.0..r_wk.1];
    let wv = &weights[r_wv.0..r_wv.1];
    let wo = &weights[r_wo.0..r_wo.1];
    let rms_ffn = &weights[r_rms_ffn.0..r_rms_ffn.1];
    let w1 = &weights[r_w1.0..r_w1.1];
    let w2 = &weights[r_w2.0..r_w2.1];
    let w3 = &weights[r_w3.0..r_w3.1];
    let rms_fin = &weights[r_rms_fin.0..r_rms_fin.1];

    let mut x = vec![0.0f32; dim];
    let mut xb = vec![0.0f32; dim];
    let mut xb2 = vec![0.0f32; dim];
    let mut hb = vec![0.0f32; hidden];
    let mut hb2 = vec![0.0f32; hidden];
    let mut q = vec![0.0f32; dim];
    let mut att = vec![0.0f32; n_heads * seq_len];
    let mut logits = vec![0.0f32; vocab];
    let mut kcache = vec![0.0f32; n_layers * seq_len * kv_dim];
    let mut vcache = vec![0.0f32; n_layers * seq_len * kv_dim];

    let steps = 128usize;
    let mut tokens = Vec::with_capacity(steps);
    let mut token = 1usize;
    let inv_sqrt_head = 1.0f32 / (head_size as f32).sqrt();

    for pos in 0..steps {
        x.copy_from_slice(&tok_emb[token * dim..(token + 1) * dim]);
        for l in 0..n_layers {
            rmsnorm(&mut xb, &x, &rms_att[l * dim..(l + 1) * dim]);
            let loff = l * seq_len * kv_dim;
            let k_off = loff + pos * kv_dim;
            matmul(&mut q, &xb, &wq[l * dim * dim..(l + 1) * dim * dim], dim, dim);
            matmul(&mut kcache[k_off..k_off + kv_dim], &xb, &wk[l * dim * kv_dim..(l + 1) * dim * kv_dim], dim, kv_dim);
            matmul(&mut vcache[k_off..k_off + kv_dim], &xb, &wv[l * dim * kv_dim..(l + 1) * dim * kv_dim], dim, kv_dim);

            let mut i = 0;
            while i < dim {
                let hd = i % head_size;
                let freq = 1.0f32 / 10000.0f32.powf(hd as f32 / head_size as f32);
                let val = pos as f32 * freq;
                let fcr = val.cos();
                let fci = val.sin();
                let v0 = q[i]; let v1 = q[i + 1];
                q[i] = v0 * fcr - v1 * fci;
                q[i + 1] = v0 * fci + v1 * fcr;
                if i < kv_dim {
                    let k0 = kcache[k_off + i]; let k1 = kcache[k_off + i + 1];
                    kcache[k_off + i] = k0 * fcr - k1 * fci;
                    kcache[k_off + i + 1] = k0 * fci + k1 * fcr;
                }
                i += 2;
            }

            for h in 0..n_heads {
                let qh = &q[h * head_size..(h + 1) * head_size];
                let atth = &mut att[h * seq_len..h * seq_len + pos + 1];
                for t in 0..=pos {
                    let kh_off = loff + t * kv_dim + (h / kv_mul) * head_size;
                    let kh = &kcache[kh_off..kh_off + head_size];
                    let mut score = 0.0f32;
                    for j in 0..head_size { score = qh[j].mul_add(kh[j], score); }
                    atth[t] = score * inv_sqrt_head;
                }
                softmax(atth);
                let xbh = &mut xb[h * head_size..(h + 1) * head_size];
                xbh.fill(0.0);
                for t in 0..=pos {
                    let vh_off = loff + t * kv_dim + (h / kv_mul) * head_size;
                    let vh = &vcache[vh_off..vh_off + head_size];
                    let a = atth[t];
                    for j in 0..head_size { xbh[j] = a.mul_add(vh[j], xbh[j]); }
                }
            }

            matmul(&mut xb2, &xb, &wo[l * dim * dim..(l + 1) * dim * dim], dim, dim);
            for j in 0..dim { x[j] += xb2[j]; }

            rmsnorm(&mut xb, &x, &rms_ffn[l * dim..(l + 1) * dim]);
            matmul(&mut hb, &xb, &w1[l * hidden * dim..(l + 1) * hidden * dim], dim, hidden);
            matmul(&mut hb2, &xb, &w3[l * hidden * dim..(l + 1) * hidden * dim], dim, hidden);
            for j in 0..hidden {
                let v = hb[j];
                hb[j] = (v * (1.0f32 / (1.0f32 + (-v).exp()))) * hb2[j];
            }
            matmul(&mut xb, &hb, &w2[l * dim * hidden..(l + 1) * dim * hidden], hidden, dim);
            for j in 0..dim { x[j] += xb[j]; }
        }

        rmsnorm(&mut xb, &x, rms_fin);
        x.copy_from_slice(&xb);
        matmul(&mut logits, &x, tok_emb, dim, vocab);

        let mut best = 0usize;
        let mut best_v = logits[0];
        for j in 1..vocab {
            if logits[j] > best_v { best_v = logits[j]; best = j; }
        }
        token = best;
        tokens.push(token);
    }

    let mut lsum = 0i64;
    for &v in &logits { lsum += (v * 1000.0f32).round() as i64; }
    print!("TOKENS:");
    for t in &tokens { print!(" {t}"); }
    println!("\nLOGITS_Q1000: {lsum}");
}
