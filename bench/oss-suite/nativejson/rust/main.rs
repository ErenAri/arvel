use std::env;
use std::fs;
use std::process;
use std::time::Instant;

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

#[derive(Clone, Copy)]
struct JsonNode {
    tag: i64,
    payload: i64,
    first_child: i64,
    next_sibling: i64,
}

struct Parser<'a> {
    buf: &'a [u8],
    pos: usize,
    err: bool,
    arena: Vec<JsonNode>,
}

impl<'a> Parser<'a> {
    fn new(buf: &'a [u8]) -> Self {
        let mut arena = Vec::with_capacity(buf.len() / 6 + 64);
        arena.push(JsonNode { tag: 0, payload: 0, first_child: 0, next_sibling: 0 });
        Self { buf, pos: 0, err: false, arena }
    }

    #[inline(always)]
    fn alloc(&mut self, tag: i64, payload: i64, first_child: i64, next_sibling: i64) -> i64 {
        let id = self.arena.len() as i64;
        self.arena.push(JsonNode { tag, payload, first_child, next_sibling });
        id
    }

    #[inline(always)]
    fn skip_ws(&mut self) {
        while self.pos < self.buf.len() {
            match self.buf[self.pos] {
                b' ' | b'\n' | b'\r' | b'\t' => self.pos += 1,
                _ => break,
            }
        }
    }

    #[inline(always)]
    fn is_hex(c: u8) -> bool {
        c.is_ascii_hexdigit()
    }

    fn parse_str_hash(&mut self) -> u64 {
        if self.pos >= self.buf.len() || self.buf[self.pos] != b'"' {
            self.err = true;
            return 0;
        }
        self.pos += 1;
        let mut h: u64 = 2166136261;
        let mut slen: u64 = 0;
        while self.pos < self.buf.len() {
            let c = self.buf[self.pos];
            if c == b'"' {
                self.pos += 1;
                return (h ^ ((slen.wrapping_mul(1315423911)) & MASK48)) & MASK48;
            }
            if c == b'\\' {
                self.pos += 1;
                if self.pos >= self.buf.len() { self.err = true; return 0; }
                let e = self.buf[self.pos];
                self.pos += 1;
                if e == b'u' {
                    if self.pos + 4 > self.buf.len() { self.err = true; return 0; }
                    for _ in 0..4 {
                        let hx = self.buf[self.pos];
                        self.pos += 1;
                        if !Self::is_hex(hx) { self.err = true; return 0; }
                        h = ((h ^ hx as u64).wrapping_mul(16777619)) & MASK48;
                        slen += 1;
                    }
                } else if matches!(e, b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') {
                    h = ((h ^ e as u64).wrapping_mul(16777619)) & MASK48;
                    slen += 1;
                } else {
                    self.err = true;
                    return 0;
                }
            } else if c < 32 {
                self.err = true;
                return 0;
            } else {
                h = ((h ^ c as u64).wrapping_mul(16777619)) & MASK48;
                slen += 1;
                self.pos += 1;
            }
        }
        self.err = true;
        0
    }

