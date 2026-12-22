use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::thread;
use std::time::Instant;

fn read_env_i64(name: &str, def_v: i64) -> i64 {
    env::var(name)
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(def_v)
}

#[cfg(target_os = "linux")]
mod linux_uring {
    use std::os::fd::AsRawFd;
    use std::ptr;
    use std::sync::atomic::{fence, Ordering};

    const SYS_IO_URING_SETUP: i64 = 425;
    const SYS_IO_URING_ENTER: i64 = 426;
    const SYS_IO_URING_REGISTER: i64 = 427;
    const IORING_REGISTER_BUFFERS: u32 = 0;
    const IORING_OFF_SQ_RING: i64 = 0;
    const IORING_OFF_CQ_RING: i64 = 0x8000000;
    const IORING_OFF_SQES: i64 = 0x10000000;
    const IORING_OP_FSYNC: u8 = 3;
    const IORING_OP_READ_FIXED: u8 = 4;
    const IORING_OP_WRITE_FIXED: u8 = 5;
    const IORING_OP_READ: u8 = 22;
    const IORING_OP_WRITE: u8 = 23;
    const IORING_ENTER_GETEVENTS: u32 = 1;
    const PROT_READ_WRITE: i32 = 3;
    const MAP_SHARED_POPULATE: i32 = 0x01 | 0x08000;

    #[repr(C)]
    struct IoVec { iov_base: *mut u8, iov_len: usize }

    unsafe extern "C" {
        fn syscall(num: i64, ...) -> i64;
        fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
        fn munmap(addr: *mut u8, len: usize) -> i32;
        fn close(fd: i32) -> i32;
    }

    #[repr(C)] #[derive(Default)]
    struct SqRingOffsets { head: u32, tail: u32, ring_mask: u32, ring_entries: u32, flags: u32, dropped: u32, array: u32, resv1: u32, user_addr: u64 }
    #[repr(C)] #[derive(Default)]
    struct CqRingOffsets { head: u32, tail: u32, ring_mask: u32, ring_entries: u32, overflow: u32, cqes: u32, flags: u32, resv1: u32, user_addr: u64 }
    #[repr(C)] #[derive(Default)]
    struct IoUringParams { sq_entries: u32, cq_entries: u32, flags: u32, sq_thread_cpu: u32, sq_thread_idle: u32, features: u32, wq_fd: u32, resv: [u32; 3], sq_off: SqRingOffsets, cq_off: CqRingOffsets }
    #[repr(C)]
    struct IoUringSqe { opcode: u8, flags: u8, ioprio: u16, fd: i32, off: u64, addr: u64, len: u32, op_flags: u32, user_data: u64, buf_index: u16, personality: u16, splice_fd: i32, pad: [u64; 2] }

    pub struct DirectUringQd {
        ring_fd: i32, sq_ptr: *mut u8, sq_sz: usize, cq_ptr: *mut u8, cq_sz: usize,
        sqes: *mut IoUringSqe, sqes_sz: usize,
        sq_tail: *mut u32, sq_mask: *const u32, sq_array: *mut u32, cq_head: *mut u32,
        fixed: bool,
    }

