use std::collections::HashMap;
use std::env;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn find_crlf(buf: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i + 1 < buf.len() {
        if buf[i] == b'\r' && buf[i + 1] == b'\n' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn handle_client(
    mut stream: TcpStream,
    store: Arc<Mutex<HashMap<String, String>>>,
    stop: Arc<AtomicBool>,
) {
    let _ = stream.set_nodelay(true);
    let mut inbuf: Vec<u8> = Vec::with_capacity(16384);
    let mut outbuf: Vec<u8> = Vec::with_capacity(16384);
    let mut tmp = [0u8; 16384];

    loop {
        let n = match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        inbuf.extend_from_slice(&tmp[..n]);
        outbuf.clear();

        let mut pos = 0usize;
        let mut do_shutdown = false;
        while pos < inbuf.len() {
            if inbuf[pos] != b'*' {
                break;
            }
            let Some(crlf) = find_crlf(&inbuf, pos) else { break };
            let nargs: usize = std::str::from_utf8(&inbuf[pos + 1..crlf])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let mut cur = crlf + 2;
            let mut args: Vec<&[u8]> = Vec::with_capacity(nargs);
            let mut complete = true;
            for _ in 0..nargs {
                if cur >= inbuf.len() || inbuf[cur] != b'$' {
                    complete = false;
                    break;
                }
                let Some(lend) = find_crlf(&inbuf, cur) else {
                    complete = false;
                    break;
                };
                let blen: usize = std::str::from_utf8(&inbuf[cur + 1..lend])
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                cur = lend + 2;
                if cur + blen + 2 > inbuf.len() {
                    complete = false;
                    break;
                }
                args.push(&inbuf[cur..cur + blen]);
                cur += blen + 2;
            }
            if !complete {
                break;
            }
            pos = cur;

            if !args.is_empty() {
                match args[0] {
                    b"PING" => outbuf.extend_from_slice(b"+PONG\r\n"),
                    b"SET" if args.len() >= 3 => {
                        let k = String::from_utf8_lossy(args[1]).into_owned();
                        let v = String::from_utf8_lossy(args[2]).into_owned();
                        store.lock().unwrap().insert(k, v);
                        outbuf.extend_from_slice(b"+OK\r\n");
                    }
                    b"GET" if args.len() >= 2 => {
                        let k = std::str::from_utf8(args[1]).unwrap_or("");
                        let val = store.lock().unwrap().get(k).cloned();
                        match val {
                            None => outbuf.extend_from_slice(b"$-1\r\n"),
                            Some(v) => {
                                let _ = write!(outbuf, "${}\r\n{}\r\n", v.len(), v);
                            }
                        }
                    }
                    b"DEL" if args.len() >= 2 => {
                        let k = std::str::from_utf8(args[1]).unwrap_or("");
                        let removed = store.lock().unwrap().remove(k).is_some();
                        outbuf.extend_from_slice(if removed { b":1\r\n" } else { b":0\r\n" });
                    }
                    b"INCR" if args.len() >= 2 => {
                        let k = String::from_utf8_lossy(args[1]).into_owned();
                        let mut g = store.lock().unwrap();
                        let cur_v: i64 = g.get(&k).and_then(|s| s.parse().ok()).unwrap_or(0);
                        let nv = cur_v + 1;
                        g.insert(k, nv.to_string());
                        drop(g);
                        let _ = write!(outbuf, ":{}\r\n", nv);
                    }
                    b"SHUTDOWN" | b"QUIT" => {
                        outbuf.extend_from_slice(b"+OK\r\n");
                        do_shutdown = true;
                    }
                    _ => outbuf.extend_from_slice(b"-ERR unknown\r\n"),
                }
            }
        }
        if pos > 0 {
            inbuf.drain(..pos);
        }
        if !outbuf.is_empty() && stream.write_all(&outbuf).is_err() {
            break;
        }
        if do_shutdown {
            stop.store(true, Ordering::SeqCst);
            break;
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let port: u16 = if args.len() > 1 {
        args[1].parse().unwrap_or(16379)
    } else {
        env::var("OSS_RESP2_PORT").ok().and_then(|s| s.parse().ok()).unwrap_or(16379)
    };
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind failed");
    let actual_port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).expect("set_nonblocking");
    println!("RESP2_READY port={}", actual_port);
    let _ = io::stdout().flush();

    let store = Arc::new(Mutex::new(HashMap::<String, String>::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();

    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let s = Arc::clone(&store);
                let st = Arc::clone(&stop);
                handles.push(thread::spawn(move || handle_client(stream, s, st)));
            }
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(_) => break,
        }
    }
    for h in handles {
        let _ = h.join();
    }
    drop(listener);
    println!("RESP2_DONE open_sockets=0");
}
