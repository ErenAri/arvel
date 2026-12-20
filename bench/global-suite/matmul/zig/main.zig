const std = @import("std");

fn matgen(alloc: std.mem.Allocator, n: usize) ![]f64 {
    const a = try alloc.alloc(f64, n * n);
    const nf: f64 = @floatFromInt(n);
    const tmp: f64 = 1.0 / nf / nf;
    for (0..n) |i| {
        const fi: f64 = @floatFromInt(i);
        for (0..n) |j| {
            const fj: f64 = @floatFromInt(j);
            a[i * n + j] = tmp * (fi - fj) * (fi + fj);
        }
    }
    return a;
}

fn matmul(alloc: std.mem.Allocator, n: usize, a: []const f64, b: []const f64) ![]f64 {
    const bt = try alloc.alloc(f64, n * n);
    defer alloc.free(bt);
    for (0..n) |i| {
        for (0..n) |j| {
            bt[j * n + i] = b[i * n + j];
        }
    }
    const c = try alloc.alloc(f64, n * n);
    for (0..n) |i| {
        const ai = a[i * n .. (i + 1) * n];
        const ci = c[i * n .. (i + 1) * n];
        for (0..n) |j| {
            const bj = bt[j * n .. (j + 1) * n];
            var sum: f64 = 0.0;
            for (0..n) |k| sum += ai[k] * bj[k];
            ci[j] = sum;
        }
    }
    return c;
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    var n: usize = 1000;
    var args = std.process.args();
    _ = args.next();
    if (args.next()) |a| {
        n = try std.fmt.parseInt(usize, a, 10);
    } else if (std.posix.getenv("GLOBAL_MATMUL_N")) |e| {
        n = try std.fmt.parseInt(usize, e, 10);
    }
    n = (n / 2) * 2;

    const a = try matgen(alloc, n);
    defer alloc.free(a);
    const b = try matgen(alloc, n);
    defer alloc.free(b);
    const c = try matmul(alloc, n, a, b);
    defer alloc.free(c);

    const stdout = std.io.getStdOut().writer();
    try stdout.print("{d:.6}\n", .{c[(n / 2) * n + (n / 2)]});
}
