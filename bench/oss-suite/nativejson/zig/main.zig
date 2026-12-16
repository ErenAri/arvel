const std = @import("std");

const MASK48: u64 = 0xFFFF_FFFF_FFFF;
const MASK47: u64 = 0x7FFF_FFFF_FFFF;
const NEG_XOR: u64 = 0x5555_5555_5555;

const TAG_NULL: i64 = 1;
const TAG_BOOL: i64 = 2;
const TAG_NUM: i64 = 3;
const TAG_STR: i64 = 4;
const TAG_ARR: i64 = 5;
const TAG_OBJ: i64 = 6;
const TAG_MEMBER: i64 = 7;

const JsonNode = struct {
    tag: i64,
    payload: i64,
    first_child: i64,
    next_sibling: i64,
};

const Parser = struct {
    buf: []const u8,
    pos: usize,
    err: bool,
    arena: std.ArrayList(JsonNode),

    fn init(alloc: std.mem.Allocator, buf: []const u8) !Parser {
        var arena = try std.ArrayList(JsonNode).initCapacity(alloc, buf.len / 6 + 64);
        try arena.append(.{ .tag = 0, .payload = 0, .first_child = 0, .next_sibling = 0 });
        return .{ .buf = buf, .pos = 0, .err = false, .arena = arena };
    }

    fn deinit(self: *Parser) void {
        self.arena.deinit();
    }

    fn allocNode(self: *Parser, tag: i64, payload: i64, fc: i64, ns: i64) !i64 {
        const id: i64 = @intCast(self.arena.items.len);
        try self.arena.append(.{ .tag = tag, .payload = payload, .first_child = fc, .next_sibling = ns });
        return id;
    }

    inline fn skipWs(self: *Parser) void {
        while (self.pos < self.buf.len) {
            switch (self.buf[self.pos]) {
                ' ', '\n', '\r', '\t' => self.pos += 1,
                else => break,
            }
        }
    }

    inline fn isHex(c: u8) bool {
        return (c >= '0' and c <= '9') or (c >= 'a' and c <= 'f') or (c >= 'A' and c <= 'F');
    }

    fn parseStrHash(self: *Parser) u64 {
        if (self.pos >= self.buf.len or self.buf[self.pos] != '"') {
            self.err = true;
            return 0;
        }
        self.pos += 1;
        var h: u64 = 2166136261;
        var slen: u64 = 0;
        while (self.pos < self.buf.len) {
            const c = self.buf[self.pos];
            if (c == '"') {
                self.pos += 1;
                return (h ^ ((slen *% 1315423911) & MASK48)) & MASK48;
            }
            if (c == '\\') {
                self.pos += 1;
                if (self.pos >= self.buf.len) { self.err = true; return 0; }
                const e = self.buf[self.pos];
                self.pos += 1;
                if (e == 'u') {
                    if (self.pos + 4 > self.buf.len) { self.err = true; return 0; }
                    for (0..4) |_| {
                        const hx = self.buf[self.pos];
                        self.pos += 1;
                        if (!isHex(hx)) { self.err = true; return 0; }
                        h = ((h ^ @as(u64, hx)) *% 16777619) & MASK48;
                        slen += 1;
                    }
                } else if (e == '"' or e == '\\' or e == '/' or e == 'b' or e == 'f' or e == 'n' or e == 'r' or e == 't') {
                    h = ((h ^ @as(u64, e)) *% 16777619) & MASK48;
                    slen += 1;
                } else {
                    self.err = true;
                    return 0;
                }
            } else if (c < 32) {
                self.err = true;
                return 0;
            } else {
                h = ((h ^ @as(u64, c)) *% 16777619) & MASK48;
                slen += 1;
                self.pos += 1;
            }
        }
        self.err = true;
        return 0;
    }

    fn parseValue(self: *Parser) !i64 {
        self.skipWs();
        if (self.pos >= self.buf.len or self.err) { self.err = true; return 0; }
        const c = self.buf[self.pos];
        if (c == '{') {
            self.pos += 1;
            self.skipWs();
            if (self.pos < self.buf.len and self.buf[self.pos] == '}') {
                self.pos += 1;
                return try self.allocNode(TAG_OBJ, 0, 0, 0);
            }
            var first: i64 = 0;
            var last: i64 = 0;
            while (!self.err) {
                self.skipWs();
                const kh = self.parseStrHash();
                if (self.err) return 0;
                self.skipWs();
                if (self.pos >= self.buf.len or self.buf[self.pos] != ':') { self.err = true; return 0; }
                self.pos += 1;
                const val_h = try self.parseValue();
                if (self.err) return 0;
                const mem_h = try self.allocNode(TAG_MEMBER, @intCast(kh), val_h, 0);
                if (first == 0) { first = mem_h; } else { self.arena.items[@intCast(last)].next_sibling = mem_h; }
                last = mem_h;
                self.skipWs();
                if (self.pos < self.buf.len and self.buf[self.pos] == ',') { self.pos += 1; continue; }
                if (self.pos < self.buf.len and self.buf[self.pos] == '}') { self.pos += 1; break; }
                self.err = true;
                return 0;
            }
            return try self.allocNode(TAG_OBJ, 0, first, 0);
        }
        if (c == '[') {
            self.pos += 1;
            self.skipWs();
            if (self.pos < self.buf.len and self.buf[self.pos] == ']') {
                self.pos += 1;
                return try self.allocNode(TAG_ARR, 0, 0, 0);
            }
            var first: i64 = 0;
            var last: i64 = 0;
            while (!self.err) {
                const el_h = try self.parseValue();
                if (self.err) return 0;
                if (first == 0) { first = el_h; } else { self.arena.items[@intCast(last)].next_sibling = el_h; }
                last = el_h;
                self.skipWs();
                if (self.pos < self.buf.len and self.buf[self.pos] == ',') { self.pos += 1; continue; }
                if (self.pos < self.buf.len and self.buf[self.pos] == ']') { self.pos += 1; break; }
                self.err = true;
                return 0;
            }
            return try self.allocNode(TAG_ARR, 0, first, 0);
        }
        if (c == '"') {
            const sh = self.parseStrHash();
            if (self.err) return 0;
            return try self.allocNode(TAG_STR, @intCast(sh), 0, 0);
        }
        if (c == 't') {
            if (self.pos + 4 <= self.buf.len and std.mem.eql(u8, self.buf[self.pos .. self.pos + 4], "true")) {
                self.pos += 4;
                return try self.allocNode(TAG_BOOL, 1, 0, 0);
            }
            self.err = true;
            return 0;
        }
        if (c == 'f') {
            if (self.pos + 5 <= self.buf.len and std.mem.eql(u8, self.buf[self.pos .. self.pos + 5], "false")) {
                self.pos += 5;
                return try self.allocNode(TAG_BOOL, 0, 0, 0);
            }
            self.err = true;
            return 0;
        }
        if (c == 'n') {
            if (self.pos + 4 <= self.buf.len and std.mem.eql(u8, self.buf[self.pos .. self.pos + 4], "null")) {
                self.pos += 4;
                return try self.allocNode(TAG_NULL, 0, 0, 0);
            }
            self.err = true;
            return 0;
        }
        var neg = false;
        if (c == '-') { neg = true; self.pos += 1; }
        if (self.pos >= self.buf.len or self.buf[self.pos] < '0' or self.buf[self.pos] > '9') {
            self.err = true;
            return 0;
        }
        var int_part: u64 = 0;
        while (self.pos < self.buf.len and self.buf[self.pos] >= '0' and self.buf[self.pos] <= '9') {
            int_part = ((int_part *% 10) +% @as(u64, self.buf[self.pos] - '0')) & MASK47;
            self.pos += 1;
        }
        var frac4: u64 = 0;
        if (self.pos < self.buf.len and self.buf[self.pos] == '.') {
            self.pos += 1;
            if (self.pos >= self.buf.len or self.buf[self.pos] < '0' or self.buf[self.pos] > '9') {
                self.err = true;
                return 0;
            }
            var fc: usize = 0;
            while (self.pos < self.buf.len and self.buf[self.pos] >= '0' and self.buf[self.pos] <= '9') {
                if (fc < 4) { frac4 = frac4 * 10 + @as(u64, self.buf[self.pos] - '0'); fc += 1; }
                self.pos += 1;
            }
            while (fc < 4) : (fc += 1) frac4 *= 10;
        }
        var has_exp = false;
        var exp_neg: u64 = 0;
        var exp_val: u64 = 0;
        if (self.pos < self.buf.len and (self.buf[self.pos] == 'e' or self.buf[self.pos] == 'E')) {
            has_exp = true;
            self.pos += 1;
            if (self.pos < self.buf.len and (self.buf[self.pos] == '+' or self.buf[self.pos] == '-')) {
                if (self.buf[self.pos] == '-') exp_neg = 1;
                self.pos += 1;
            }
            if (self.pos >= self.buf.len or self.buf[self.pos] < '0' or self.buf[self.pos] > '9') {
                self.err = true;
                return 0;
            }
            while (self.pos < self.buf.len and self.buf[self.pos] >= '0' and self.buf[self.pos] <= '9') {
                exp_val = ((exp_val *% 10) +% @as(u64, self.buf[self.pos] - '0')) & 0xFFFF;
                self.pos += 1;
            }
        }
        var q: u64 = ((int_part *% 10000) +% frac4) & MASK48;
        if (neg) q = (q ^ NEG_XOR) & MASK48;
        if (has_exp) q = (q ^ (((exp_val *% 131) +% exp_neg) & MASK48)) & MASK48;
        return try self.allocNode(TAG_NUM, @intCast(q), 0, 0);
    }
};

