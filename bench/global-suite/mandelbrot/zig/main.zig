const std = @import("std");

const NTHREADS: usize = 4;

fn worker(buf: []u8, n: usize, row_bytes: usize, start_y: usize, end_y: usize) void {
    const inv_n: f64 = 2.0 / @as(f64, @floatFromInt(n));
    for (start_y..end_y) |y| {
        const row = buf[y * row_bytes .. (y + 1) * row_bytes];
        const ci: f64 = @as(f64, @floatFromInt(y)) * inv_n - 1.0;
        var bit_num: u32 = 0;
        var byte_acc: u8 = 0;
        var out_idx: usize = 0;
        for (0..n) |x| {
            const cr: f64 = @as(f64, @floatFromInt(x)) * inv_n - 1.5;
            var zr: f64 = 0.0;
            var zi: f64 = 0.0;
            var tr: f64 = 0.0;
            var ti: f64 = 0.0;
            var i: usize = 0;
            while (i < 50 and tr + ti <= 4.0) : (i += 1) {
                zi = 2.0 * zr * zi + ci;
                zr = tr - ti + cr;
                tr = zr * zr;
                ti = zi * zi;
            }
            byte_acc = (byte_acc << 1) | @as(u8, if (tr + ti <= 4.0) 1 else 0);
            bit_num += 1;
            if (bit_num == 8) {
                row[out_idx] = byte_acc;
                out_idx += 1;
                byte_acc = 0;
                bit_num = 0;
            } else if (x == n - 1) {
                const shift: u3 = @intCast(8 - (n & 7));
                byte_acc <<= shift;
                row[out_idx] = byte_acc;
                out_idx += 1;
                byte_acc = 0;
                bit_num = 0;
            }
        }
    }
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    var n: usize = 4000;
    var args = std.process.args();
    _ = args.next();
    if (args.next()) |a| {
        n = try std.fmt.parseInt(usize, a, 10);
    } else if (std.posix.getenv("GLOBAL_MANDEL_N")) |e| {
        n = try std.fmt.parseInt(usize, e, 10);
    }

    const row_bytes = (n + 7) / 8;
    const buf = try alloc.alloc(u8, n * row_bytes);
    defer alloc.free(buf);

    const chunk = (n + NTHREADS - 1) / NTHREADS;
    var threads: [NTHREADS]?std.Thread = .{ null, null, null, null };
    for (0..NTHREADS) |t| {
        const s = @min(t * chunk, n);
        const e = @min(s + chunk, n);
        if (s < e) {
            threads[t] = try std.Thread.spawn(.{}, worker, .{ buf, n, row_bytes, s, e });
        }
    }
    for (threads) |maybe_th| {
        if (maybe_th) |th| th.join();
    }

    const stdout = std.io.getStdOut().writer();
    try stdout.print("P4\n{d} {d}\n", .{ n, n });
    try stdout.writeAll(buf);
}
