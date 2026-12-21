use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::Instant;

fn read_env_i64(name: &str, def_v: i64) -> i64 {
    env::var(name)
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(def_v)
}

#[inline]
fn wal_crc(magic: i64, ok: i64, val: i64) -> i64 {
    ((magic ^ ok ^ val) as u64).wrapping_mul(7046029254386353131u64) as i64
}

struct KvTable {
    keys: Vec<i64>,
    vals: Vec<i64>,
    states: Vec<u8>,
}

impl KvTable {
    const CAP: usize = 32768;
    const MASK: usize = Self::CAP - 1;
    fn new() -> Self {
        Self {
            keys: vec![0; Self::CAP],
            vals: vec![0; Self::CAP],
            states: vec![0; Self::CAP],
        }
    }
    fn put(&mut self, key: i64, val: i64) {
        let mut slot = ((key as u64).wrapping_mul(7046029254386353131u64) as usize) & Self::MASK;
        for _ in 0..Self::CAP {
            if self.states[slot] == 0 || self.keys[slot] == key {
                self.keys[slot] = key;
                self.vals[slot] = val;
                self.states[slot] = 1;
                return;
            }
            slot = (slot + 1) & Self::MASK;
        }
    }
    fn del(&mut self, key: i64) {
        let mut slot = ((key as u64).wrapping_mul(7046029254386353131u64) as usize) & Self::MASK;
        for _ in 0..Self::CAP {
            if self.states[slot] == 0 {
                return;
            }
            if self.states[slot] == 1 && self.keys[slot] == key {
                self.states[slot] = 2;
                return;
            }
            slot = (slot + 1) & Self::MASK;
        }
    }
    fn get(&self, key: i64) -> i64 {
        let mut slot = ((key as u64).wrapping_mul(7046029254386353131u64) as usize) & Self::MASK;
        for _ in 0..Self::CAP {
            if self.states[slot] == 0 {
                return 0;
            }
            if self.states[slot] == 1 && self.keys[slot] == key {
                return self.vals[slot];
            }
            slot = (slot + 1) & Self::MASK;
        }
        0
    }
}

#[cfg(target_os = "linux")]
mod linux_uring {
    use std::os::fd::AsRawFd;
    use std::ptr;
    use std::sync::atomic::{fence, Ordering};

    const SYS_IO_URING_SETUP: i64 = 425;
    const SYS_IO_URING_ENTER: i64 = 426;
    const IORING_OFF_SQ_RING: i64 = 0;
    const IORING_OFF_CQ_RING: i64 = 0x8000000;
    const IORING_OFF_SQES: i64 = 0x10000000;
    const IORING_OP_FSYNC: u8 = 3;
    const IORING_OP_READ: u8 = 22;
    const IORING_OP_WRITE: u8 = 23;
    const IOSQE_IO_LINK: u8 = 1 << 2;
    const IORING_ENTER_GETEVENTS: u32 = 1;
    const PROT_READ_WRITE: i32 = 3;
    const MAP_SHARED_POPULATE: i32 = 0x01 | 0x08000;

    unsafe extern "C" {
        fn syscall(num: i64, ...) -> i64;
        fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
        fn munmap(addr: *mut u8, len: usize) -> i32;
        fn close(fd: i32) -> i32;
    }

    #[repr(C)]
    #[derive(Default)]
    struct SqRingOffsets {
        head: u32, tail: u32, ring_mask: u32, ring_entries: u32,
        flags: u32, dropped: u32, array: u32, resv1: u32, user_addr: u64,
    }
    #[repr(C)]
    #[derive(Default)]
    struct CqRingOffsets {
        head: u32, tail: u32, ring_mask: u32, ring_entries: u32,
        overflow: u32, cqes: u32, flags: u32, resv1: u32, user_addr: u64,
    }
    #[repr(C)]
    #[derive(Default)]
    struct IoUringParams {
        sq_entries: u32, cq_entries: u32, flags: u32, sq_thread_cpu: u32,
        sq_thread_idle: u32, features: u32, wq_fd: u32, resv: [u32; 3],
        sq_off: SqRingOffsets, cq_off: CqRingOffsets,
    }
    #[repr(C)]
    struct IoUringSqe {
        opcode: u8, flags: u8, ioprio: u16, fd: i32,
        off: u64, addr: u64, len: u32, op_flags: u32,
        user_data: u64, buf_index: u16, personality: u16, splice_fd: i32, pad: [u64; 2],
    }
    #[repr(C)]
    struct IoUringCqe {
        user_data: u64, res: i32, flags: u32,
    }

