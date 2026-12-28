const std = @import("std");
const Bytes = @Vector(32, u8);
const V = @Vector(8, f32);

export fn engine_find_duck(rows: i64, count: i64, key: i64, k: i64, out: i64) i64 {
    const offsets: [*]i64 = @ptrFromInt(@as(usize, @bitCast(out)));
    for (0..@as(usize, @intCast(count))) |i| {
        const p = ptr(u8, rows) + i * 16;
        const n = std.mem.readInt(u32, p[0..4], .little);
        const text: usize = if (n <= 12) @intFromPtr(p + 4) else word(p + 8);
        offsets[i] = engine_find(@bitCast(text), n, key, k);
    }
    return count;
}

fn ptr(comptime T: type, x: i64) [*]const T {
    return @ptrFromInt(@as(usize, @bitCast(x)));
}
fn word(p: [*]const u8) u64 {
    return std.mem.readInt(u64, p[0..8], .little);
}
fn mask(p: [*]const u8, v: Bytes) u32 {
    const block: Bytes = p[0..32].*;
    return @bitCast(block == v);
}
export fn engine_bits(x: i64, len: i64) i64 {
    const p = ptr(u8, x);
    const n: usize = @intCast(len);
    var total: i64 = 0;
    var i: usize = 0;
    while (n-i >= 32) : (i += 32) {
        inline for (0..4) |j| total += @popCount(word(p+i+j*8));
    }
    while (n-i >= 8) : (i += 8) total += @popCount(word(p+i));
    while (i < n) : (i += 1) total += @popCount(p[i]);
    return total;
}
export fn engine_prefix(x: i64, y: i64, len: i64) i64 {
    const p = ptr(u8,x);
    const q = ptr(u8,y);
    const n: usize = @intCast(len);
    var i: usize = 0;
    while (n-i >= 32) : (i += 32) {
        const diff = ~mask(p+i,q[i..][0..32].*);
        if (diff != 0) return @intCast(i + @ctz(diff));
    }
    while (n-i >= 8) : (i += 8) {
        const diff = word(p+i) ^ word(q+i);
        if (diff != 0) return @intCast(i + @ctz(diff)/8);
    }
    while (i < n and p[i] == q[i]) i += 1;
    return @intCast(i);
}
export fn engine_find(x: i64, len: i64, y: i64, size: i64) i64 {
    if (size == 0) return 0;
    if (size > len) return -1;
    const p = ptr(u8,x);
    const q = ptr(u8,y);
    const n: usize = @intCast(len);
    const k: usize = @intCast(size);
    var i: usize = 0;
    while (n-k+1-i >= 32) : (i += 32) {
        var hits = mask(p+i,@splat(q[0])) & mask(p+i+k-1,@splat(q[k-1]));
        while (hits != 0) : (hits &= hits - 1) {
            const j = i + @ctz(hits);
            if (std.mem.eql(u8,p[j..][0..k],q[0..k])) return @intCast(j);
        }
    }
    while (i <= n-k) : (i += 1) {
        if (p[i] == q[0] and std.mem.eql(u8,p[i..][0..k],q[0..k])) return @intCast(i);
    }
    return -1;
}
export fn engine_dot(x: i64, y: i64, n: i64) i64 {
    const blocks: usize = @intCast(n >> 5);
    const a = ptr(f32,x);
    const b = ptr(f32,y);
    var s = [_]V{@splat(0)} ** 4;
    for (0..blocks) |i| {
        inline for (0..4) |j| {
            const off = i*32 + j*8;
            s[j] = @mulAdd(V,a[off..][0..8].*,b[off..][0..8].*,s[j]);
        }
    }
    const v = (s[0]+s[2]) + (s[1]+s[3]);
    var sum = ((v[0]+v[4])+(v[1]+v[5])) + ((v[2]+v[6])+(v[3]+v[7]));
    for (blocks*32..@intCast(n)) |i| sum += a[i]*b[i];
    return @as(u32,@bitCast(sum));
}
