const std = @import("std");

fn readEnvUsize(alloc: std.mem.Allocator, key: []const u8, def_v: usize) usize {
    const val = std.process.getEnvVarOwned(alloc, key) catch return def_v;
    defer alloc.free(val);
    const parsed = std.fmt.parseInt(usize, val, 10) catch return def_v;
    return if (parsed > 0) parsed else def_v;
}

inline fn dot128Simd(a: []const f32, b: []const f32) f32 {
    const V8 = @Vector(8, f32);
    var acc0: V8 = @splat(0.0);
    var acc1: V8 = @splat(0.0);
    var i: usize = 0;
    while (i < 128) : (i += 16) {
        const va0: V8 = a[i..][0..8].*;
        const vb0: V8 = b[i..][0..8].*;
        const va1: V8 = a[i + 8 ..][0..8].*;
        const vb1: V8 = b[i + 8 ..][0..8].*;
        acc0 = @mulAdd(V8, va0, vb0, acc0);
        acc1 = @mulAdd(V8, va1, vb1, acc1);
    }
    const s = acc0 + acc1;
    return ((s[0] + s[1]) + (s[2] + s[3])) + ((s[4] + s[5]) + (s[6] + s[7]));
}

const WorkerCtx = struct {
    ten: []const i64,
    cat: []const i64,
    ts: []const i64,
    boost: []const f32,
    emb: []const f32,
    qemb: []const f32,
    n_docs: usize,
    qs: usize,
    qe: usize,
    out: *u64,
    epoch: ?*std.atomic.Value(usize) = null,
    done_cnt: ?*std.atomic.Value(usize) = null,
    stop: ?*std.atomic.Value(bool) = null,
};

fn poolWorkerFn(ctx: WorkerCtx) void {
    var seen: usize = 0;
    const ep = ctx.epoch.?;
    const dc = ctx.done_cnt.?;
    const st = ctx.stop.?;
    while (true) {
        while (true) {
            const cur = ep.load(.acquire);
            if (cur != seen) {
                seen = cur;
                break;
            }
            if (st.load(.acquire)) return;
            std.Thread.yield() catch {};
        }
        workerFn(ctx);
        _ = dc.fetchAdd(1, .release);
    }
}

