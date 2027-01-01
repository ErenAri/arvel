export fn sum_i32(p: [*]align(1) const i32, n: i64) i64 {
    var sum: i64 = 0;
    for (0..@as(usize, @intCast(n))) |i| sum += p[i];
    return sum;
}
