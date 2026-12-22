const std = @import("std");
const builtin = @import("builtin");

fn readEnvI64(alloc: std.mem.Allocator, key: []const u8, def_v: i64) i64 {
    const val = std.process.getEnvVarOwned(alloc, key) catch return def_v;
    defer alloc.free(val);
    const parsed = std.fmt.parseInt(i64, val, 10) catch return def_v;
    return if (parsed > 0) parsed else def_v;
}

const QD: usize = 16;
const PAGE_BYTES: usize = 4096;

const ShardCtx = struct {
    shard_id: i64,
    n_rounds: i64,
    page_mask: i64,
    path: []const u8,
    out: *u64,
};

fn zigShardWorker(ctx: ShardCtx) void {
    const alloc = std.heap.c_allocator;
    const sslab = alloc.alloc(u8, QD * PAGE_BYTES) catch return;
    defer alloc.free(sslab);
    const sfile = std.fs.cwd().openFile(ctx.path, .{ .mode = .read_write }) catch return;
    defer sfile.close();
    var su = false;
    var sring: if (builtin.os.tag == .linux) std.os.linux.IoUring else void = undefined;
    if (builtin.os.tag == .linux) {
        if (std.os.linux.IoUring.init(64, 0)) |r| {
            sring = r;
            su = true;
        } else |_| {}
    }
    defer if (builtin.os.tag == .linux and su) sring.deinit();
    var spids: [QD]i64 = undefined;
    var lchk: u64 = 0;
    var r: i64 = 0;
    while (r < ctx.n_rounds) {
        const br: i64 = @min(ctx.n_rounds - r, 4);
        const bn: usize = @intCast(br * 4);
        var slot: usize = 0;
        var dr: i64 = 0;
        while (dr < br) : (dr += 1) {
            var dk: i64 = 0;
            while (dk < 4) : (dk += 1) {
                spids[slot] = (((r + dr) * 16 + (ctx.shard_id + dk * 4)) * 2654435761) & ctx.page_mask;
                slot += 1;
            }
        }
        if (builtin.os.tag == .linux and su) {
            for (0..bn) |k| {
                const off: u64 = @intCast(spids[k] * @as(i64, PAGE_BYTES));
                _ = sring.read(k, sfile.handle, .{ .buffer = sslab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES] }, off) catch return;
            }
            _ = sring.submit_and_wait(@intCast(bn)) catch return;
            for (0..bn) |_| { _ = sring.copy_cqe() catch return; }
        } else {
            for (0..bn) |k| {
                const off: u64 = @intCast(spids[k] * @as(i64, PAGE_BYTES));
                _ = sfile.preadAll(sslab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES], off) catch return;
            }
        }
        slot = 0;
        dr = 0;
        while (dr < br) : (dr += 1) {
            var dk: i64 = 0;
            while (dk < 4) : (dk += 1) {
                const base = slot * PAGE_BYTES;
                const cur0 = std.mem.readInt(i64, sslab[base..][0..8], .little);
                const cur511 = std.mem.readInt(i64, sslab[base + 4088 ..][0..8], .little);
                const w0 = cur0 +% ((r + dr) * 17 + (ctx.shard_id + dk * 4) + 1);
                const w511 = cur511 ^ w0;
                std.mem.writeInt(i64, sslab[base..][0..8], w0, .little);
                std.mem.writeInt(i64, sslab[base + 4088 ..][0..8], w511, .little);
                lchk +%= @bitCast(w0 ^ w511);
                slot += 1;
            }
        }
        if (builtin.os.tag == .linux and su) {
            for (0..bn) |k| {
                const off: u64 = @intCast(spids[k] * @as(i64, PAGE_BYTES));
                _ = sring.write(k, sfile.handle, sslab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES], off) catch return;
            }
            _ = sring.submit_and_wait(@intCast(bn)) catch return;
            for (0..bn) |_| { _ = sring.copy_cqe() catch return; }
        } else {
            for (0..bn) |k| {
                const off: u64 = @intCast(spids[k] * @as(i64, PAGE_BYTES));
                sfile.pwriteAll(sslab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES], off) catch return;
            }
        }
        r += br;
    }
    ctx.out.* = lchk;
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    const n_pages = readEnvI64(alloc, "V81_PAGES", 4096);
    const n_rounds = readEnvI64(alloc, "V81_ROUNDS", 1024);
    const shards = readEnvI64(alloc, "V81_SHARDS", 1);
    const page_mask = n_pages - 1;

    const slab = try alloc.alloc(u8, QD * PAGE_BYTES);
    defer alloc.free(slab);
    @memset(slab, 0);

    const path = "v81_async_zig.dat";
    const file = try std.fs.cwd().createFile(path, .{ .read = true, .truncate = true });
    defer {
        file.close();
        std.fs.cwd().deleteFile(path) catch {};
    }

    var use_uring = false;
    var ring: if (builtin.os.tag == .linux) std.os.linux.IoUring else void = undefined;
    if (builtin.os.tag == .linux) {
        if (std.os.linux.IoUring.init(64, 0)) |r| {
            ring = r;
            use_uring = true;
        } else |_| {
            use_uring = false;
        }
    }
    defer if (builtin.os.tag == .linux and use_uring) ring.deinit();

    var pids: [QD]i64 = undefined;
    var p: i64 = 0;
    while (p < n_pages) {
        const rem: usize = @intCast(n_pages - p);
        const batch: usize = @min(rem, QD);
        for (0..batch) |k| {
            const pg = p + @as(i64, @intCast(k));
            pids[k] = pg;
            const base = k * PAGE_BYTES;
            std.mem.writeInt(i64, slab[base..][0..8], pg * 1000003 + 7, .little);
            std.mem.writeInt(i64, slab[base + 8 ..][0..8], pg ^ 1515870810, .little);
            std.mem.writeInt(i64, slab[base + 4088 ..][0..8], pg * 31 + 13, .little);
        }
        if (builtin.os.tag == .linux and use_uring) {
            for (0..batch) |k| {
                const off: u64 = @intCast(pids[k] * @as(i64, PAGE_BYTES));
                _ = try ring.write(k, file.handle, slab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES], off);
            }
            _ = try ring.submit_and_wait(@intCast(batch));
            for (0..batch) |_| {
                _ = try ring.copy_cqe();
            }
        } else {
            for (0..batch) |k| {
                const off: u64 = @intCast(pids[k] * @as(i64, PAGE_BYTES));
                try file.pwriteAll(slab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES], off);
            }
        }
        p += @intCast(batch);
    }
    if (builtin.os.tag == .linux and use_uring) {
        _ = try ring.fsync(1, file.handle, 0);
        _ = try ring.submit_and_wait(1);
        _ = try ring.copy_cqe();
    } else {
        try file.sync();
    }

    var timer = try std.time.Timer.start();
    var chk: u64 = 0;
    if (shards == 4) {
        var outs = [_]u64{ 0, 0, 0, 0 };
        var ths: [4]std.Thread = undefined;
        for (0..4) |s| {
            ths[s] = try std.Thread.spawn(.{}, zigShardWorker, .{ShardCtx{
                .shard_id = @intCast(s),
                .n_rounds = n_rounds,
                .page_mask = page_mask,
                .path = path,
                .out = &outs[s],
            }});
        }
        for (ths) |th| th.join();
        for (outs) |x| chk +%= x;
    } else {
        var r: i64 = 0;
        while (r < n_rounds) : (r += 1) {
            for (0..QD) |k| {
                pids[k] = ((r * 16 + @as(i64, @intCast(k))) * 2654435761) & page_mask;
            }
            if (builtin.os.tag == .linux and use_uring) {
                for (0..QD) |k| {
                    const off: u64 = @intCast(pids[k] * @as(i64, PAGE_BYTES));
                    _ = try ring.read(k, file.handle, .{ .buffer = slab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES] }, off);
                }
                _ = try ring.submit_and_wait(QD);
                for (0..QD) |_| {
                    _ = try ring.copy_cqe();
                }
            } else {
                for (0..QD) |k| {
                    const off: u64 = @intCast(pids[k] * @as(i64, PAGE_BYTES));
                    _ = try file.preadAll(slab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES], off);
                }
            }
            for (0..QD) |k| {
                const base = k * PAGE_BYTES;
                const cur0 = std.mem.readInt(i64, slab[base..][0..8], .little);
                const cur511 = std.mem.readInt(i64, slab[base + 4088 ..][0..8], .little);
                const w0 = cur0 +% (r * 17 + @as(i64, @intCast(k)) + 1);
                const w511 = cur511 ^ w0;
                std.mem.writeInt(i64, slab[base..][0..8], w0, .little);
                std.mem.writeInt(i64, slab[base + 4088 ..][0..8], w511, .little);
                chk +%= @bitCast(w0 ^ w511);
            }
            if (builtin.os.tag == .linux and use_uring) {
                for (0..QD) |k| {
                    const off: u64 = @intCast(pids[k] * @as(i64, PAGE_BYTES));
                    _ = try ring.write(k, file.handle, slab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES], off);
                }
                _ = try ring.submit_and_wait(QD);
                for (0..QD) |_| {
                    _ = try ring.copy_cqe();
                }
            } else {
                for (0..QD) |k| {
                    const off: u64 = @intCast(pids[k] * @as(i64, PAGE_BYTES));
                    try file.pwriteAll(slab[k * PAGE_BYTES .. (k + 1) * PAGE_BYTES], off);
                }
            }
        }
    }
    if (builtin.os.tag == .linux and use_uring) {
        _ = try ring.fsync(1, file.handle, 0);
        _ = try ring.submit_and_wait(1);
        _ = try ring.copy_cqe();
    } else {
        try file.sync();
    }
    const dt_ms: f64 = @as(f64, @floatFromInt(timer.read())) / 1_000_000.0;
    const stdout = std.io.getStdOut().writer();
    try stdout.print("{d:.6}\n0x{x:0>16}\n", .{ dt_ms, chk });
}