    impl DirectUringQd {
        pub fn init(entries: u32, slab: &mut [u8], nbufs: usize, bsz: usize) -> Option<Self> {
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
                if sq_ptr as isize == -1 || cq_ptr as isize == -1 || sqes as isize == -1 { close(fd); return None; }
                let mut iovs: Vec<IoVec> = (0..nbufs).map(|i| IoVec { iov_base: slab.as_mut_ptr().add(i * bsz), iov_len: bsz }).collect();
                let fixed = syscall(SYS_IO_URING_REGISTER, fd as i64, IORING_REGISTER_BUFFERS as i64, iovs.as_mut_ptr(), nbufs as i64) == 0;
                Some(Self {
                    ring_fd: fd, sq_ptr, sq_sz, cq_ptr, cq_sz, sqes, sqes_sz,
                    sq_tail: sq_ptr.add(p.sq_off.tail as usize) as *mut u32,
                    sq_mask: sq_ptr.add(p.sq_off.ring_mask as usize) as *const u32,
                    sq_array: sq_ptr.add(p.sq_off.array as usize) as *mut u32,
                    cq_head: cq_ptr.add(p.cq_off.head as usize) as *mut u32,
                    fixed,
                })
            }
        }
        pub fn batch_rw(&mut self, f: &std::fs::File, is_write: bool, pids: &[i64], slab: &mut [u8], count: usize, bsz: usize) {
            let fd = f.as_raw_fd();
            unsafe {
                let mask = *self.sq_mask;
                let t = *self.sq_tail;
                for k in 0..count {
                    let i0 = (t.wrapping_add(k as u32) & mask) as usize;
                    let sqe = self.sqes.add(i0);
                    ptr::write_bytes(sqe, 0, 1);
                    (*sqe).opcode = if is_write { if self.fixed { IORING_OP_WRITE_FIXED } else { IORING_OP_WRITE } }
                                    else { if self.fixed { IORING_OP_READ_FIXED } else { IORING_OP_READ } };
                    (*sqe).fd = fd;
                    (*sqe).off = (pids[k] as u64) * (bsz as u64);
                    (*sqe).addr = slab.as_mut_ptr().add(k * bsz) as u64;
                    (*sqe).len = bsz as u32;
                    if self.fixed { (*sqe).buf_index = k as u16; }
                    *self.sq_array.add(i0) = i0 as u32;
                }
                fence(Ordering::Release);
                *self.sq_tail = t.wrapping_add(count as u32);
                syscall(SYS_IO_URING_ENTER, self.ring_fd as i64, count as i64, count as i64, IORING_ENTER_GETEVENTS as i64, 0i64, 0i64);
                *self.cq_head = (*self.cq_head).wrapping_add(count as u32);
            }
        }
        pub fn fsync_file(&mut self, f: &std::fs::File) {
            let fd = f.as_raw_fd();
            unsafe {
                let t = *self.sq_tail;
                let i0 = (t & *self.sq_mask) as usize;
                let sqe = self.sqes.add(i0);
                ptr::write_bytes(sqe, 0, 1);
                (*sqe).opcode = IORING_OP_FSYNC;
                (*sqe).fd = fd;
                *self.sq_array.add(i0) = i0 as u32;
                fence(Ordering::Release);
                *self.sq_tail = t.wrapping_add(1);
                syscall(SYS_IO_URING_ENTER, self.ring_fd as i64, 1i64, 1i64, IORING_ENTER_GETEVENTS as i64, 0i64, 0i64);
                *self.cq_head = (*self.cq_head).wrapping_add(1);
            }
        }
    }
    impl Drop for DirectUringQd {
        fn drop(&mut self) {
            unsafe { munmap(self.sq_ptr, self.sq_sz); munmap(self.cq_ptr, self.cq_sz); munmap(self.sqes as *mut u8, self.sqes_sz); close(self.ring_fd); }
        }
    }
}