const Stats = struct {
    obj: i64 = 0, arr: i64 = 0, str: i64 = 0, num: i64 = 0, bl: i64 = 0, nl: i64 = 0, chk: u64 = 0,
};

fn queryDom(alloc: std.mem.Allocator, arena: []const JsonNode, root: i64) !Stats {
    var st = Stats{};
    var stack = try std.ArrayList(i64).initCapacity(alloc, 1024);
    defer stack.deinit();
    try stack.append(root);
    while (stack.items.len > 0) {
        const h = stack.pop().?;
        const n = arena[@intCast(h)];
        switch (n.tag) {
            TAG_OBJ => st.obj += 1,
            TAG_ARR => st.arr += 1,
            TAG_STR => st.str += 1,
            TAG_NUM => st.num += 1,
            TAG_BOOL => st.bl += 1,
            TAG_NULL => st.nl += 1,
            else => {},
        }
        const c = st.chk;
        const tag_u: u64 = @intCast(n.tag);
        const pay_u: u64 = @bitCast(n.payload);
        st.chk = (((c *% 31) +% (tag_u *% 7) +% pay_u) ^ (c >> 5)) & MASK48;
        if (n.next_sibling != 0) try stack.append(n.next_sibling);
        if (n.first_child != 0) try stack.append(n.first_child);
    }
    return st;
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    const args = try std.process.argsAlloc(alloc);
    defer std.process.argsFree(alloc, args);
    const path = if (args.len > 1) args[1] else (std.posix.getenv("OSS_JSON_FILE") orelse return error.MissingInput);
    const iters: usize = if (args.len > 2) (std.fmt.parseInt(usize, args[2], 10) catch 5) else if (std.posix.getenv("OSS_JSON_ITERS")) |s| (std.fmt.parseInt(usize, s, 10) catch 5) else 5;

    const file = try std.fs.cwd().openFile(path, .{});
    defer file.close();
    const stat = try file.stat();
    const data = try file.readToEndAlloc(alloc, stat.size + 16);
    defer alloc.free(data);

    var times = try alloc.alloc(f64, iters);
    defer alloc.free(times);
    var last = Stats{};
    for (0..iters) |it| {
        var timer = try std.time.Timer.start();
        var p = try Parser.init(alloc, data);
        defer p.deinit();
        const root = try p.parseValue();
        p.skipWs();
        if (p.err or p.pos != p.buf.len or root == 0) return error.InvalidJson;
        last = try queryDom(alloc, p.arena.items, root);
        times[it] = @as(f64, @floatFromInt(timer.read())) * 1e-6;
    }
    std.mem.sort(f64, times, {}, std.sort.asc(f64));
    const med = times[iters / 2];
    const mb_s = (@as(f64, @floatFromInt(data.len)) / (1024.0 * 1024.0)) / (med / 1000.0);
    var linebuf: [256]u8 = undefined;
    const line = std.fmt.bufPrint(&linebuf, "NATIVEJSON: bytes={d} obj={d} arr={d} str={d} num={d} bool={d} null={d} chk={x:0>12} ms={d:.2} mb_s={d:.2}\n", .{
        data.len, last.obj, last.arr, last.str, last.num, last.bl, last.nl, last.chk, med, mb_s,
    }) catch unreachable;
    try std.io.getStdOut().writeAll(line);
}
