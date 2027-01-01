const V = @Vector(8, f32);
inline fn maximum(p: [*]const f32, n: usize) f32 {
    var acc = [_]V{@splat(p[0])} ** 4;
    var i: usize = 0;
    while (n - i >= 32) : (i += 32) {
        inline for (0..4) |j| {
            const v: V = p[i + j*8..][0..8].*;
            acc[j] = @select(f32, v > acc[j], v, acc[j]);
        }
    }
    var best = @reduce(.Max, @max(@max(acc[0], acc[1]), @max(acc[2], acc[3])));
    while (i < n) : (i += 1) {
        if (p[i] > best) best = p[i];
    }
    return best;
}

export fn f32_argmax(addr: i64, len: i64) i64 {
    if (len <= 0) return -1;
    const p: [*]const f32 = @ptrFromInt(@as(usize, @bitCast(addr)));
    const n: usize = @intCast(len);
    var i: usize = 0;
    var best: f32 = -@import("std").math.inf(f32);
    var pos: usize = 0;
    while (n - pos >= 128) : (pos += 128) {
        const candidate = maximum(p + pos, 128);
        if (candidate > best) {
            best = candidate;
            i = pos;
        }
    }
    if (pos < n) {
        const tail = maximum(p + pos, n - pos);
        if (tail > best) {
            best = tail;
            i = pos;
        }
    }
    while (n - i >= 32) : (i += 32) {
        const block: @Vector(32, f32) = p[i..][0..32].*;
        const hits: u32 = @bitCast(block == @as(@Vector(32, f32), @splat(best)));
        if (hits != 0) return @intCast(i + @ctz(hits));
    }
    while (n - i >= 8) : (i += 8) {
        const v: V = p[i..][0..8].*;
        const mask: u8 = @bitCast(v == @as(V, @splat(best)));
        if (mask != 0) return @intCast(i + @ctz(mask));
    }
    while (i < n) : (i += 1) {
        if (p[i] == best) return @intCast(i);
    }
    return -1;
}
