const std = @import("std");
const builtin = @import("builtin");

fn readEnvI64(alloc: std.mem.Allocator, key: []const u8, def_v: i64) i64 {
    const val = std.process.getEnvVarOwned(alloc, key) catch return def_v;
    defer alloc.free(val);
    const parsed = std.fmt.parseInt(i64, val, 10) catch return def_v;
    return if (parsed > 0) parsed else def_v;
}

inline fn walCrc(magic: i64, ok: i64, val: i64) i64 {
    const u: u64 = @bitCast(magic ^ ok ^ val);
    return @bitCast(u *% 7046029254386353131);
}

const CAP: usize = 32768;
const MASK: usize = CAP - 1;

const KvTable = struct {
    keys: []i64,
    vals: []i64,
    states: []u8,

    fn put(self: *KvTable, key: i64, val: i64) void {
        const uk: u64 = @bitCast(key);
        var slot: usize = @intCast((uk *% 7046029254386353131) & MASK);
        for (0..CAP) |_| {
            if (self.states[slot] == 0 or self.keys[slot] == key) {
                self.keys[slot] = key;
                self.vals[slot] = val;
                self.states[slot] = 1;
                return;
            }
            slot = (slot + 1) & MASK;
        }
    }
    fn del(self: *KvTable, key: i64) void {
        const uk: u64 = @bitCast(key);
        var slot: usize = @intCast((uk *% 7046029254386353131) & MASK);
        for (0..CAP) |_| {
            if (self.states[slot] == 0) return;
            if (self.states[slot] == 1 and self.keys[slot] == key) {
                self.states[slot] = 2;
                return;
            }
            slot = (slot + 1) & MASK;
        }
    }
    fn get(self: *const KvTable, key: i64) i64 {
        const uk: u64 = @bitCast(key);
        var slot: usize = @intCast((uk *% 7046029254386353131) & MASK);
        for (0..CAP) |_| {
            if (self.states[slot] == 0) return 0;
            if (self.states[slot] == 1 and self.keys[slot] == key) return self.vals[slot];
            slot = (slot + 1) & MASK;
        }
        return 0;
    }
};

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    const batches = readEnvI64(alloc, "V7_WAL_BATCHES", 64);
    const batch_size = readEnvI64(alloc, "V7_WAL_BSIZE", 256);
    const lookups = readEnvI64(alloc, "V7_WAL_LOOKUPS", 100000);
    const preinit = readEnvI64(alloc, "V7_WAL_PREINIT", 0);
    const magic: i64 = 4706902966564560945;
    const buf_bytes: usize = @intCast(batch_size * 32);

    const buf = try alloc.alloc(u8, buf_bytes);
    defer alloc.free(buf);
    const path = "v7_bench_zig.wal";

    var timer = try std.time.Timer.start();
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
    if (preinit != 0) timer.reset();

    var b: i64 = 0;
    while (b < batches) : (b += 1) {
        var r: i64 = 0;
        while (r < batch_size) : (r += 1) {
            const seq = b * batch_size + r;
            const key = (seq * 2654435761) & 8191;
            const op: i64 = if (@rem(seq, 10) == 9) 2 else 1;
            const ok = (op * 72057594037927936) | key;
            const val = seq * 131 + 17;
            const crc = walCrc(magic, ok, val);
            const off: usize = @intCast(r * 32);
            std.mem.writeInt(i64, buf[off..][0..8], magic, .little);
            std.mem.writeInt(i64, buf[off + 8 ..][0..8], ok, .little);
            std.mem.writeInt(i64, buf[off + 16 ..][0..8], val, .little);
            std.mem.writeInt(i64, buf[off + 24 ..][0..8], crc, .little);
        }
        const foff: u64 = @intCast(b * @as(i64, @intCast(buf_bytes)));
        if (builtin.os.tag == .linux and use_uring) {
            const wsqe = try ring.write(1, file.handle, buf, foff);
            wsqe.flags |= std.os.linux.IOSQE_IO_LINK;
            _ = try ring.fsync(2, file.handle, 0);
            _ = try ring.submit_and_wait(2);
            _ = try ring.copy_cqe();
            _ = try ring.copy_cqe();
        } else {
            try file.pwriteAll(buf, foff);
            try file.sync();
        }
    }

    var kv = KvTable{
        .keys = try alloc.alloc(i64, CAP),
        .vals = try alloc.alloc(i64, CAP),
        .states = try alloc.alloc(u8, CAP),
    };
    defer alloc.free(kv.keys);
    defer alloc.free(kv.vals);
    defer alloc.free(kv.states);
    @memset(kv.keys, 0);
    @memset(kv.vals, 0);
    @memset(kv.states, 0);

    b = 0;
    while (b < batches) : (b += 1) {
        const foff: u64 = @intCast(b * @as(i64, @intCast(buf_bytes)));
        var got: usize = 0;
        if (builtin.os.tag == .linux and use_uring) {
            _ = try ring.read(3, file.handle, .{ .buffer = buf }, foff);
            _ = try ring.submit_and_wait(1);
            const cqe = try ring.copy_cqe();
            got = if (cqe.res > 0) @intCast(cqe.res) else 0;
        } else {
            got = try file.preadAll(buf, foff);
        }
        var off: usize = 0;
        while (off + 32 <= got) : (off += 32) {
            const m = std.mem.readInt(i64, buf[off..][0..8], .little);
            const ok = std.mem.readInt(i64, buf[off + 8 ..][0..8], .little);
            const v = std.mem.readInt(i64, buf[off + 16 ..][0..8], .little);
            const c = std.mem.readInt(i64, buf[off + 24 ..][0..8], .little);
            if (m != magic or c != walCrc(m, ok, v)) break;
            const op = @divTrunc(ok, 72057594037927936);
            const key = ok & 72057594037927935;
            if (op == 1) kv.put(key, v) else if (op == 2) kv.del(key);
        }
    }

    var chk: u64 = 0;
    var l: i64 = 0;
    while (l < lookups) : (l += 1) {
        const key = (l * 2654435761) & 8191;
        chk +%= @bitCast(kv.get(key));
    }
    const dt_ms: f64 = @as(f64, @floatFromInt(timer.read())) / 1_000_000.0;
    const stdout = std.io.getStdOut().writer();
    try stdout.print("{d:.6}\n0x{x:0>16}\n", .{ dt_ms, chk });
}