fn main() {
    let n_pages = read_env_i64("V81_PAGES", 4096);
    let n_rounds = read_env_i64("V81_ROUNDS", 1024);
    let shards = read_env_i64("V81_SHARDS", 1);
    let page_mask = n_pages - 1;
    const QD: usize = 16;
    const PAGE_BYTES: usize = 4096;
    let mut slab = vec![0u8; QD * PAGE_BYTES];
    let path = "v81_async_rust.dat";
    let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path).unwrap();

    #[cfg(target_os = "linux")]
    let mut ring = linux_uring::DirectUringQd::init(64, &mut slab, QD, PAGE_BYTES);

    let mut pids = [0i64; QD];
    let mut p = 0i64;
    while p < n_pages {
        let batch = ((n_pages - p) as usize).min(QD);
        for k in 0..batch {
            let pg = p + k as i64;
            pids[k] = pg;
            let base = k * PAGE_BYTES;
            slab[base..base + 8].copy_from_slice(&(pg * 1000003 + 7).to_le_bytes());
            slab[base + 8..base + 16].copy_from_slice(&(pg ^ 1515870810).to_le_bytes());
            slab[base + 4088..base + 4096].copy_from_slice(&(pg * 31 + 13).to_le_bytes());
        }
        #[cfg(target_os = "linux")]
        if let Some(ref mut rg) = ring {
            rg.batch_rw(&f, true, &pids, &mut slab, batch, PAGE_BYTES);
            p += batch as i64;
            continue;
        }
        for k in 0..batch {
            f.seek(SeekFrom::Start((pids[k] as u64) * (PAGE_BYTES as u64))).unwrap();
            f.write_all(&slab[k * PAGE_BYTES..(k + 1) * PAGE_BYTES]).unwrap();
        }
        p += batch as i64;
    }
    #[cfg(target_os = "linux")]
    if let Some(ref mut rg) = ring { rg.fsync_file(&f); } else { f.sync_data().unwrap(); }
    #[cfg(not(target_os = "linux"))]
    f.sync_data().unwrap();

    let t0 = Instant::now();
    let mut chk = 0u64;
    if shards == 4 {
        let mut outs = [0u64; 4];
        thread::scope(|sc| {
            for (s, out) in outs.iter_mut().enumerate() {
                let sid = s as i64;
                sc.spawn(move || {
                    let mut sslab = vec![0u8; QD * PAGE_BYTES];
                    let mut sf = OpenOptions::new().read(true).write(true).open(path).unwrap();
                    #[cfg(target_os = "linux")]
                    let mut sring = linux_uring::DirectUringQd::init(64, &mut sslab, QD, PAGE_BYTES);
                    let mut spids = [0i64; QD];
                    let mut lchk = 0u64;
                    let mut r = 0i64;
                    while r < n_rounds {
                        let br = (n_rounds - r).min(4);
                        let bn = (br * 4) as usize;
                        let mut slot = 0usize;
                        for dr in 0..br {
                            for dk in 0..4i64 {
                                spids[slot] = (((r + dr) * 16 + (sid + dk * 4)) * 2654435761) & page_mask;
                                slot += 1;
                            }
                        }
                        #[cfg(target_os = "linux")]
                        if let Some(ref mut rg) = sring {
                            rg.batch_rw(&sf, false, &spids, &mut sslab, bn, PAGE_BYTES);
                        } else {
                            for k in 0..bn {
                                sf.seek(SeekFrom::Start((spids[k] as u64) * (PAGE_BYTES as u64))).unwrap();
                                sf.read_exact(&mut sslab[k * PAGE_BYTES..(k + 1) * PAGE_BYTES]).unwrap();
                            }
                        }
                        #[cfg(not(target_os = "linux"))]
                        for k in 0..bn {
                            sf.seek(SeekFrom::Start((spids[k] as u64) * (PAGE_BYTES as u64))).unwrap();
                            sf.read_exact(&mut sslab[k * PAGE_BYTES..(k + 1) * PAGE_BYTES]).unwrap();
                        }
                        slot = 0;
                        for dr in 0..br {
                            for dk in 0..4i64 {
                                let base = slot * PAGE_BYTES;
                                let cur0 = i64::from_le_bytes(sslab[base..base + 8].try_into().unwrap());
                                let cur511 = i64::from_le_bytes(sslab[base + 4088..base + 4096].try_into().unwrap());
                                let w0 = cur0.wrapping_add((r + dr) * 17 + (sid + dk * 4) + 1);
                                let w511 = cur511 ^ w0;
                                sslab[base..base + 8].copy_from_slice(&w0.to_le_bytes());
                                sslab[base + 4088..base + 4096].copy_from_slice(&w511.to_le_bytes());
                                lchk = lchk.wrapping_add((w0 ^ w511) as u64);
                                slot += 1;
                            }
                        }
                        #[cfg(target_os = "linux")]
                        if let Some(ref mut rg) = sring {
                            rg.batch_rw(&sf, true, &spids, &mut sslab, bn, PAGE_BYTES);
                        } else {
                            for k in 0..bn {
                                sf.seek(SeekFrom::Start((spids[k] as u64) * (PAGE_BYTES as u64))).unwrap();
                                sf.write_all(&sslab[k * PAGE_BYTES..(k + 1) * PAGE_BYTES]).unwrap();
                            }
                        }
                        #[cfg(not(target_os = "linux"))]
                        for k in 0..bn {
                            sf.seek(SeekFrom::Start((spids[k] as u64) * (PAGE_BYTES as u64))).unwrap();
                            sf.write_all(&sslab[k * PAGE_BYTES..(k + 1) * PAGE_BYTES]).unwrap();
                        }
                        r += br;
                    }
                    *out = lchk;
                });
            }
        });
        for x in outs { chk = chk.wrapping_add(x); }
    } else {
        for r in 0..n_rounds {
            for k in 0..QD {
                pids[k] = ((r * 16 + k as i64) * 2654435761) & page_mask;
            }
            #[cfg(target_os = "linux")]
            if let Some(ref mut rg) = ring {
                rg.batch_rw(&f, false, &pids, &mut slab, QD, PAGE_BYTES);
            } else {
                for k in 0..QD {
                    f.seek(SeekFrom::Start((pids[k] as u64) * (PAGE_BYTES as u64))).unwrap();
                    f.read_exact(&mut slab[k * PAGE_BYTES..(k + 1) * PAGE_BYTES]).unwrap();
                }
            }
            #[cfg(not(target_os = "linux"))]
            for k in 0..QD {
                f.seek(SeekFrom::Start((pids[k] as u64) * (PAGE_BYTES as u64))).unwrap();
                f.read_exact(&mut slab[k * PAGE_BYTES..(k + 1) * PAGE_BYTES]).unwrap();
            }
            for k in 0..QD {
                let base = k * PAGE_BYTES;
                let cur0 = i64::from_le_bytes(slab[base..base + 8].try_into().unwrap());
                let cur511 = i64::from_le_bytes(slab[base + 4088..base + 4096].try_into().unwrap());
                let w0 = cur0.wrapping_add(r * 17 + k as i64 + 1);
                let w511 = cur511 ^ w0;
                slab[base..base + 8].copy_from_slice(&w0.to_le_bytes());
                slab[base + 4088..base + 4096].copy_from_slice(&w511.to_le_bytes());
                chk = chk.wrapping_add((w0 ^ w511) as u64);
            }
            #[cfg(target_os = "linux")]
            if let Some(ref mut rg) = ring {
                rg.batch_rw(&f, true, &pids, &mut slab, QD, PAGE_BYTES);
            } else {
                for k in 0..QD {
                    f.seek(SeekFrom::Start((pids[k] as u64) * (PAGE_BYTES as u64))).unwrap();
                    f.write_all(&slab[k * PAGE_BYTES..(k + 1) * PAGE_BYTES]).unwrap();
                }
            }
            #[cfg(not(target_os = "linux"))]
            for k in 0..QD {
                f.seek(SeekFrom::Start((pids[k] as u64) * (PAGE_BYTES as u64))).unwrap();
                f.write_all(&slab[k * PAGE_BYTES..(k + 1) * PAGE_BYTES]).unwrap();
            }
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(ref mut rg) = ring { rg.fsync_file(&f); } else { f.sync_data().unwrap(); }
    #[cfg(not(target_os = "linux"))]
    f.sync_data().unwrap();

    let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
    drop(f);
    let _ = fs::remove_file(path);
    println!("{dt_ms:.6}\n0x{chk:016x}");
}