    fn parse_value(&mut self) -> i64 {
        self.skip_ws();
        if self.pos >= self.buf.len() || self.err { self.err = true; return 0; }
        let c = self.buf[self.pos];
        match c {
            b'{' => {
                self.pos += 1;
                self.skip_ws();
                if self.pos < self.buf.len() && self.buf[self.pos] == b'}' {
                    self.pos += 1;
                    return self.alloc(TAG_OBJ, 0, 0, 0);
                }
                let mut first = 0i64;
                let mut last = 0i64;
                while !self.err {
                    self.skip_ws();
                    let kh = self.parse_str_hash();
                    if self.err { return 0; }
                    self.skip_ws();
                    if self.pos >= self.buf.len() || self.buf[self.pos] != b':' {
                        self.err = true;
                        return 0;
                    }
                    self.pos += 1;
                    let val_h = self.parse_value();
                    if self.err { return 0; }
                    let mem_h = self.alloc(TAG_MEMBER, kh as i64, val_h, 0);
                    if first == 0 { first = mem_h; } else { self.arena[last as usize].next_sibling = mem_h; }
                    last = mem_h;
                    self.skip_ws();
                    if self.pos < self.buf.len() && self.buf[self.pos] == b',' { self.pos += 1; continue; }
                    if self.pos < self.buf.len() && self.buf[self.pos] == b'}' { self.pos += 1; break; }
                    self.err = true;
                    return 0;
                }
                self.alloc(TAG_OBJ, 0, first, 0)
            }
            b'[' => {
                self.pos += 1;
                self.skip_ws();
                if self.pos < self.buf.len() && self.buf[self.pos] == b']' {
                    self.pos += 1;
                    return self.alloc(TAG_ARR, 0, 0, 0);
                }
                let mut first = 0i64;
                let mut last = 0i64;
                while !self.err {
                    let el_h = self.parse_value();
                    if self.err { return 0; }
                    if first == 0 { first = el_h; } else { self.arena[last as usize].next_sibling = el_h; }
                    last = el_h;
                    self.skip_ws();
                    if self.pos < self.buf.len() && self.buf[self.pos] == b',' { self.pos += 1; continue; }
                    if self.pos < self.buf.len() && self.buf[self.pos] == b']' { self.pos += 1; break; }
                    self.err = true;
                    return 0;
                }
                self.alloc(TAG_ARR, 0, first, 0)
            }
            b'"' => {
                let sh = self.parse_str_hash();
                if self.err { return 0; }
                self.alloc(TAG_STR, sh as i64, 0, 0)
            }
            b't' => {
                if self.buf[self.pos..].starts_with(b"true") {
                    self.pos += 4;
                    self.alloc(TAG_BOOL, 1, 0, 0)
                } else { self.err = true; 0 }
            }
            b'f' => {
                if self.buf[self.pos..].starts_with(b"false") {
                    self.pos += 5;
                    self.alloc(TAG_BOOL, 0, 0, 0)
                } else { self.err = true; 0 }
            }
            b'n' => {
                if self.buf[self.pos..].starts_with(b"null") {
                    self.pos += 4;
                    self.alloc(TAG_NULL, 0, 0, 0)
                } else { self.err = true; 0 }
            }
            _ => {
                let mut neg = false;
                if c == b'-' { neg = true; self.pos += 1; }
                if self.pos >= self.buf.len() || !self.buf[self.pos].is_ascii_digit() {
                    self.err = true;
                    return 0;
                }
                let mut int_part: u64 = 0;
                while self.pos < self.buf.len() && self.buf[self.pos].is_ascii_digit() {
                    int_part = (int_part.wrapping_mul(10).wrapping_add((self.buf[self.pos] - b'0') as u64)) & MASK47;
                    self.pos += 1;
                }
                let mut frac4: u64 = 0;
                if self.pos < self.buf.len() && self.buf[self.pos] == b'.' {
                    self.pos += 1;
                    if self.pos >= self.buf.len() || !self.buf[self.pos].is_ascii_digit() {
                        self.err = true;
                        return 0;
                    }
                    let mut fc = 0;
                    while self.pos < self.buf.len() && self.buf[self.pos].is_ascii_digit() {
                        if fc < 4 {
                            frac4 = frac4 * 10 + (self.buf[self.pos] - b'0') as u64;
                            fc += 1;
                        }
                        self.pos += 1;
                    }
                    while fc < 4 { frac4 *= 10; fc += 1; }
                }
                let mut has_exp = false;
                let mut exp_neg = 0u64;
                let mut exp_val = 0u64;
                if self.pos < self.buf.len() && (self.buf[self.pos] == b'e' || self.buf[self.pos] == b'E') {
                    has_exp = true;
                    self.pos += 1;
                    if self.pos < self.buf.len() && (self.buf[self.pos] == b'+' || self.buf[self.pos] == b'-') {
                        if self.buf[self.pos] == b'-' { exp_neg = 1; }
                        self.pos += 1;
                    }
                    if self.pos >= self.buf.len() || !self.buf[self.pos].is_ascii_digit() {
                        self.err = true;
                        return 0;
                    }
                    while self.pos < self.buf.len() && self.buf[self.pos].is_ascii_digit() {
                        exp_val = (exp_val.wrapping_mul(10).wrapping_add((self.buf[self.pos] - b'0') as u64)) & 0xFFFF;
                        self.pos += 1;
                    }
                }
                let mut q = (int_part.wrapping_mul(10000).wrapping_add(frac4)) & MASK48;
                if neg { q = (q ^ NEG_XOR) & MASK48; }
                if has_exp { q = (q ^ ((exp_val.wrapping_mul(131).wrapping_add(exp_neg)) & MASK48)) & MASK48; }
                self.alloc(TAG_NUM, q as i64, 0, 0)
            }
        }
    }
}

#[derive(Default)]
struct Stats {
    obj: i64, arr: i64, str_c: i64, num: i64, bl: i64, nl: i64, chk: u64,
}

fn query_dom(arena: &[JsonNode], root: i64) -> Stats {
    let mut st = Stats::default();
    let mut stack = Vec::with_capacity(1024);
    stack.push(root);
    while let Some(h) = stack.pop() {
        let n = arena[h as usize];
        match n.tag {
            TAG_OBJ => st.obj += 1,
            TAG_ARR => st.arr += 1,
            TAG_STR => st.str_c += 1,
            TAG_NUM => st.num += 1,
            TAG_BOOL => st.bl += 1,
            TAG_NULL => st.nl += 1,
            _ => {}
        }
        let c = st.chk;
        st.chk = ((c.wrapping_mul(31).wrapping_add((n.tag as u64).wrapping_mul(7)).wrapping_add(n.payload as u64)) ^ (c >> 5)) & MASK48;
        if n.next_sibling != 0 { stack.push(n.next_sibling); }
        if n.first_child != 0 { stack.push(n.first_child); }
    }
    st
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let path = if args.len() > 1 {
        args[1].clone()
    } else {
        env::var("OSS_JSON_FILE").unwrap_or_else(|_| process::exit(1))
    };
    let iters: usize = if args.len() > 2 {
        args[2].parse().unwrap_or(5)
    } else {
        env::var("OSS_JSON_ITERS").ok().and_then(|s| s.parse().ok()).unwrap_or(5)
    }.max(1);

    let data = fs::read(&path).unwrap_or_else(|_| process::exit(1));
    let mut times = Vec::with_capacity(iters);
    let mut last = Stats::default();
    for _ in 0..iters {
        let t0 = Instant::now();
        let mut p = Parser::new(&data);
        let root = p.parse_value();
        p.skip_ws();
        if p.err || p.pos != p.buf.len() || root == 0 {
            eprintln!("invalid json");
            process::exit(2);
        }
        last = query_dom(&p.arena, root);
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = times[times.len() / 2];
    let mb_s = (data.len() as f64 / (1024.0 * 1024.0)) / (med / 1000.0);
    println!(
        "NATIVEJSON: bytes={} obj={} arr={} str={} num={} bool={} null={} chk={:012x} ms={:.2} mb_s={:.2}",
        data.len(), last.obj, last.arr, last.str_c, last.num, last.bl, last.nl, last.chk, med, mb_s
    );
}
