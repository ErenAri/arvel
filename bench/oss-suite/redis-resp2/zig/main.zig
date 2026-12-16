const std = @import("std");

const Store = struct {
    mu: std.Thread.Mutex = .{},
    map: std.StringHashMap([]u8),
    alloc: std.mem.Allocator,
    stop: std.atomic.Value(bool) = std.atomic.Value(bool).init(false),
    listen_fd: std.posix.fd_t = -1,

    fn init(alloc: std.mem.Allocator) Store {
        return .{ .map = std.StringHashMap([]u8).init(alloc), .alloc = alloc };
    }

    fn deinit(self: *Store) void {
        var it = self.map.iterator();
        while (it.next()) |e| {
            self.alloc.free(e.key_ptr.*);
            self.alloc.free(e.value_ptr.*);
        }
        self.map.deinit();
    }
};

fn findCrlf(buf: []const u8, start: usize) ?usize {
    var i = start;
    while (i + 1 < buf.len) : (i += 1) {
        if (buf[i] == '\r' and buf[i + 1] == '\n') return i;
    }
    return null;
}

const WorkerCtx = struct {
    fd: std.posix.fd_t,
    store: *Store,
};

fn handleClient(ctx: WorkerCtx) void {
    const fd = ctx.fd;
    defer std.posix.close(fd);
    const alloc = ctx.store.alloc;
    const one: c_int = 1;
    _ = std.posix.setsockopt(fd, std.posix.IPPROTO.TCP, std.posix.TCP.NODELAY, std.mem.asBytes(&one)) catch {};

    var inbuf = std.ArrayList(u8).init(alloc);
    defer inbuf.deinit();
    var outbuf = std.ArrayList(u8).init(alloc);
    defer outbuf.deinit();
    var tmp: [16384]u8 = undefined;

    while (true) {
        const n = std.posix.recv(fd, &tmp, 0) catch break;
        if (n == 0) break;
        inbuf.appendSlice(tmp[0..n]) catch break;
        outbuf.clearRetainingCapacity();

        var pos: usize = 0;
        var do_shutdown = false;
        while (pos < inbuf.items.len) {
            if (inbuf.items[pos] != '*') break;
            const crlf = findCrlf(inbuf.items, pos) orelse break;
            const nargs = std.fmt.parseInt(usize, inbuf.items[pos + 1 .. crlf], 10) catch 0;
            var cur = crlf + 2;
            var args: [4][]const u8 = .{ "", "", "", "" };
            var complete = true;
            for (0..nargs) |i| {
                if (cur >= inbuf.items.len or inbuf.items[cur] != '$') {
                    complete = false;
                    break;
                }
                const lend = findCrlf(inbuf.items, cur) orelse {
                    complete = false;
                    break;
                };
                const blen = std.fmt.parseInt(usize, inbuf.items[cur + 1 .. lend], 10) catch 0;
                cur = lend + 2;
                if (cur + blen + 2 > inbuf.items.len) {
                    complete = false;
                    break;
                }
                if (i < 4) args[i] = inbuf.items[cur .. cur + blen];
                cur += blen + 2;
            }
            if (!complete) break;
            pos = cur;

            if (nargs >= 1) {
                const cmd = args[0];
                if (std.mem.eql(u8, cmd, "PING")) {
                    outbuf.appendSlice("+PONG\r\n") catch break;
                } else if (std.mem.eql(u8, cmd, "SET") and nargs >= 3) {
                    ctx.store.mu.lock();
                    const gop = ctx.store.map.getOrPut(args[1]) catch {
                        ctx.store.mu.unlock();
                        break;
                    };
                    if (gop.found_existing) {
                        alloc.free(gop.value_ptr.*);
                        gop.value_ptr.* = alloc.dupe(u8, args[2]) catch {
                            ctx.store.mu.unlock();
                            break;
                        };
                    } else {
                        gop.key_ptr.* = alloc.dupe(u8, args[1]) catch {
                            ctx.store.mu.unlock();
                            break;
                        };
                        gop.value_ptr.* = alloc.dupe(u8, args[2]) catch {
                            ctx.store.mu.unlock();
                            break;
                        };
                    }
                    ctx.store.mu.unlock();
                    outbuf.appendSlice("+OK\r\n") catch break;
                } else if (std.mem.eql(u8, cmd, "GET") and nargs >= 2) {
                    ctx.store.mu.lock();
                    const maybe = ctx.store.map.get(args[1]);
                    if (maybe) |val| {
                        var hdr: [64]u8 = undefined;
                        const h = std.fmt.bufPrint(&hdr, "${d}\r\n", .{val.len}) catch "";
                        outbuf.appendSlice(h) catch {};
                        outbuf.appendSlice(val) catch {};
                        outbuf.appendSlice("\r\n") catch {};
                    } else {
                        outbuf.appendSlice("$-1\r\n") catch {};
                    }
                    ctx.store.mu.unlock();
                } else if (std.mem.eql(u8, cmd, "DEL") and nargs >= 2) {
                    ctx.store.mu.lock();
                    const kv = ctx.store.map.fetchRemove(args[1]);
                    if (kv) |e| {
                        alloc.free(e.key);
                        alloc.free(e.value);
                    }
                    ctx.store.mu.unlock();
                    outbuf.appendSlice(if (kv != null) ":1\r\n" else ":0\r\n") catch break;
                } else if (std.mem.eql(u8, cmd, "INCR") and nargs >= 2) {
                    ctx.store.mu.lock();
                    const cur_v: i64 = if (ctx.store.map.get(args[1])) |s| (std.fmt.parseInt(i64, s, 10) catch 0) else 0;
                    const nv = cur_v + 1;
                    var nbuf: [32]u8 = undefined;
                    const nstr = std.fmt.bufPrint(&nbuf, "{d}", .{nv}) catch "0";
                    const gop = ctx.store.map.getOrPut(args[1]) catch {
                        ctx.store.mu.unlock();
                        break;
                    };
                    if (gop.found_existing) {
                        alloc.free(gop.value_ptr.*);
                        gop.value_ptr.* = alloc.dupe(u8, nstr) catch {
                            ctx.store.mu.unlock();
                            break;
                        };
                    } else {
                        gop.key_ptr.* = alloc.dupe(u8, args[1]) catch {
                            ctx.store.mu.unlock();
                            break;
                        };
                        gop.value_ptr.* = alloc.dupe(u8, nstr) catch {
                            ctx.store.mu.unlock();
                            break;
                        };
                    }
                    ctx.store.mu.unlock();
                    var rbuf: [48]u8 = undefined;
                    const r = std.fmt.bufPrint(&rbuf, ":{d}\r\n", .{nv}) catch ":0\r\n";
                    outbuf.appendSlice(r) catch break;
                } else if (std.mem.eql(u8, cmd, "SHUTDOWN") or std.mem.eql(u8, cmd, "QUIT")) {
                    outbuf.appendSlice("+OK\r\n") catch break;
                    do_shutdown = true;
                } else {
                    outbuf.appendSlice("-ERR unknown\r\n") catch break;
                }
            }
        }
        if (pos > 0) {
            const rem = inbuf.items.len - pos;
            if (rem > 0) std.mem.copyForwards(u8, inbuf.items[0..rem], inbuf.items[pos..]);
            inbuf.items.len = rem;
        }
        if (outbuf.items.len > 0) {
            var sent: usize = 0;
            while (sent < outbuf.items.len) {
                const w = std.posix.send(fd, outbuf.items[sent..], 0) catch break;
                if (w == 0) break;
                sent += w;
            }
        }
        if (do_shutdown) {
            ctx.store.stop.store(true, .seq_cst);
            if (ctx.store.listen_fd >= 0) {
                _ = std.posix.shutdown(ctx.store.listen_fd, .both) catch {};
            }
            break;
        }
    }
}

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    const args = try std.process.argsAlloc(alloc);
    defer std.process.argsFree(alloc, args);
    const port: u16 = if (args.len > 1)
        (std.fmt.parseInt(u16, args[1], 10) catch 16379)
    else if (std.posix.getenv("OSS_RESP2_PORT")) |s|
        (std.fmt.parseInt(u16, s, 10) catch 16379)
    else
        16379;

    var addr = try std.net.Address.parseIp4("127.0.0.1", port);
    const lfd = try std.posix.socket(std.posix.AF.INET, std.posix.SOCK.STREAM, 0);
    const one: c_int = 1;
    try std.posix.setsockopt(lfd, std.posix.SOL.SOCKET, std.posix.SO.REUSEADDR, std.mem.asBytes(&one));
    try std.posix.bind(lfd, &addr.any, addr.getOsSockLen());
    try std.posix.listen(lfd, 128);
    var slen: std.posix.socklen_t = addr.getOsSockLen();
    try std.posix.getsockname(lfd, &addr.any, &slen);
    const actual_port = addr.getPort();

    var store = Store.init(alloc);
    defer store.deinit();
    store.listen_fd = lfd;

    var rbuf: [64]u8 = undefined;
    const rline = std.fmt.bufPrint(&rbuf, "RESP2_READY port={d}\n", .{actual_port}) catch unreachable;
    try std.io.getStdOut().writeAll(rline);

    var threads = std.ArrayList(std.Thread).init(alloc);
    defer threads.deinit();

    while (!store.stop.load(.seq_cst)) {
        const cfd = std.posix.accept(lfd, null, null, 0) catch break;
        const t = std.Thread.spawn(.{}, handleClient, .{WorkerCtx{ .fd = cfd, .store = &store }}) catch {
            std.posix.close(cfd);
            continue;
        };
        try threads.append(t);
    }
    for (threads.items) |t| t.join();
    std.posix.close(lfd);
    try std.io.getStdOut().writeAll("RESP2_DONE open_sockets=0\n");
}
