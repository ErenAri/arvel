const std = @import("std");

fn readEnvUsize(alloc: std.mem.Allocator, key: []const u8, def_v: usize) usize {
    const val = std.process.getEnvVarOwned(alloc, key) catch return def_v;
    defer alloc.free(val);
    const parsed = std.fmt.parseInt(usize, val, 10) catch return def_v;
    return if (parsed > 0) parsed else def_v;
}

const WorkerOut = struct {
    q6_rev: f64 = 0.0,
    cnt: [4]i64 = .{ 0, 0, 0, 0 },
    sum_qty: [4]i64 = .{ 0, 0, 0, 0 },
    sum_base: [4]f64 = .{ 0.0, 0.0, 0.0, 0.0 },
    sum_disc: [4]f64 = .{ 0.0, 0.0, 0.0, 0.0 },
    sum_chg: [4]f64 = .{ 0.0, 0.0, 0.0, 0.0 },
};

const WorkerCtx = struct {
    sd: []const i64,
    qty: []const i64,
    ep: []const f64,
    disc: []const f64,
    tax: []const f64,
    fs: []const usize,
    start: usize,
    end: usize,
    out: *WorkerOut,
};

fn workerFn(ctx: WorkerCtx) void {
    const V4I = @Vector(4, i64);
    const V4F = @Vector(4, f64);
    const v_sd_lo: V4I = @splat(19940101);
    const v_sd_hi: V4I = @splat(19950101);
    const v_qt_hi: V4I = @splat(24);
    const v_d_lo: V4F = @splat(0.049999);
    const v_d_hi: V4F = @splat(0.070001);
    const v_zero: V4F = @splat(0.0);
    var v_acc: V4F = @splat(0.0);

    var i = ctx.start;
    while (i + 4 <= ctx.end) : (i += 4) {
        const vsd: V4I = ctx.sd[i..][0..4].*;
        const vqt: V4I = ctx.qty[i..][0..4].*;
        const vdc: V4F = ctx.disc[i..][0..4].*;
        const vep: V4F = ctx.ep[i..][0..4].*;
        const m1 = (vsd >= v_sd_lo);
        const m2 = (vsd < v_sd_hi);
        const m3 = (vqt < v_qt_hi);
        const m4 = (vdc >= v_d_lo);
        const m5 = (vdc <= v_d_hi);
        const mask = @select(bool, m1, @select(bool, m2, @select(bool, m3, @select(bool, m4, m5, @as(@Vector(4, bool), @splat(false))), @as(@Vector(4, bool), @splat(false))), @as(@Vector(4, bool), @splat(false))), @as(@Vector(4, bool), @splat(false)));
        const prod = vep * vdc;
        v_acc += @select(f64, mask, prod, v_zero);
    }
    var q6: f64 = (v_acc[0] + v_acc[1]) + (v_acc[2] + v_acc[3]);
    while (i < ctx.end) : (i += 1) {
        if (ctx.sd[i] >= 19940101 and ctx.sd[i] < 19950101 and ctx.qty[i] < 24 and ctx.disc[i] >= 0.049999 and ctx.disc[i] <= 0.070001) {
            q6 += ctx.ep[i] * ctx.disc[i];
        }
    }
    ctx.out.q6_rev = q6;

    var j = ctx.start;
    while (j < ctx.end) : (j += 1) {
        if (ctx.sd[j] <= 19980902) {
            const b = ctx.fs[j];
            const e = ctx.ep[j];
            const d = ctx.disc[j];
            const dp = e * (1.0 - d);
            ctx.out.cnt[b] += 1;
            ctx.out.sum_qty[b] += ctx.qty[j];
            ctx.out.sum_base[b] += e;
            ctx.out.sum_disc[b] += dp;
            ctx.out.sum_chg[b] += dp * (1.0 + ctx.tax[j]);
        }
    }
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    const n = readEnvUsize(alloc, "V7_OLAP_N", 10_000_000);
    const nt = readEnvUsize(alloc, "V7_THREADS", 4);

    const sd = try alloc.alignedAlloc(i64, 32, n);
    defer alloc.free(sd);
    const qty = try alloc.alignedAlloc(i64, 32, n);
    defer alloc.free(qty);
    const ep = try alloc.alignedAlloc(f64, 32, n);
    defer alloc.free(ep);
    const disc = try alloc.alignedAlloc(f64, 32, n);
    defer alloc.free(disc);
    const tax = try alloc.alignedAlloc(f64, 32, n);
    defer alloc.free(tax);
    const fs = try alloc.alignedAlloc(usize, 32, n);
    defer alloc.free(fs);

    for (0..n) |i| {
        const ii: i64 = @intCast(i);
        const yr = 1992 + @rem(ii, 7);
        const mo = 1 + @rem(@divTrunc(ii, 7), 12);
        const dy = 1 + @rem(@divTrunc(ii, 84), 28);
        sd[i] = yr * 10000 + mo * 100 + dy;
        qty[i] = 1 + @rem(ii * 17 + 3, 50);
        ep[i] = @floatFromInt(100 + @rem(ii * 31 + 7, 9900));
        disc[i] = @as(f64, @floatFromInt(@rem(ii, 11))) / 100.0;
        tax[i] = @as(f64, @floatFromInt(@rem(ii, 9))) / 100.0;
        fs[i] = i % 4;
    }

    var timer = try std.time.Timer.start();
    const outs = try alloc.alloc(WorkerOut, nt);
    defer alloc.free(outs);
    const threads = try alloc.alloc(std.Thread, nt);
    defer alloc.free(threads);

    for (0..nt) |t| {
        outs[t] = .{};
        const s = (t * n) / nt;
        const e = ((t + 1) * n) / nt;
        threads[t] = try std.Thread.spawn(.{}, workerFn, .{WorkerCtx{
            .sd = sd,
            .qty = qty,
            .ep = ep,
            .disc = disc,
            .tax = tax,
            .fs = fs,
            .start = s,
            .end = e,
            .out = &outs[t],
        }});
    }
    for (threads) |th| th.join();

    var total_q6: f64 = 0.0;
    var total_cnt: i64 = 0;
    var total_qty: i64 = 0;
    var total_base: f64 = 0.0;
    var total_disc: f64 = 0.0;
    var total_chg: f64 = 0.0;
    for (outs) |o| {
        total_q6 += o.q6_rev;
        for (0..4) |b| {
            total_cnt += o.cnt[b];
            total_qty += o.sum_qty[b];
            total_base += o.sum_base[b];
            total_disc += o.sum_disc[b];
            total_chg += o.sum_chg[b];
        }
    }
    const q6_c: i64 = @intFromFloat(total_q6 * 100.0 + 0.5);
    const base_c: i64 = @intFromFloat(total_base / 100.0 + 0.5);
    const disc_c: i64 = @intFromFloat(total_disc / 100.0 + 0.5);
    const chg_c: i64 = @intFromFloat(total_chg / 100.0 + 0.5);
    const chk: i64 = q6_c +% total_cnt +% total_qty +% base_c +% disc_c +% chg_c;
    const dt_ms: f64 = @as(f64, @floatFromInt(timer.read())) / 1_000_000.0;

    const stdout = std.io.getStdOut().writer();
    try stdout.print("{d:.6}\n0x{x:0>16}\n", .{ dt_ms, @as(u64, @bitCast(chk)) });
}
