const std = @import("std");

inline fn rd32(src: []const u8, i: usize) u32 {
    return std.mem.readInt(u32, src[i..][0..4], .little);
}

fn lz4CompressBlock(src: []const u8, dst: []u8) usize {
    var htab = [_]i32{-1} ** 4096;
    const src_len = src.len;
    const mflimit = if (src_len >= 12) src_len - 12 else 0;
    const matchlimit = if (src_len >= 5) src_len - 5 else 0;
    var ip: usize = 0;
    var anchor: usize = 0;
    var op: usize = 0;

    while (ip < mflimit) {
        const v = rd32(src, ip);
        const h: usize = @intCast((v *% 2654435761) >> 20);
        const r = htab[h];
        htab[h] = @intCast(ip);

        if (r >= 0 and ip - @as(usize, @intCast(r)) <= 65535 and rd32(src, @intCast(r)) == v) {
            const ref: usize = @intCast(r);
            const lit_len = ip - anchor;
            var match_len: usize = 4;
            while (ip + match_len < matchlimit and src[ref + match_len] == src[ip + match_len]) : (match_len += 1) {}
            const ml_code = match_len - 4;
            const l4: u8 = @intCast(@min(lit_len, 15));
            const m4: u8 = @intCast(@min(ml_code, 15));
            const tok: u8 = (l4 << 4) | m4;
            dst[op] = tok;
            op += 1;
            if (lit_len >= 15) {
                var rem = lit_len - 15;
                while (rem >= 255) : (rem -= 255) {
                    dst[op] = 255;
                    op += 1;
                }
                dst[op] = @intCast(rem);
                op += 1;
            }
            if (lit_len > 0) {
                @memcpy(dst[op .. op + lit_len], src[anchor .. anchor + lit_len]);
                op += lit_len;
            }
            const off: u16 = @intCast(ip - ref);
            dst[op] = @intCast(off & 0xFF);
            dst[op + 1] = @intCast(off >> 8);
            op += 2;
            if (ml_code >= 15) {
                var rem = ml_code - 15;
                while (rem >= 255) : (rem -= 255) {
                    dst[op] = 255;
                    op += 1;
                }
                dst[op] = @intCast(rem);
                op += 1;
            }
            ip += match_len;
            anchor = ip;
        } else {
            ip += 1;
        }
    }

    const last_lit = src_len - anchor;
    const last_l4: u8 = @intCast(@min(last_lit, 15));
    dst[op] = last_l4 << 4;
    op += 1;
    if (last_lit >= 15) {
        var rem = last_lit - 15;
        while (rem >= 255) : (rem -= 255) {
            dst[op] = 255;
            op += 1;
        }
        dst[op] = @intCast(rem);
        op += 1;
    }
    if (last_lit > 0) {
        @memcpy(dst[op .. op + last_lit], src[anchor..src_len]);
        op += last_lit;
    }
    return op;
}

