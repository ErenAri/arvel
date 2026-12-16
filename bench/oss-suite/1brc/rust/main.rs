use std::env;
use std::fs;
use std::io::{self, Write};
use std::thread;

const TABLE_CAP: usize = 2048;
const TABLE_MASK: usize = TABLE_CAP - 1;

#[derive(Clone, Default)]
struct Slot {
    hash: u64,
    name_off: u32,
    name_len: u32,
    min_v: i64,
    max_v: i64,
    sum: i64,
    count: i64,
}

struct Table {
    slots: Vec<Slot>,
    names: Vec<u8>,
}

impl Table {
    fn new() -> Self {
        Self {
            slots: vec![Slot::default(); TABLE_CAP],
            names: Vec::with_capacity(16384),
        }
    }

    #[inline]
    fn record(&mut self, name: &[u8], h: u64, temp: i64) {
        let mut idx = (h as usize) & TABLE_MASK;
        loop {
            let s = &mut self.slots[idx];
            if s.count == 0 {
                s.hash = h;
                s.name_off = self.names.len() as u32;
                s.name_len = name.len() as u32;
                self.names.extend_from_slice(name);
                s.min_v = temp;
                s.max_v = temp;
                s.sum = temp;
                s.count = 1;
                return;
            }
            if s.hash == h && s.name_len as usize == name.len() {
                let off = s.name_off as usize;
                if &self.names[off..off + name.len()] == name {
                    if temp < s.min_v { s.min_v = temp; }
                    if temp > s.max_v { s.max_v = temp; }
                    s.sum += temp;
                    s.count += 1;
                    return;
                }
            }
            idx = (idx + 1) & TABLE_MASK;
        }
    }

    fn merge_from(&mut self, other: &Table) {
        for os in &other.slots {
            if os.count == 0 { continue; }
            let name = &other.names[os.name_off as usize..(os.name_off + os.name_len) as usize];
            let mut idx = (os.hash as usize) & TABLE_MASK;
            loop {
                let s = &mut self.slots[idx];
                if s.count == 0 {
                    *s = os.clone();
                    s.name_off = self.names.len() as u32;
                    self.names.extend_from_slice(name);
                    break;
                }
                if s.hash == os.hash && s.name_len == os.name_len {
                    let off = s.name_off as usize;
                    if &self.names[off..off + name.len()] == name {
                        if os.min_v < s.min_v { s.min_v = os.min_v; }
                        if os.max_v > s.max_v { s.max_v = os.max_v; }
                        s.sum += os.sum;
                        s.count += os.count;
                        break;
                    }
                }
                idx = (idx + 1) & TABLE_MASK;
            }
        }
    }
}

fn parse_chunk(data: &[u8]) -> Table {
    let mut tbl = Table::new();
    let len = data.len();
    let mut i = 0usize;
    while i < len {
        let name_start = i;
        let mut h: u64 = 1469598103934665603;
        while i < len && data[i] != b';' {
            h = (h ^ data[i] as u64).wrapping_mul(1099511628211);
            i += 1;
        }
        let name_end = i;
        if i >= len { break; }
        i += 1; // ';'
        let mut neg = 1i64;
        if data[i] == b'-' { neg = -1; i += 1; }
        let val = if data[i + 1] == b'.' {
            let v = (data[i] - b'0') as i64 * 10 + (data[i + 2] - b'0') as i64;
            i += 3;
            v
        } else {
            let v = (data[i] - b'0') as i64 * 100
                + (data[i + 1] - b'0') as i64 * 10
                + (data[i + 3] - b'0') as i64;
            i += 4;
            v
        };
        if i < len && data[i] == b'\r' { i += 1; }
        if i < len && data[i] == b'\n' { i += 1; }
        tbl.record(&data[name_start..name_end], h, val * neg);
    }
    tbl
}

#[inline]
fn round_mean(sum: i64, count: i64) -> i64 {
    if sum >= 0 {
        (sum * 2 + count) / (2 * count)
    } else {
        -((-sum * 2 + count - 1) / (2 * count))
    }
}

fn fmt_tenths(out: &mut String, mut v: i64) {
    if v < 0 { out.push('-'); v = -v; }
    out.push_str(&(v / 10).to_string());
    out.push('.');
    out.push((b'0' + (v % 10) as u8) as char);
}

fn main() {
    let path = env::args()
        .nth(1)
        .or_else(|| env::var("OSS_1BRC_FILE").ok())
        .expect("missing input file");
    let buf = fs::read(&path).expect("read failed");
    let sz = buf.len();
    let nthreads = if sz < 65536 {
        1
    } else {
        thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8)
    };
    let mut bounds = vec![0usize; nthreads + 1];
    bounds[nthreads] = sz;
    for t in 1..nthreads {
        let mut pos = (sz * t) / nthreads;
        while pos < sz && buf[pos] != b'\n' { pos += 1; }
        if pos < sz { pos += 1; }
        bounds[t] = pos;
    }

    let tables: Vec<Table> = thread::scope(|s| {
        let mut handles = Vec::with_capacity(nthreads);
        for t in 0..nthreads {
            let chunk = &buf[bounds[t]..bounds[t + 1]];
            handles.push(s.spawn(move || parse_chunk(chunk)));
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let mut merged = Table::new();
    for t in &tables { merged.merge_from(t); }

    let mut rows: Vec<(String, i64, i64, i64)> = Vec::new();
    for s in &merged.slots {
        if s.count == 0 { continue; }
        let name = String::from_utf8(
            merged.names[s.name_off as usize..(s.name_off + s.name_len) as usize].to_vec()
        ).unwrap();
        rows.push((name, s.min_v, round_mean(s.sum, s.count), s.max_v));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = String::with_capacity(rows.len() * 32);
    out.push('{');
    for (idx, (name, mn, mean, mx)) in rows.iter().enumerate() {
        if idx > 0 { out.push_str(", "); }
        out.push_str(name);
        out.push('=');
        fmt_tenths(&mut out, *mn);
        out.push('/');
        fmt_tenths(&mut out, *mean);
        out.push('/');
        fmt_tenths(&mut out, *mx);
    }
    out.push_str("}\n");
    io::stdout().write_all(out.as_bytes()).unwrap();
}
