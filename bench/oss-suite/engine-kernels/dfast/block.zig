// Zstandard 1.5.7 no-dictionary DoubleFast. See LICENSE.zstd.
const Context = [15]usize;
fn word(p: usize) usize {
    return @as(*align(1) const usize, @ptrFromInt(p)).*;
}
fn four(p: usize) u32 {
    return @as(*align(1) const u32, @ptrFromInt(p)).*;
}
fn byte(p: usize) u8 {
    return @as(*const u8, @ptrFromInt(p)).*;
}
const Table = struct {
    ptr: [*]u32,
    prime: usize,
    shift: u6,
    fn slot(self: Table, w: usize) *u32 {
        return &self.ptr[(w *% self.prime) >> self.shift];
    }
};
fn extend(x: usize, y: usize, end: usize) usize {
    var i: usize = 0;
    while (end - x - i >= 8) : (i += 8) {
        const diff = word(x + i) ^ word(y + i);
        if (diff != 0) return i + (@ctz(diff) >> 3);
    }
    while (x + i < end and byte(x + i) == byte(y + i)) : (i += 1) {}
    return i;
}
fn emit(c: *Context, seq: usize, dst: usize, src: usize, end: usize, lit: usize, code: usize, len: usize) void {
    const count = if (lit <= 16 and end - src >= 16) 16 else lit;
    @memcpy(@as([*]u8, @ptrFromInt(dst))[0..count], @as([*]const u8, @ptrFromInt(src))[0..count]);
    const ml = len - 3;
    if ((lit | ml) > 65535) c[14] = (((seq - c[13]) / 8) << 32) | @as(usize, if (lit > 65535) 1 else 2);
    @as(*align(1) usize, @ptrFromInt(seq)).* = code | ((lit & 65535) << 32) | (ml << 48);
}
export fn arvel_double_fast(c: *Context) usize {
    const base = c[0];
    const start = c[1];
    const end = c[2];
    const low = c[3];
    const max_rep = c[4];
    const large = Table{ .ptr = @ptrFromInt(c[5]), .prime = 0xcf1bbcdcb7a56463, .shift = @intCast(64 - c[7]) };
    const small = Table{ .ptr = @ptrFromInt(c[6]), .prime = c[9], .shift = @intCast(64 - c[8]) };
    const r1 = c[10];
    const r2 = c[11];
    var lit = c[12];
    var seq = c[13];
    var rep1 = if (r1 <= max_rep) r1 else 0;
    var rep2 = if (r2 <= max_rep) r2 else 0;
    var ip = start + @as(usize, @intFromBool(start == low));
    var anchor = start;
    const limit = end -| 8;
    const dummy = @intFromPtr(c);
    outer: while (ip < limit) {
        var step: usize = 1;
        var threshold = ip + 256;
        var next = ip + 1;
        var slot = large.slot(word(base + ip));
        var idx: usize = slot.*;
        var curr: usize = undefined;
        var len: usize = undefined;
        var code: usize = undefined;
        while (true) {
            if (next > limit) break :outer;
            curr = ip;
            const p = base + ip;
            const w = word(p);
            const s = small.slot(w);
            const si: usize = s.*;
            s.* = @truncate(ip);
            slot.* = @truncate(ip);
            if (rep1 > 0 and four(p + 1 - rep1) == four(p + 1)) {
                ip += 1;
                len = 4 + extend(p + 5, p + 5 - rep1, base + end);
                code = 1;
                break;
            }
            const ahead = word(base + next);
            const next_slot = large.slot(ahead);
            var candidate = idx;
            if (word(if (idx >= low) base + idx else dummy) == w and idx >= low) {
                len = 8 + extend(p + 8, base + idx + 8, base + end);
            } else {
                const future: usize = next_slot.*;
                if (four(if (si >= low) base + si else dummy) != @as(u32, @truncate(w)) or si < low) {
                    idx = future;
                    slot = next_slot;
                    if (next >= threshold) {
                        step += 1;
                        threshold += 256;
                    }
                    ip = next;
                    next += step;
                    continue;
                }
                candidate = si;
                len = 4 + extend(p + 4, base + si + 4, base + end);
                if (future > low and word(base + future) == ahead) {
                    const longer = 8 + extend(base + next + 8, base + future + 8, base + end);
                    if (longer > len) {
                        ip = next;
                        len = longer;
                        candidate = future;
                    }
                }
            }
            rep2 = rep1;
            rep1 = ip - candidate;
            code = rep1 + 3;
            while (ip > anchor and candidate > low and byte(base + ip - 1) == byte(base + candidate - 1)) {
                ip -= 1;
                candidate -= 1;
                len += 1;
            }
            if (step < 4) next_slot.* = @truncate(next);
            break;
        }
        emit(c, seq, lit, base + anchor, base + end, ip - anchor, code, len);
        seq += 8;
        lit += ip - anchor;
        ip += len;
        anchor = ip;
        if (ip <= limit) {
            const insert = curr + 2;
            large.slot(word(base + insert)).* = @truncate(insert);
            large.slot(word(base + ip - 2)).* = @truncate(ip - 2);
            small.slot(word(base + insert)).* = @truncate(insert);
            small.slot(word(base + ip - 1)).* = @truncate(ip - 1);
            while (ip <= limit and rep2 > 0 and four(base + ip) == four(base + ip - rep2)) {
                const size = 4 + extend(base + ip + 4, base + ip + 4 - rep2, base + end);
                const old = rep1;
                rep1 = rep2;
                rep2 = old;
                small.slot(word(base + ip)).* = @truncate(ip);
                large.slot(word(base + ip)).* = @truncate(ip);
                emit(c, seq, lit, base + ip, base + end, 0, 1, size);
                seq += 8;
                ip += size;
                anchor = ip;
            }
        }
    }
    c[10] = if (rep1 != 0) rep1 else r1;
    c[11] = if (rep2 != 0) rep2 else if (r1 > max_rep and rep1 != 0) r1 else r2;
    c[12] = lit;
    c[13] = seq;
    return end - anchor;
}
