const std = @import("std");

fn rmsnorm(o: []f32, x: []const f32, w: []const f32) void {
    var ss: f32 = 0.0;
    for (x) |v| ss += v * v;
    ss /= @floatFromInt(x.len);
    ss += 1e-5;
    ss = 1.0 / @sqrt(ss);
    for (0..x.len) |j| o[j] = w[j] * (ss * x[j]);
}

fn softmax(x: []f32) void {
    var max_val = x[0];
    for (x[1..]) |v| {
        if (v > max_val) max_val = v;
    }
    var sum: f32 = 0.0;
    for (x) |*v| {
        v.* = @exp(v.* - max_val);
        sum += v.*;
    }
    for (x) |*v| v.* /= sum;
}

fn matmul(xout: []f32, x: []const f32, w: []const f32, n: usize, d: usize) void {
    for (0..d) |i| {
        var val: f32 = 0.0;
        const row = w[i * n .. (i + 1) * n];
        for (0..n) |j| {
            val = @mulAdd(f32, row[j], x[j], val);
        }
        xout[i] = val;
    }
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    const args = try std.process.argsAlloc(alloc);
    defer std.process.argsFree(alloc, args);
    const path = if (args.len > 1) args[1] else (std.posix.getenv("OSS_LLAMA2_FILE") orelse return error.MissingInput);

    const file = try std.fs.cwd().openFile(path, .{});
    defer file.close();
    const stat = try file.stat();
    const raw = try file.readToEndAlloc(alloc, stat.size + 16);
    defer alloc.free(raw);

    const rdI32 = struct {
        fn get(b: []const u8, off: usize) usize {
            return @intCast(std.mem.readInt(i32, b[off..][0..4], .little));
        }
    }.get;

    const dim = rdI32(raw, 0);
    const hidden = rdI32(raw, 4);
    const n_layers = rdI32(raw, 8);
    const n_heads = rdI32(raw, 12);
    const n_kv_heads = rdI32(raw, 16);
    const vocab = rdI32(raw, 20);
    const seq_len = rdI32(raw, 24);
    const kv_dim = (dim * n_kv_heads) / n_heads;
    const kv_mul = n_heads / n_kv_heads;
    const head_size = dim / n_heads;

    const n_floats = (raw.len - 28) / 4;
    const weights = try alloc.alloc(f32, n_floats);
    defer alloc.free(weights);
    for (0..n_floats) |i| {
        weights[i] = @bitCast(std.mem.readInt(u32, raw[28 + i * 4 ..][0..4], .little));
    }

    var off: usize = 0;
    const tok_emb = weights[off .. off + vocab * dim];
    off += vocab * dim;
    const rms_att = weights[off .. off + n_layers * dim];
    off += n_layers * dim;
    const wq = weights[off .. off + n_layers * dim * dim];
    off += n_layers * dim * dim;
    const wk = weights[off .. off + n_layers * dim * kv_dim];
    off += n_layers * dim * kv_dim;
    const wv = weights[off .. off + n_layers * dim * kv_dim];
    off += n_layers * dim * kv_dim;
    const wo = weights[off .. off + n_layers * dim * dim];
    off += n_layers * dim * dim;
    const rms_ffn = weights[off .. off + n_layers * dim];
    off += n_layers * dim;
    const w1 = weights[off .. off + n_layers * hidden * dim];
    off += n_layers * hidden * dim;
    const w2 = weights[off .. off + n_layers * dim * hidden];
    off += n_layers * dim * hidden;
    const w3 = weights[off .. off + n_layers * hidden * dim];
    off += n_layers * hidden * dim;
    const rms_fin = weights[off .. off + dim];

    const x = try alloc.alloc(f32, dim);
    const xb = try alloc.alloc(f32, dim);
    const xb2 = try alloc.alloc(f32, dim);
    const hb = try alloc.alloc(f32, hidden);
    const hb2 = try alloc.alloc(f32, hidden);
    const q = try alloc.alloc(f32, dim);
    const att = try alloc.alloc(f32, n_heads * seq_len);
    const logits = try alloc.alloc(f32, vocab);
    const kcache = try alloc.alloc(f32, n_layers * seq_len * kv_dim);
    const vcache = try alloc.alloc(f32, n_layers * seq_len * kv_dim);
    defer {
        alloc.free(x);
        alloc.free(xb);
        alloc.free(xb2);
        alloc.free(hb);
        alloc.free(hb2);
        alloc.free(q);
        alloc.free(att);
        alloc.free(logits);
        alloc.free(kcache);
        alloc.free(vcache);
    }

    const steps: usize = 128;
    var tokens: [128]usize = undefined;
    var token: usize = 1;
    const inv_sqrt_head: f32 = 1.0 / @sqrt(@as(f32, @floatFromInt(head_size)));

    for (0..steps) |pos| {
        @memcpy(x, tok_emb[token * dim .. (token + 1) * dim]);
        for (0..n_layers) |l| {
            rmsnorm(xb, x, rms_att[l * dim .. (l + 1) * dim]);
            const loff = l * seq_len * kv_dim;
            const k_off = loff + pos * kv_dim;
            matmul(q, xb, wq[l * dim * dim .. (l + 1) * dim * dim], dim, dim);
            matmul(kcache[k_off .. k_off + kv_dim], xb, wk[l * dim * kv_dim .. (l + 1) * dim * kv_dim], dim, kv_dim);
            matmul(vcache[k_off .. k_off + kv_dim], xb, wv[l * dim * kv_dim .. (l + 1) * dim * kv_dim], dim, kv_dim);

            var i: usize = 0;
            while (i < dim) : (i += 2) {
                const hd = i % head_size;
                const exp_arg: f32 = @as(f32, @floatFromInt(hd)) / @as(f32, @floatFromInt(head_size));
                const freq: f32 = 1.0 / std.math.pow(f32, 10000.0, exp_arg);
                const val: f32 = @as(f32, @floatFromInt(pos)) * freq;
                const fcr = @cos(val);
                const fci = @sin(val);
                const v0 = q[i];
                const v1 = q[i + 1];
                q[i] = v0 * fcr - v1 * fci;
                q[i + 1] = v0 * fci + v1 * fcr;
                if (i < kv_dim) {
                    const k0 = kcache[k_off + i];
                    const k1 = kcache[k_off + i + 1];
                    kcache[k_off + i] = k0 * fcr - k1 * fci;
                    kcache[k_off + i + 1] = k0 * fci + k1 * fcr;
                }
            }

            for (0..n_heads) |h| {
                const qh = q[h * head_size .. (h + 1) * head_size];
                const atth = att[h * seq_len .. h * seq_len + pos + 1];
                for (0..pos + 1) |t| {
                    const kh_off = loff + t * kv_dim + (h / kv_mul) * head_size;
                    const kh = kcache[kh_off .. kh_off + head_size];
                    var score: f32 = 0.0;
                    for (0..head_size) |j| score = @mulAdd(f32, qh[j], kh[j], score);
                    atth[t] = score * inv_sqrt_head;
                }
                softmax(atth);
                const xbh = xb[h * head_size .. (h + 1) * head_size];
                @memset(xbh, 0.0);
                for (0..pos + 1) |t| {
                    const vh_off = loff + t * kv_dim + (h / kv_mul) * head_size;
                    const vh = vcache[vh_off .. vh_off + head_size];
                    const a = atth[t];
                    for (0..head_size) |j| xbh[j] = @mulAdd(f32, a, vh[j], xbh[j]);
                }
            }

            matmul(xb2, xb, wo[l * dim * dim .. (l + 1) * dim * dim], dim, dim);
            for (0..dim) |j| x[j] += xb2[j];
            rmsnorm(xb, x, rms_ffn[l * dim .. (l + 1) * dim]);
            matmul(hb, xb, w1[l * hidden * dim .. (l + 1) * hidden * dim], dim, hidden);
            matmul(hb2, xb, w3[l * hidden * dim .. (l + 1) * hidden * dim], dim, hidden);
            for (0..hidden) |j| {
                const v = hb[j];
                hb[j] = (v * (1.0 / (1.0 + @exp(-v)))) * hb2[j];
            }
            matmul(xb, hb, w2[l * dim * hidden .. (l + 1) * dim * hidden], hidden, dim);
            for (0..dim) |j| x[j] += xb[j];
        }

        rmsnorm(xb, x, rms_fin);
        @memcpy(x, xb);
        matmul(logits, x, tok_emb, dim, vocab);

        var best: usize = 0;
        var best_v = logits[0];
        for (1..vocab) |j| {
            if (logits[j] > best_v) {
                best_v = logits[j];
                best = j;
            }
        }
        token = best;
        tokens[pos] = token;
    }

    var lsum: i64 = 0;
    for (logits) |v| lsum += @intFromFloat(@round(v * 1000.0));

    var out: std.ArrayListUnmanaged(u8) = .{};
    defer out.deinit(alloc);
    try out.appendSlice(alloc, "TOKENS:");
    var numbuf: [32]u8 = undefined;
    for (tokens) |t| {
        const s = std.fmt.bufPrint(&numbuf, " {d}", .{t}) catch unreachable;
        try out.appendSlice(alloc, s);
    }
    const tail = std.fmt.bufPrint(&numbuf, "\nLOGITS_Q1000: {d}\n", .{lsum}) catch unreachable;
    try out.appendSlice(alloc, tail);
    try std.fs.File.stdout().writeAll(out.items);
}
