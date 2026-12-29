#[no_mangle]
pub unsafe extern "C" fn sum_i32(p: *const i32, n: i64) -> i64 {
    let mut s = 0i64;
    for i in 0..n {
        s += p.add(i as usize).read_unaligned() as i64;
    }
    s
}
