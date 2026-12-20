const std = @import("std");

const Node = struct {
    left: ?*Node,
    right: ?*Node,
};

fn makeTree(alloc: std.mem.Allocator, depth: i32) !*Node {
    const n = try alloc.create(Node);
    if (depth > 0) {
        n.left = try makeTree(alloc, depth - 1);
        n.right = try makeTree(alloc, depth - 1);
    } else {
        n.left = null;
        n.right = null;
    }
    return n;
}

fn checkTree(n: *const Node) i64 {
    if (n.left) |l| {
        return 1 + checkTree(l) + checkTree(n.right.?);
    }
    return 1;
}

pub fn main() !void {
    const gpa = std.heap.c_allocator;
    var n: i32 = 19;
    var args = std.process.args();
    _ = args.next();
    if (args.next()) |a| {
        n = try std.fmt.parseInt(i32, a, 10);
    } else if (std.posix.getenv("GLOBAL_BT_N")) |e| {
        n = try std.fmt.parseInt(i32, e, 10);
    }

    const min_depth: i32 = 4;
    const max_depth: i32 = if (min_depth + 2 > n) min_depth + 2 else n;
    const stretch_depth: i32 = max_depth + 1;

    const stdout = std.io.getStdOut().writer();
    {
        var arena = std.heap.ArenaAllocator.init(gpa);
        defer arena.deinit();
        const stretch = try makeTree(arena.allocator(), stretch_depth);
        try stdout.print("stretch tree of depth {d}\t check: {d}\n", .{ stretch_depth, checkTree(stretch) });
    }

    var long_arena = std.heap.ArenaAllocator.init(gpa);
    defer long_arena.deinit();
    const long_lived = try makeTree(long_arena.allocator(), max_depth);

    var depth: i32 = min_depth;
    while (depth <= max_depth) : (depth += 2) {
        const shift: u5 = @intCast(max_depth - depth + min_depth);
        const iterations: i32 = @as(i32, 1) << shift;
        var check: i64 = 0;
        var i: i32 = 0;
        while (i < iterations) : (i += 1) {
            var arena = std.heap.ArenaAllocator.init(gpa);
            const t = try makeTree(arena.allocator(), depth);
            check += checkTree(t);
            arena.deinit();
        }
        try stdout.print("{d}\t trees of depth {d}\t check: {d}\n", .{ iterations, depth, check });
    }

    try stdout.print("long lived tree of depth {d}\t check: {d}\n", .{ max_depth, checkTree(long_lived) });
}
