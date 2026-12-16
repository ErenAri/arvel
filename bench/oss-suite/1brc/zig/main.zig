const std = @import("std");

const TABLE_CAP: usize = 2048;
const TABLE_MASK: usize = TABLE_CAP - 1;

const Slot = struct {
    hash: u64 = 0,
    name_off: u32 = 0,
    name_len: u32 = 0,
    min_v: i64 = 10000,
    max_v: i64 = -10000,
    sum: i64 = 0,
    count: i64 = 0,
};

const Table = struct {
    slots: [TABLE_CAP]Slot,
    names: std.ArrayListUnmanaged(u8),
    alloc: std.mem.Allocator,

    fn init(alloc: std.mem.Allocator) Table {
        return .{
            .slots = [_]Slot{.{}} ** TABLE_CAP,
            .names = .{},
            .alloc = alloc,
        };
    }

    fn deinit(self: *Table) void {
        self.names.deinit(self.alloc);
    }

    fn record(self: *Table, name: []const u8, h: u64, temp: i64) !void {
        var idx: usize = @as(usize, @truncate(h)) & TABLE_MASK;
        while (true) {
            const s = &self.slots[idx];
            if (s.count == 0) {
                s.hash = h;
                s.name_off = @intCast(self.names.items.len);
                s.name_len = @intCast(name.len);
                try self.names.appendSlice(self.alloc, name);
                s.min_v = temp;
                s.max_v = temp;
                s.sum = temp;
                s.count = 1;
                return;
            }
            if (s.hash == h and s.name_len == name.len) {
                const off: usize = s.name_off;
                if (std.mem.eql(u8, self.names.items[off .. off + name.len], name)) {
                    if (temp < s.min_v) s.min_v = temp;
                    if (temp > s.max_v) s.max_v = temp;
                    s.sum += temp;
                    s.count += 1;
                    return;
                }
            }
            idx = (idx + 1) & TABLE_MASK;
        }
    }

    fn mergeFrom(self: *Table, other: *const Table) !void {
        for (&other.slots) |*os| {
            if (os.count == 0) continue;
            const name = other.names.items[os.name_off .. os.name_off + os.name_len];
            var idx: usize = @as(usize, @truncate(os.hash)) & TABLE_MASK;
            while (true) {
                const s = &self.slots[idx];
                if (s.count == 0) {
                    s.* = os.*;
                    s.name_off = @intCast(self.names.items.len);
                    try self.names.appendSlice(self.alloc, name);
                    break;
                }
                if (s.hash == os.hash and s.name_len == os.name_len) {
                    const off: usize = s.name_off;
                    if (std.mem.eql(u8, self.names.items[off .. off + name.len], name)) {
                        if (os.min_v < s.min_v) s.min_v = os.min_v;
                        if (os.max_v > s.max_v) s.max_v = os.max_v;
                        s.sum += os.sum;
                        s.count += os.count;
                        break;
                    }
                }
                idx = (idx + 1) & TABLE_MASK;
            }
        }
    }
};

fn parseChunk(data: []const u8, tbl: *Table) void {
    var i: usize = 0;
    const len = data.len;
    while (i < len) {
        const start = i;
        var h: u64 = 1469598103934665603;
        while (i < len and data[i] != ';') : (i += 1) {
            h = (h ^ data[i]) *% 1099511628211;
        }
        const end = i;
        if (i >= len) break;
        i += 1; // ';'
        var neg: i64 = 1;
        if (data[i] == '-') {
            neg = -1;
            i += 1;
        }
        var val: i64 = 0;
        if (data[i + 1] == '.') {
            val = @as(i64, data[i] - '0') * 10 + @as(i64, data[i + 2] - '0');
            i += 3;
        } else {
            val = @as(i64, data[i] - '0') * 100 + @as(i64, data[i + 1] - '0') * 10 + @as(i64, data[i + 3] - '0');
            i += 4;
        }
        if (i < len and data[i] == '\r') i += 1;
        if (i < len and data[i] == '\n') i += 1;
        tbl.record(data[start..end], h, val * neg) catch unreachable;
    }
}

