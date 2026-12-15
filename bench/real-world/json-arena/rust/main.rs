#[derive(Clone, Copy)]
struct JsonNode {
    tag: i64,
    val: i64,
    child: usize,
    next: usize,
}

fn push_int(buf: &mut Vec<u8>, mut x: i64) {
    if x == 0 {
        buf.push(b'0');
        return;
    }
    let mut rev: i64 = 0;
    let mut digits = 0;
    while x > 0 {
        rev = rev * 10 + (x % 10);
        x /= 10;
        digits += 1;
    }
    for _ in 0..digits {
        buf.push(b'0' + (rev % 10) as u8);
        rev /= 10;
    }
}

fn build_json_payload(records: i64) -> Vec<u8> {
    let mut buf = Vec::with_capacity((records as usize) * 48 + 16);
    buf.push(b'[');
    for i in 0..records {
        if i > 0 { buf.push(b','); }
        buf.extend_from_slice(b"{\"a\":");
        push_int(&mut buf, i);
        buf.extend_from_slice(b",\"b\":[");
        push_int(&mut buf, i + 1);
        buf.push(b',');
        push_int(&mut buf, i * 3 + 7);
        buf.extend_from_slice(b"],\"s\":\"x\\n\"}");
    }
    buf.push(b']');
    buf
}

fn skip_ws(buf: &[u8], mut p: usize) -> usize {
    while p < buf.len() && matches!(buf[p], b' ' | b'\n' | b'\r' | b'\t') {
        p += 1;
    }
    p
}

fn parse_value(dom: &mut Vec<JsonNode>, buf: &[u8], pos: &mut usize) -> usize {
    let mut p = skip_ws(buf, *pos);
    *pos = p;
    if p >= buf.len() { return 0; }
    match buf[p] {
        b'[' => {
            *pos = p + 1;
            let mut first = 0usize;
            let mut last = 0usize;
            let mut count = 0i64;
            loop {
                p = skip_ws(buf, *pos);
                if p >= buf.len() || buf[p] == b']' {
                    *pos = p + 1;
                    break;
                }
                *pos = p;
                let child = parse_value(dom, buf, pos);
                if first == 0 { first = child; } else { dom[last].next = child; }
                last = child;
                count += 1;
                p = skip_ws(buf, *pos);
                if p < buf.len() && buf[p] == b',' { *pos = p + 1; } else { *pos = p; }
            }
            let id = dom.len();
            dom.push(JsonNode { tag: 4, val: count, child: first, next: 0 });
            id
        }
        b'{' => {
            *pos = p + 1;
            let mut first = 0usize;
            let mut last = 0usize;
            let mut count = 0i64;
            loop {
                p = skip_ws(buf, *pos);
                if p >= buf.len() || buf[p] == b'}' {
                    *pos = p + 1;
                    break;
                }
                *pos = p;
                let key_h = parse_value(dom, buf, pos);
                p = skip_ws(buf, *pos);
                if p < buf.len() && buf[p] == b':' { p += 1; }
                *pos = p;
                let val_h = parse_value(dom, buf, pos);
                dom[key_h].child = val_h;
                if first == 0 { first = key_h; } else { dom[last].next = key_h; }
                last = key_h;
                count += 1;
                p = skip_ws(buf, *pos);
                if p < buf.len() && buf[p] == b',' { *pos = p + 1; } else { *pos = p; }
            }
            let id = dom.len();
            dom.push(JsonNode { tag: 5, val: count, child: first, next: 0 });
            id
        }
        b'"' => {
            p += 1;
            let mut h: i64 = 1469598103;
            while p < buf.len() {
                let c = buf[p];
                if c == b'"' { p += 1; break; }
                if c == b'\\' && p + 1 < buf.len() {
                    p += 1;
                    h = ((h ^ buf[p] as i64).wrapping_mul(16777619)) & 281474976710655;
                } else {
                    h = ((h ^ c as i64).wrapping_mul(16777619)) & 281474976710655;
                }
                p += 1;
            }
            *pos = p;
            let id = dom.len();
            dom.push(JsonNode { tag: 3, val: h, child: 0, next: 0 });
            id
        }
        _ => {
            let mut val: i64 = 0;
            while p < buf.len() && buf[p].is_ascii_digit() {
                val = val * 10 + (buf[p] - b'0') as i64;
                p += 1;
            }
            *pos = p;
            let id = dom.len();
            dom.push(JsonNode { tag: 2, val, child: 0, next: 0 });
            id
        }
    }
}

fn main() {
    let records = 50000i64;
    let buf = build_json_payload(records);
    let mut dom = Vec::with_capacity((records as usize) * 10 + 1);
    dom.push(JsonNode { tag: 0, val: 0, child: 0, next: 0 }); // sentinel slot 0
    let mut pos = 0usize;
    let root = parse_value(&mut dom, &buf, &mut pos);

    let mut stack = Vec::with_capacity(1024);
    stack.push(root);
    let mut checksum: i64 = 0;
    while let Some(h) = stack.pop() {
        let nd = dom[h];
        checksum = (checksum.wrapping_mul(31).wrapping_add(nd.tag.wrapping_mul(7)).wrapping_add(nd.val) ^ (checksum >> 5)) & 281474976710655;
        if nd.next != 0 { stack.push(nd.next); }
        if nd.child != 0 { stack.push(nd.child); }
    }
    println!("0x{:016x}", checksum as u64);
}
