const std = @import("std");

pub fn main() !void {
    var n: usize = 11;
    var args = std.process.args();
    _ = args.next();
    if (args.next()) |a| {
        n = try std.fmt.parseInt(usize, a, 10);
    } else if (std.posix.getenv("GLOBAL_FK_N")) |e| {
        n = try std.fmt.parseInt(usize, e, 10);
    }

    var perm: [32]usize = undefined;
    var perm1: [32]usize = undefined;
    var count: [32]usize = undefined;
    for (0..n) |i| perm1[i] = i;

    var r: usize = n;
    var max_flips: i32 = 0;
    var checksum: i32 = 0;
    var perm_count: usize = 0;

    const stdout = std.io.getStdOut().writer();
    while (true) {
        while (r != 1) {
            count[r - 1] = r;
            r -= 1;
        }
        for (0..n) |i| perm[i] = perm1[i];

        var flips: i32 = 0;
        while (perm[0] != 0) {
            const k = perm[0];
            const k2 = (k + 1) >> 1;
            for (0..k2) |i| {
                const tmp = perm[i];
                perm[i] = perm[k - i];
                perm[k - i] = tmp;
            }
            flips += 1;
        }
        if (flips > max_flips) max_flips = flips;
        if ((perm_count & 1) == 0) checksum += flips else checksum -= flips;

        while (true) {
            if (r == n) {
                try stdout.print("{d}\nPfannkuchen({d}) = {d}\n", .{ checksum, n, max_flips });
                return;
            }
            const perm0 = perm1[0];
            var i: usize = 0;
            while (i < r) {
                const j = i + 1;
                perm1[i] = perm1[j];
                i = j;
            }
            perm1[r] = perm0;
            count[r] -= 1;
            if (count[r] > 0) break;
            r += 1;
        }
        perm_count += 1;
    }
}