fn workerFn(ctx: WorkerCtx) void {
    var top_ids: [10]i64 = undefined;
    var top_sc: [10]f32 = undefined;
    var local_chk: u64 = 0;
    var q = ctx.qs;
    while (q < ctx.qe) : (q += 1) {
        const qq: i64 = @intCast(q);
        const qt = @rem(qq, 16);
        const qc = @rem(@divTrunc(qq, 16), 8);
        const qts = 1700000000 + @rem(qq, 5) * 10000;
        const qv = ctx.qemb[q * 128 .. (q + 1) * 128];
        var top_n: usize = 0;
        var min_idx: usize = 0;
        var min_sc: f32 = 0.0;
        var min_id: i64 = 0;
        for (0..ctx.n_docs) |d| {
            if (ctx.ten[d] == qt and ctx.cat[d] == qc and ctx.ts[d] >= qts) {
                const sc = dot128Simd(ctx.emb[d * 128 .. (d + 1) * 128], qv) + ctx.boost[d];
                const di: i64 = @intCast(d);
                if (top_n < 10) {
                    top_ids[top_n] = di;
                    top_sc[top_n] = sc;
                    top_n += 1;
                    if (top_n == 10) {
                        min_idx = 0;
                        min_sc = top_sc[0];
                        min_id = top_ids[0];
                        for (1..10) |k| {
                            if (top_sc[k] < min_sc or (top_sc[k] == min_sc and top_ids[k] > min_id)) {
                                min_idx = k;
                                min_sc = top_sc[k];
                                min_id = top_ids[k];
                            }
                        }
                    }
                } else if (sc > min_sc or (sc == min_sc and di < min_id)) {
                    top_ids[min_idx] = di;
                    top_sc[min_idx] = sc;
                    min_idx = 0;
                    min_sc = top_sc[0];
                    min_id = top_ids[0];
                    for (1..10) |k| {
                        if (top_sc[k] < min_sc or (top_sc[k] == min_sc and top_ids[k] > min_id)) {
                            min_idx = k;
                            min_sc = top_sc[k];
                            min_id = top_ids[k];
                        }
                    }
                }
            }
        }
        var a: usize = 1;
        while (a < top_n) : (a += 1) {
            const kid = top_ids[a];
            const ksc = top_sc[a];
            var j = a;
            while (j > 0 and (top_sc[j - 1] < ksc or (top_sc[j - 1] == ksc and top_ids[j - 1] > kid))) : (j -= 1) {
                top_ids[j] = top_ids[j - 1];
                top_sc[j] = top_sc[j - 1];
            }
            top_ids[j] = kid;
            top_sc[j] = ksc;
        }
        for (0..top_n) |r| {
            const qsc: i64 = @intFromFloat(@as(f64, @floatCast(top_sc[r])) * 64.0);
            local_chk +%= @as(u64, @bitCast(top_ids[r])) *% 1000003 +% @as(u64, @bitCast(qsc));
        }
    }
    ctx.out.* = local_chk;
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    const n_docs = readEnvUsize(alloc, "V7_RAG_N", 65536);
    const n_queries = readEnvUsize(alloc, "V7_RAG_Q", 64);
    const nt = readEnvUsize(alloc, "V7_THREADS", 4);
    const reps = readEnvUsize(alloc, "V7_RAG_REPS", 1);

    const ten = try alloc.alloc(i64, n_docs);
    defer alloc.free(ten);
    const cat = try alloc.alloc(i64, n_docs);
    defer alloc.free(cat);
    const ts = try alloc.alloc(i64, n_docs);
    defer alloc.free(ts);
    const boost = try alloc.alloc(f32, n_docs);
    defer alloc.free(boost);
    const emb = try alloc.alignedAlloc(f32, 32, n_docs * 128);
    defer alloc.free(emb);
    const qemb = try alloc.alignedAlloc(f32, 32, n_queries * 128);
    defer alloc.free(qemb);

    for (0..n_docs) |i| {
        const ii: i64 = @intCast(i);
        ten[i] = @rem(ii, 16);
        cat[i] = @rem(@divTrunc(ii, 16), 8);
        ts[i] = 1700000000 + @rem(ii, 100000);
        boost[i] = @as(f32, @floatFromInt(@rem(ii, 17))) * 0.015625;
        for (0..128) |d| {
            const dd: i64 = @intCast(d);
            emb[i * 128 + d] = @as(f32, @floatFromInt(@rem(ii * 131 + dd * 17, 64) - 32)) * 0.03125;
        }
    }
    for (0..n_queries) |q| {
        const qq: i64 = @intCast(q);
        for (0..128) |d| {
            const dd: i64 = @intCast(d);
            qemb[q * 128 + d] = @as(f32, @floatFromInt(@rem(qq * 73 + dd * 29, 32) - 16)) * 0.0625;
        }
    }

    const outs = try alloc.alloc(u64, nt);
    defer alloc.free(outs);
    const threads = try alloc.alloc(std.Thread, nt);
    defer alloc.free(threads);

    var total_chk: u64 = 0;
    var dt_ms: f64 = 0.0;
    if (reps <= 1) {
        var timer = try std.time.Timer.start();
        for (0..nt) |t| {
            outs[t] = 0;
            const qs = (t * n_queries) / nt;
            const qe = ((t + 1) * n_queries) / nt;
            threads[t] = try std.Thread.spawn(.{}, workerFn, .{WorkerCtx{
                .ten = ten,
                .cat = cat,
                .ts = ts,
                .boost = boost,
                .emb = emb,
                .qemb = qemb,
                .n_docs = n_docs,
                .qs = qs,
                .qe = qe,
                .out = &outs[t],
            }});
        }
        for (threads) |th| th.join();
        for (outs) |x| total_chk +%= x;
        dt_ms = @as(f64, @floatFromInt(timer.read())) / 1_000_000.0;
    } else {
        var epoch = std.atomic.Value(usize).init(0);
        var done_cnt = std.atomic.Value(usize).init(0);
        var stop = std.atomic.Value(bool).init(false);
        for (0..nt) |t| {
            outs[t] = 0;
            const qs = (t * n_queries) / nt;
            const qe = ((t + 1) * n_queries) / nt;
            threads[t] = try std.Thread.spawn(.{}, poolWorkerFn, .{WorkerCtx{
                .ten = ten,
                .cat = cat,
                .ts = ts,
                .boost = boost,
                .emb = emb,
                .qemb = qemb,
                .n_docs = n_docs,
                .qs = qs,
                .qe = qe,
                .out = &outs[t],
                .epoch = &epoch,
                .done_cnt = &done_cnt,
                .stop = &stop,
            }});
        }
        // Warmup batch
        done_cnt.store(0, .monotonic);
        _ = epoch.fetchAdd(1, .release);
        while (done_cnt.load(.acquire) < nt) std.Thread.yield() catch {};

        var timer = try std.time.Timer.start();
        for (0..reps) |_| {
            done_cnt.store(0, .monotonic);
            _ = epoch.fetchAdd(1, .release);
            while (done_cnt.load(.acquire) < nt) std.Thread.yield() catch {};
            var sum: u64 = 0;
            for (outs) |x| sum +%= x;
            total_chk = sum;
        }
        dt_ms = @as(f64, @floatFromInt(timer.read())) / 1_000_000.0;
        stop.store(true, .release);
        for (threads) |th| th.join();
    }
    const stdout = std.io.getStdOut().writer();
    try stdout.print("{d:.6}\n0x{x:0>16}\n", .{ dt_ms, total_chk });
}