fn roundMean(sum: i64, count: i64) i64 {
    if (sum >= 0) return @divTrunc(sum * 2 + count, 2 * count);
    return -@divTrunc((-sum) * 2 + count - 1, 2 * count);
}

fn fmtTenths(out: *std.ArrayListUnmanaged(u8), alloc: std.mem.Allocator, v_in: i64) !void {
    var v = v_in;
    if (v < 0) {
        try out.append(alloc, '-');
        v = -v;
    }
    var buf: [32]u8 = undefined;
    const s = std.fmt.bufPrint(&buf, "{d}.{d}", .{ @divTrunc(v, 10), @rem(v, 10) }) catch unreachable;
    try out.appendSlice(alloc, s);
}

const OutRow = struct {
    name: []const u8,
    mn: i64,
    mean: i64,
    mx: i64,
};

fn rowLess(_: void, a: OutRow, b: OutRow) bool {
    return std.mem.order(u8, a.name, b.name) == .lt;
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    const args = try std.process.argsAlloc(alloc);
    defer std.process.argsFree(alloc, args);
    const path = if (args.len > 1) args[1] else (std.posix.getenv("OSS_1BRC_FILE") orelse return error.MissingInput);

    const file = try std.fs.cwd().openFile(path, .{});
    defer file.close();
    const stat = try file.stat();
    const buf = try file.readToEndAlloc(alloc, stat.size + 16);
    defer alloc.free(buf);
    const sz = buf.len;

    const cpu = std.Thread.getCpuCount() catch 4;
    const nthreads: usize = if (sz < 65536) 1 else @min(cpu, 8);
    var bounds: [9]usize = undefined;
    bounds[0] = 0;
    bounds[nthreads] = sz;
    var t: usize = 1;
    while (t < nthreads) : (t += 1) {
        var pos = (sz * t) / nthreads;
        while (pos < sz and buf[pos] != '\n') : (pos += 1) {}
        if (pos < sz) pos += 1;
        bounds[t] = pos;
    }

    var tables: [8]Table = undefined;
    var threads: [8]std.Thread = undefined;
    for (0..nthreads) |ti| {
        tables[ti] = Table.init(alloc);
        threads[ti] = try std.Thread.spawn(.{}, parseChunk, .{ buf[bounds[ti]..bounds[ti + 1]], &tables[ti] });
    }
    for (0..nthreads) |ti| threads[ti].join();

    var merged = Table.init(alloc);
    defer merged.deinit();
    for (0..nthreads) |ti| {
        try merged.mergeFrom(&tables[ti]);
        tables[ti].deinit();
    }

    var rows: std.ArrayListUnmanaged(OutRow) = .{};
    defer rows.deinit(alloc);
    for (&merged.slots) |*s| {
        if (s.count == 0) continue;
        try rows.append(alloc, .{
            .name = merged.names.items[s.name_off .. s.name_off + s.name_len],
            .mn = s.min_v,
            .mean = roundMean(s.sum, s.count),
            .mx = s.max_v,
        });
    }
    std.mem.sort(OutRow, rows.items, {}, rowLess);

    var out: std.ArrayListUnmanaged(u8) = .{};
    defer out.deinit(alloc);
    try out.append(alloc, '{');
    for (rows.items, 0..) |r, idx| {
        if (idx > 0) try out.appendSlice(alloc, ", ");
        try out.appendSlice(alloc, r.name);
        try out.append(alloc, '=');
        try fmtTenths(&out, alloc, r.mn);
        try out.append(alloc, '/');
        try fmtTenths(&out, alloc, r.mean);
        try out.append(alloc, '/');
        try fmtTenths(&out, alloc, r.mx);
    }
    try out.appendSlice(alloc, "}\n");
    try std.fs.File.stdout().writeAll(out.items);
}
