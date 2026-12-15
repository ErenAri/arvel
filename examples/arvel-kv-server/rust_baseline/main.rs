//! Equivalent Concurrent Rust HTTP/1.1 KV Server + 10,000-Req Loopback Benchmark Baseline.
//! Matches `examples/arvel-kv-server/kv_tsan_bench.c` (8 clients, keep-alive, PUT/GET/health).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

struct KvState {
    map: HashMap<String, String>,
    requests: u64,
}

fn handle_client(mut stream: TcpStream, state: Arc<Mutex<KvState>>, stop: Arc<AtomicBool>) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
    let mut buf = [0u8; 1024];
    while !stop.load(Ordering::Acquire) {
        let n = match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => continue,
            Err(_) => break,
        };
        let req = String::from_utf8_lossy(&buf[..n]);
        let mut parts = req.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("");
        let body = req.split("\r\n\r\n").nth(1).unwrap_or("");

        let (status, out_body) = {
            let mut st = state.lock().unwrap();
            st.requests += 1;
            if method == "GET" && path == "/health" {
                ("200 OK", "{\"status\":\"ok\"}".to_owned())
            } else if let Some(key) = path.strip_prefix("/kv/") {
                if method == "PUT" {
                    st.map.insert(key.to_owned(), body.to_owned());
                    ("200 OK", "{\"stored\":true}".to_owned())
                } else if method == "GET" {
                    match st.map.get(key) {
                        Some(v) => ("200 OK", v.clone()),
                        None => ("404 Not Found", "{\"error\":\"not_found\"}".to_owned()),
                    }
                } else {
                    ("400 Bad Request", "{\"error\":\"bad_request\"}".to_owned())
                }
            } else {
                ("404 Not Found", "{\"error\":\"not_found\"}".to_owned())
            }
        };
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{out_body}",
            out_body.len()
        );
        if stream.write_all(resp.as_bytes()).is_err() {
            break;
        }
    }
}

fn main() {
    let total_reqs = 10_000usize;
    let n_clients = 8usize;
    let per_client = total_reqs / n_clients;
    let actual_total = per_client * n_clients;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();

    let state = Arc::new(Mutex::new(KvState {
        map: HashMap::with_capacity(4096),
        requests: 0,
    }));
    let stop = Arc::new(AtomicBool::new(false));

    let srv_state = Arc::clone(&state);
    let srv_stop = Arc::clone(&stop);
    let srv_handle = thread::spawn(move || {
        let mut workers = Vec::new();
        while !srv_stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let st = Arc::clone(&srv_state);
                    let sp = Arc::clone(&srv_stop);
                    workers.push(thread::spawn(move || handle_client(stream, st, sp)));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_micros(200));
                }
                Err(_) => break,
            }
        }
        for w in workers {
            let _ = w.join();
        }
    });

    let t0 = Instant::now();
    let mut cli_handles = Vec::new();
    for cid in 0..n_clients {
        cli_handles.push(thread::spawn(move || {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let _ = stream.set_nodelay(true);
            let mut resp = [0u8; 512];
            let mut lats = Vec::with_capacity(per_client);
            let mut ok = 0usize;
            for i in 0..per_client {
                let key_id = cid * 1000 + ((i >> 2) & 63);
                let req = match i % 4 {
                    0 => format!("PUT /kv/k{key_id} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nv{:04}", i & 9999),
                    1 | 2 => format!("GET /kv/k{key_id} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
                    _ => "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n".to_owned(),
                };
                let r0 = Instant::now();
                if stream.write_all(req.as_bytes()).is_err() { break; }
                let n = match stream.read(&mut resp) {
                    Ok(n) if n > 0 => n,
                    _ => break,
                };
                lats.push(r0.elapsed().as_micros() as u64);
                if std::str::from_utf8(&resp[..n]).unwrap_or("").contains("200 OK") {
                    ok += 1;
                }
            }
            (ok, lats)
        }));
    }

    let mut all_lat = Vec::with_capacity(actual_total);
    let mut total_ok = 0usize;
    for h in cli_handles {
        let (ok, lats) = h.join().unwrap();
        total_ok += ok;
        all_lat.extend(lats);
    }
    let elapsed = t0.elapsed();
    stop.store(true, Ordering::Release);
    let _ = srv_handle.join();

    all_lat.sort_unstable();
    let p50 = all_lat[all_lat.len() / 2];
    let p99 = all_lat[(all_lat.len() * 99) / 100];
    let rps = (total_ok as f64) / elapsed.as_secs_f64();
    println!(
        "RUST_KV_BENCH: reqs={total_ok}/{actual_total} clients={n_clients} elapsed_ms={:.2} req_per_sec={rps:.0} p50_us={p50} p99_us={p99}",
        elapsed.as_secs_f64() * 1000.0
    );
}