fn lz4DecompressBlock(src: []const u8, dst: []u8) !usize {
    var ip: usize = 0;
    var op: usize = 0;
    const src_len = src.len;
    const dst_cap = dst.len;

    while (ip < src_len) {
        const tok = src[ip];
        ip += 1;
        var lit_len: usize = tok >> 4;
        if (lit_len == 15) {
            while (true) {
                if (ip >= src_len) return error.Truncated;
                const s = src[ip];
                ip += 1;
                lit_len += s;
                if (s != 255) break;
            }
        }
        if (ip + lit_len > src_len or op + lit_len > dst_cap) return error.Overflow;
        if (lit_len > 0) {
            @memcpy(dst[op .. op + lit_len], src[ip .. ip + lit_len]);
            ip += lit_len;
            op += lit_len;
        }
        if (ip >= src_len) break;
        if (ip + 2 > src_len) return error.Truncated;
        const off: usize = @as(usize, src[ip]) | (@as(usize, src[ip + 1]) << 8);
        ip += 2;
        if (off == 0 or off > op) return error.BadOffset;
        var match_len: usize = @as(usize, tok & 0x0F) + 4;
        if ((tok & 0x0F) == 15) {
            while (true) {
                if (ip >= src_len) return error.Truncated;
                const s = src[ip];
                ip += 1;
                match_len += s;
                if (s != 255) break;
            }
        }
        if (op + match_len > dst_cap) return error.Overflow;
        const msrc = op - off;
        for (0..match_len) |i| dst[op + i] = dst[msrc + i];
        op += match_len;
    }
    return op;
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    const args = try std.process.argsAlloc(alloc);
    defer std.process.argsFree(alloc, args);
    const mode = std.posix.getenv("OSS_LZ4_MODE") orelse "bench";
    const in_path = if (args.len > 1) args[1] else (std.posix.getenv("OSS_LZ4_IN") orelse return error.MissingInput);

    const file = try std.fs.cwd().openFile(in_path, .{});
    defer file.close();
    const stat = try file.stat();
    const in_buf = try file.readToEndAlloc(alloc, stat.size + 16);
    defer alloc.free(in_buf);

    if (std.mem.eql(u8, mode, "compress")) {
        const out_path = if (args.len > 2) args[2] else (std.posix.getenv("OSS_LZ4_OUT") orelse return error.MissingOutput);
        const comp = try alloc.alloc(u8, in_buf.len + in_buf.len / 255 + 64);
        defer alloc.free(comp);
        const clen = lz4CompressBlock(in_buf, comp);
        const of = try std.fs.cwd().createFile(out_path, .{});
        defer of.close();
        try of.writeAll(comp[0..clen]);
        return;
    }
    if (std.mem.eql(u8, mode, "decompress")) {
        const out_path = if (args.len > 2) args[2] else (std.posix.getenv("OSS_LZ4_OUT") orelse return error.MissingOutput);
        const cap: usize = if (std.posix.getenv("OSS_LZ4_ORIG_LEN")) |s| (std.fmt.parseInt(usize, s, 10) catch in_buf.len * 8 + 65536) else in_buf.len * 8 + 65536;
        const out = try alloc.alloc(u8, cap);
        defer alloc.free(out);
        const dlen = try lz4DecompressBlock(in_buf, out);
        const of = try std.fs.cwd().createFile(out_path, .{});
        defer of.close();
        try of.writeAll(out[0..dlen]);
        return;
    }

    const comp = try alloc.alloc(u8, in_buf.len + in_buf.len / 255 + 64);
    defer alloc.free(comp);
    const decomp = try alloc.alloc(u8, in_buf.len);
    defer alloc.free(decomp);

    var best_c: f64 = 1e9;
    var best_d: f64 = 1e9;
    var clen: usize = 0;
    for (0..5) |_| {
        var timer = try std.time.Timer.start();
        clen = lz4CompressBlock(in_buf, comp);
        const dt = @as(f64, @floatFromInt(timer.read())) * 1e-9;
        if (dt < best_c) best_c = dt;
    }
    var dlen: usize = 0;
    for (0..5) |_| {
        var timer = try std.time.Timer.start();
        dlen = try lz4DecompressBlock(comp[0..clen], decomp);
        const dt = @as(f64, @floatFromInt(timer.read())) * 1e-9;
        if (dt < best_d) best_d = dt;
    }
    const ok = (dlen == in_buf.len) and std.mem.eql(u8, in_buf, decomp);
    const mb = @as(f64, @floatFromInt(in_buf.len)) / (1024.0 * 1024.0);
    var linebuf: [128]u8 = undefined;
    const line = std.fmt.bufPrint(&linebuf, "LZ4: comp_bytes={d} comp_mb_s={d:.2} decomp_mb_s={d:.2} ok={d}\n", .{ clen, mb / best_c, mb / best_d, @as(u8, if (ok) 1 else 0) }) catch unreachable;
    try std.io.getStdOut().writeAll(line);
    if (!ok) return error.Mismatch;
}