    pub struct DirectUring {
        ring_fd: i32,
        sq_ptr: *mut u8, sq_sz: usize,
        cq_ptr: *mut u8, cq_sz: usize,
        sqes: *mut IoUringSqe, sqes_sz: usize,
        sq_tail: *mut u32, sq_mask: *const u32, sq_array: *mut u32,
        cq_head: *mut u32, cq_mask: *const u32, cqes: *const IoUringCqe,
    }

    impl DirectUring {
        pub fn init(entries: u32) -> Option<Self> {
            let mut p = IoUringParams::default();
            let fd = unsafe { syscall(SYS_IO_URING_SETUP, entries as i64, &mut p as *mut IoUringParams) } as i32;
            if fd < 0 { return None; }
            let sq_sz = p.sq_off.array as usize + p.sq_entries as usize * 4;
            let cq_sz = p.cq_off.cqes as usize + p.cq_entries as usize * 16;
            let sqes_sz = p.sq_entries as usize * 64;
            unsafe {
                let sq_ptr = mmap(ptr::null_mut(), sq_sz, PROT_READ_WRITE, MAP_SHARED_POPULATE, fd, IORING_OFF_SQ_RING);
                let cq_ptr = mmap(ptr::null_mut(), cq_sz, PROT_READ_WRITE, MAP_SHARED_POPULATE, fd, IORING_OFF_CQ_RING);
                let sqes = mmap(ptr::null_mut(), sqes_sz, PROT_READ_WRITE, MAP_SHARED_POPULATE, fd, IORING_OFF_SQES) as *mut IoUringSqe;
                if sq_ptr as isize == -1 || cq_ptr as isize == -1 || sqes as isize == -1 {
                    close(fd);
                    return None;
                }
                Some(Self {
                    ring_fd: fd, sq_ptr, sq_sz, cq_ptr, cq_sz, sqes, sqes_sz,
                    sq_tail: sq_ptr.add(p.sq_off.tail as usize) as *mut u32,
                    sq_mask: sq_ptr.add(p.sq_off.ring_mask as usize) as *const u32,
                    sq_array: sq_ptr.add(p.sq_off.array as usize) as *mut u32,
                    cq_head: cq_ptr.add(p.cq_off.head as usize) as *mut u32,
                    cq_mask: cq_ptr.add(p.cq_off.ring_mask as usize) as *const u32,
                    cqes: cq_ptr.add(p.cq_off.cqes as usize) as *const IoUringCqe,
                })
            }
        }
        pub fn submit_write_fsync(&mut self, f: &std::fs::File, off: u64, buf: &[u8]) {
            let fd = f.as_raw_fd();
            unsafe {
                let mask = *self.sq_mask;
                let t = *self.sq_tail;
                let i0 = (t & mask) as usize;
                let i1 = (t.wrapping_add(1) & mask) as usize;
                ptr::write_bytes(self.sqes.add(i0), 0, 1);
                (*self.sqes.add(i0)).opcode = IORING_OP_WRITE;
                (*self.sqes.add(i0)).flags = IOSQE_IO_LINK;
                (*self.sqes.add(i0)).fd = fd;
                (*self.sqes.add(i0)).off = off;
                (*self.sqes.add(i0)).addr = buf.as_ptr() as u64;
                (*self.sqes.add(i0)).len = buf.len() as u32;
                *self.sq_array.add(i0) = i0 as u32;

                ptr::write_bytes(self.sqes.add(i1), 0, 1);
                (*self.sqes.add(i1)).opcode = IORING_OP_FSYNC;
                (*self.sqes.add(i1)).fd = fd;
                *self.sq_array.add(i1) = i1 as u32;

                fence(Ordering::Release);
                *self.sq_tail = t.wrapping_add(2);
                syscall(SYS_IO_URING_ENTER, self.ring_fd as i64, 2i64, 2i64, IORING_ENTER_GETEVENTS as i64, 0i64, 0i64);
                *self.cq_head = (*self.cq_head).wrapping_add(2);
            }
        }
        pub fn submit_read(&mut self, f: &std::fs::File, off: u64, buf: &mut [u8]) -> i32 {
            let fd = f.as_raw_fd();
            unsafe {
                let mask = *self.sq_mask;
                let t = *self.sq_tail;
                let i0 = (t & mask) as usize;
                ptr::write_bytes(self.sqes.add(i0), 0, 1);
                (*self.sqes.add(i0)).opcode = IORING_OP_READ;
                (*self.sqes.add(i0)).fd = fd;
                (*self.sqes.add(i0)).off = off;
                (*self.sqes.add(i0)).addr = buf.as_mut_ptr() as u64;
                (*self.sqes.add(i0)).len = buf.len() as u32;
                *self.sq_array.add(i0) = i0 as u32;
                fence(Ordering::Release);
                *self.sq_tail = t.wrapping_add(1);
                syscall(SYS_IO_URING_ENTER, self.ring_fd as i64, 1i64, 1i64, IORING_ENTER_GETEVENTS as i64, 0i64, 0i64);
                let h = *self.cq_head;
                let res = (*self.cqes.add((h & *self.cq_mask) as usize)).res;
                *self.cq_head = h.wrapping_add(1);
                res
            }
        }
    }
    impl Drop for DirectUring {
        fn drop(&mut self) {
            unsafe {
                munmap(self.sq_ptr, self.sq_sz);
                munmap(self.cq_ptr, self.cq_sz);
                munmap(self.sqes as *mut u8, self.sqes_sz);
                close(self.ring_fd);
            }
        }
    }
}

