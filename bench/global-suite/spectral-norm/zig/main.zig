const std = @import("std");

const NTHREADS: usize = 4;

inline fn evalA(i: usize, j: usize) f64 {
    const ij = i + j;
    return 1.0 / @as(f64, @floatFromInt(ij * (ij + 1) / 2 + i + 1));
}

fn worker(u: []const f64, v: []f64, start: usize, end: usize, transpose: bool) void {
    const n = u.len;
    if (!transpose) {
        for (start..end) |i| {
            var sum: f64 = 0.0;
            for (0..n) |j| sum += evalA(i, j) * u[j];
            v[i] = sum;
        }
    } else {
        for (start..end) |i| {
            var sum: f64 = 0.0;
            for (0..n) |j| sum += evalA(j, i) * u[j];
            v[i] = sum;
        }
    }
}

fn runParallel(u: []const f64, v: []f64, transpose: bool) !void {
    const n = u.len;
    const chunk = (n + NTHREADS - 1) / NTHREADS;
    var threads: [NTHREADS]?std.Thread = .{ null, null, null, null };
    for (0..NTHREADS) |t| {
        const s = @min(t * chunk, n);
        const e = @min(s + chunk, n);
        if (s < e) {
            threads[t] = try std.Thread.spawn(.{}, worker, .{ u, v, s, e, transpose });
        }
    }
    for (threads) |maybe_th| {
        if (maybe_th) |th| th.join();
    }
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    var n: usize = 3500;
    var args = std.process.args();
    _ = args.next();
    if (args.next()) |a| {
        n = try std.fmt.parseInt(usize, a, 10);
    } else if (std.posix.getenv("GLOBAL_SN_N")) |e| {
        n = try std.fmt.parseInt(usize, e, 10);
    }

    const u = try alloc.alloc(f64, n);
    defer alloc.free(u);
    const v = try alloc.alloc(f64, n);
    defer alloc.free(v);
    const tmp = try alloc.alloc(f64, n);
    defer alloc.free(tmp);
    @memset(u, 1.0);
    @memset(v, 0.0);

    for (0..10) |_| {
        try runParallel(u, tmp, false);
        try runParallel(tmp, v, true);
        try runParallel(v, tmp, false);
        try runParallel(tmp, u, true);
    }

    var vBv: f64 = 0.0;
    var vv: f64 = 0.0;
    for (0..n) |i| {
        vBv += u[i] * v[i];
        vv += v[i] * v[i];
    }
    const stdout = std.io.getStdOut().writer();
    try stdout.print("{d:.9}\n", .{@sqrt(vBv / vv)});
}
