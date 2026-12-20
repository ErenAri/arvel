const std = @import("std");

const Instr = struct {
    op: u8,
    arg: usize,
};

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    var path_slice: ?[]const u8 = null;
    var args = std.process.args();
    _ = args.next();
    if (args.next()) |a| {
        path_slice = a;
    } else if (std.posix.getenv("GLOBAL_BF_FILE")) |e| {
        path_slice = e;
    }
    const path = path_slice orelse return error.MissingArg;

    const src = try std.fs.cwd().readFileAlloc(alloc, path, 16 * 1024 * 1024);
    defer alloc.free(src);

    var code = std.ArrayList(Instr).init(alloc);
    defer code.deinit();
    var stack = std.ArrayList(usize).init(alloc);
    defer stack.deinit();

    for (src) |c| {
        switch (c) {
            '+', '-', '>', '<', '.', ',' => try code.append(.{ .op = c, .arg = 0 }),
            '[' => {
                try stack.append(code.items.len);
                try code.append(.{ .op = '[', .arg = 0 });
            },
            ']' => {
                const open = stack.pop().?;
                const close = code.items.len;
                code.items[open].arg = close;
                try code.append(.{ .op = ']', .arg = open });
            },
            else => {},
        }
    }

    const tape = try alloc.alloc(u8, 65536);
    defer alloc.free(tape);
    @memset(tape, 0);

    var out = std.ArrayList(u8).init(alloc);
    defer out.deinit();

    var ptr: usize = 0;
    var pc: usize = 0;
    const items = code.items;
    while (pc < items.len) {
        const ins = items[pc];
        switch (ins.op) {
            '+' => tape[ptr] +%= 1,
            '-' => tape[ptr] -%= 1,
            '>' => ptr += 1,
            '<' => ptr -= 1,
            '.' => try out.append(tape[ptr]),
            ',' => tape[ptr] = 0,
            '[' => if (tape[ptr] == 0) {
                pc = ins.arg;
            },
            ']' => if (tape[ptr] != 0) {
                pc = ins.arg;
            },
            else => {},
        }
        pc += 1;
    }
    try std.io.getStdOut().writer().writeAll(out.items);
}