fn main() {
    let batches = read_env_i64("V7_WAL_BATCHES", 64);
    let batch_size = read_env_i64("V7_WAL_BSIZE", 256);
    let lookups = read_env_i64("V7_WAL_LOOKUPS", 100000);
    let preinit = read_env_i64("V7_WAL_PREINIT", 0);
    let magic: i64 = 4706902966564560945;
    let buf_bytes = (batch_size as usize) * 32;
    let mut buf = vec![0u8; buf_bytes];
    let path = "v7_bench_rust.wal";

    let mut t0 = Instant::now();
    let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path).unwrap();

    #[cfg(target_os = "linux")]
    let mut ring = linux_uring::DirectUring::init(64);
    if preinit != 0 {
        t0 = Instant::now();
    }

    for b in 0..batches {
        for r in 0..batch_size {
            let seq = b * batch_size + r;
            let key = (seq * 2654435761) & 8191;
            let op: i64 = if (seq % 10) == 9 { 2 } else { 1 };
            let ok = (op * 72057594037927936) | key;
            let val = seq * 131 + 17;
            let crc = wal_crc(magic, ok, val);
            let off = (r as usize) * 32;
            buf[off..off + 8].copy_from_slice(&magic.to_le_bytes());
            buf[off + 8..off + 16].copy_from_slice(&ok.to_le_bytes());
            buf[off + 16..off + 24].copy_from_slice(&val.to_le_bytes());
            buf[off + 24..off + 32].copy_from_slice(&crc.to_le_bytes());
        }
        let foff = (b as u64) * (buf_bytes as u64);
        #[cfg(target_os = "linux")]
        if let Some(ref mut rg) = ring {
            rg.submit_write_fsync(&f, foff, &buf);
            continue;
        }
        let _ = f.seek(SeekFrom::Start(foff));
        f.write_all(&buf).unwrap();
        f.sync_data().unwrap();
    }

    let mut kv = KvTable::new();
    for b in 0..batches {
        let foff = (b as u64) * (buf_bytes as u64);
        #[cfg(target_os = "linux")]
        let got = if let Some(ref mut rg) = ring {
            rg.submit_read(&f, foff, &mut buf).max(0) as usize
        } else {
            f.seek(SeekFrom::Start(foff)).unwrap();
            f.read(&mut buf).unwrap()
        };
        #[cfg(not(target_os = "linux"))]
        let got = {
            f.seek(SeekFrom::Start(foff)).unwrap();
            f.read(&mut buf).unwrap()
        };
        let mut off = 0usize;
        while off + 32 <= got {
            let m = i64::from_le_bytes(buf[off..off + 8].try_into().unwrap());
            let ok = i64::from_le_bytes(buf[off + 8..off + 16].try_into().unwrap());
            let v = i64::from_le_bytes(buf[off + 16..off + 24].try_into().unwrap());
            let c = i64::from_le_bytes(buf[off + 24..off + 32].try_into().unwrap());
            if m != magic || c != wal_crc(m, ok, v) {
                break;
            }
            let op = ok / 72057594037927936;
            let key = ok & 72057594037927935;
            if op == 1 { kv.put(key, v); } else if op == 2 { kv.del(key); }
            off += 32;
        }
    }
    drop(f);
    let _ = fs::remove_file(path);

    let mut chk = 0u64;
    for l in 0..lookups {
        let key = (l * 2654435761) & 8191;
        chk = chk.wrapping_add(kv.get(key) as u64);
    }
    let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("{dt_ms:.6}\n0x{chk:016x}");
}
