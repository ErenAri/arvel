//! Persistent Warm Incremental Compiler Daemon (`arvel daemon start|stop|status` & `--daemon`).
//!
//! Keeps ARVEL's 4-unit Salsa Red-Green database & sharded `InternPool` hot in memory across
//! CLI invocations (`INV-08`) over a lightweight loopback TCP line protocol.

use arvel_base::FileId;
use arvel_query::Durability;
use arvel_sema::{SourceInput, Workspace};
use arvel_syntax::FileKind;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant, SystemTime};

fn port_file_path() -> PathBuf {
    if let Ok(p) = std::env::var("ARVEL_DAEMON_PORT_FILE") {
        return PathBuf::from(p);
    }
    std::env::temp_dir().join("arvel_daemon.port")
}

fn read_daemon_port() -> Option<u16> {
    fs::read_to_string(port_file_path())
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
}

fn send_daemon_cmd(port: u16, cmd_line: &str) -> Result<String, String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .map_err(|e| format!("cannot connect to arvel daemon on 127.0.0.1:{port}: {e}"))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    writeln!(stream, "{cmd_line}").map_err(|e| format!("write failed: {e}"))?;
    stream.flush().map_err(|e| format!("flush failed: {e}"))?;
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader.read_line(&mut resp).map_err(|e| format!("read failed: {e}"))?;
    Ok(resp.trim().to_owned())
}

fn collect_files(root: &Path, out: &mut Vec<PathBuf>) {
    if root.is_file() {
        out.push(root.to_path_buf());
        return;
    }
    let Ok(rd) = fs::read_dir(root) else { return };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|x| x.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if matches!(name, "target" | ".git") {
                continue;
            }
            collect_files(&p, out);
        } else if let Some(s) = p.to_str()
            && (s.ends_with(".arvel.api") || s.ends_with(".arvel.impl"))
        {
            out.push(p);
        }
    }
}

struct DaemonState {
    ws: Workspace,
    loaded_root: Option<PathBuf>,
    path_to_fid: HashMap<PathBuf, (FileId, SystemTime, u64)>,
    next_fid: u32,
}

impl DaemonState {
    fn new() -> Self {
        Self {
            ws: Workspace::new(),
            loaded_root: None,
            path_to_fid: HashMap::new(),
            next_fid: 0,
        }
    }

    fn check_root(&mut self, root: &Path) -> String {
        let t0 = Instant::now();
        let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let cold = self.loaded_root.as_ref() != Some(&canon_root);
        if cold {
            self.ws = Workspace::new();
            self.path_to_fid.clear();
            self.next_fid = 0;
            self.loaded_root = Some(canon_root.clone());
        }

        let mut files = Vec::new();
        collect_files(&canon_root, &mut files);
        let mut updated = 0usize;
        for p in &files {
            let meta = match fs::metadata(p) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let flen = meta.len();
            if let Some(&(_, prev_mtime, prev_len)) = self.path_to_fid.get(p)
                && prev_mtime == mtime
                && prev_len == flen
            {
                continue;
            }
            let Ok(txt) = fs::read_to_string(p) else { continue };
            let fid = if let Some(&(existing, _, _)) = self.path_to_fid.get(p) {
                existing
            } else {
                let f = FileId::new(self.next_fid);
                self.next_fid += 1;
                f
            };
            self.path_to_fid.insert(p.clone(), (fid, mtime, flen));
            let kind = if p.to_string_lossy().ends_with(".arvel.api") {
                FileKind::Api
            } else {
                FileKind::Impl
            };
            let pkg = p
                .strip_prefix(&canon_root)
                .ok()
                .and_then(|r| r.components().next())
                .and_then(|c| c.as_os_str().to_str())
                .unwrap_or("app")
                .to_owned();
            self.ws.set_file(SourceInput {
                file: fid,
                package: pkg,
                path: p.to_string_lossy().into_owned(),
                kind,
                durability: if kind == FileKind::Api { Durability::Medium } else { Durability::Low },
                text: txt,
            });
            updated += 1;
        }

        let report = self.ws.check();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let errs = report.diags.items().iter().filter(|d| d.is_error()).count();
        format!(
            "OK mode={} files={} updated={} errors={} check_ms={:.3}",
            if cold { "cold" } else { "warm" },
            files.len(),
            updated,
            errs,
            ms
        )
    }

    fn edit_and_check_file(&mut self, file_path: &Path) -> String {
        let t0 = Instant::now();
        let canon = fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
        let Ok(txt) = fs::read_to_string(&canon) else {
            return format!("ERR cannot read {}", canon.display());
        };
        let meta = fs::metadata(&canon).ok();
        let mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let flen = meta.as_ref().map_or(txt.len() as u64, |m| m.len());
        let existing = self.path_to_fid.get(&canon).map(|&(f, _, _)| f);
        let fid = if let Some(f) = existing {
            self.path_to_fid.insert(canon.clone(), (f, mtime, flen));
            // Preserve the file's original package/kind/durability: only its text changed.
            self.ws.update_file_text(f, txt);
            f
        } else {
            let f = FileId::new(self.next_fid);
            self.next_fid += 1;
            self.path_to_fid.insert(canon.clone(), (f, mtime, flen));
            let kind = if canon.to_string_lossy().ends_with(".arvel.api") {
                FileKind::Api
            } else {
                FileKind::Impl
            };
            self.ws.set_file(SourceInput {
                file: f,
                package: "app".into(),
                path: canon.to_string_lossy().into_owned(),
                kind,
                durability: if kind == FileKind::Api { Durability::Medium } else { Durability::Low },
                text: txt,
            });
            f
        };
        let _ = fid;
        let report = self.ws.check();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let errs = report.diags.items().iter().filter(|d| d.is_error()).count();
        let s = &report.stats;
        format!(
            "OK mode=warm_file files={} updated=1 errors={} check_ms={:.3} bodies_rechecked={} Layout={} Type={} Value={} ModuleApiHash={} Body={}",
            self.path_to_fid.len(),
            errs,
            ms,
            report.total_bodies_checked,
            s.layout,
            s.ty,
            s.value,
            s.module_api_hash,
            s.body
        )
    }
}

pub fn run_daemon_serve(port_opt: Option<u16>) -> ExitCode {
    let port = port_opt.unwrap_or(0);
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: daemon bind failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let pfile = port_file_path();
    let _ = fs::write(&pfile, format!("{actual_port}\n"));

    let mut state = DaemonState::new();
    for conn in listener.incoming() {
        let Ok(mut stream) = conn else { continue };
        let _ = stream.set_nodelay(true);
        let mut line = String::new();
        {
            let mut rdr = BufReader::new(&stream);
            if rdr.read_line(&mut line).is_err() {
                continue;
            }
        }
        let cmd = line.trim();
        let resp = if cmd == "STATUS" {
            format!("OK pid={} files={}", std::process::id(), state.path_to_fid.len())
        } else if cmd == "STOP" {
            let _ = writeln!(stream, "OK stopping");
            let _ = stream.flush();
            let _ = fs::remove_file(&pfile);
            break;
        } else if let Some(rest) = cmd.strip_prefix("CHECK ") {
            state.check_root(Path::new(rest.trim()))
        } else if let Some(rest) = cmd.strip_prefix("EDIT_CHECK ") {
            state.edit_and_check_file(Path::new(rest.trim()))
        } else {
            format!("ERR unknown command `{cmd}`")
        };
        let _ = writeln!(stream, "{resp}");
        let _ = stream.flush();
    }
    ExitCode::SUCCESS
}

pub fn run_daemon_cmd(sub: &str) -> ExitCode {
    match sub {
        "serve" => run_daemon_serve(None),
        "start" => {
            if let Some(p) = read_daemon_port()
                && let Ok(resp) = send_daemon_cmd(p, "STATUS")
                && resp.starts_with("OK")
            {
                println!("arvel daemon: already running on 127.0.0.1:{p} ({resp})");
                return ExitCode::SUCCESS;
            }
            let exe = match std::env::current_exe() {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("error: current_exe: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let _ = fs::remove_file(port_file_path());
            if let Err(e) = Command::new(exe)
                .arg("daemon")
                .arg("serve")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                eprintln!("error: failed to spawn daemon: {e}");
                return ExitCode::FAILURE;
            }
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(50));
                if let Some(p) = read_daemon_port()
                    && let Ok(resp) = send_daemon_cmd(p, "STATUS")
                    && resp.starts_with("OK")
                {
                    println!("arvel daemon: started on 127.0.0.1:{p} ({resp})");
                    return ExitCode::SUCCESS;
                }
            }
            eprintln!("error: arvel daemon timed out starting");
            ExitCode::FAILURE
        }
        "status" => match read_daemon_port() {
            Some(p) => match send_daemon_cmd(p, "STATUS") {
                Ok(resp) => {
                    println!("arvel daemon: running on 127.0.0.1:{p} ({resp})");
                    ExitCode::SUCCESS
                }
                Err(_) => {
                    println!("arvel daemon: stopped");
                    ExitCode::FAILURE
                }
            },
            None => {
                println!("arvel daemon: stopped");
                ExitCode::FAILURE
            }
        },
        "stop" => match read_daemon_port() {
            Some(p) => match send_daemon_cmd(p, "STOP") {
                Ok(resp) => {
                    println!("arvel daemon: stopped ({resp})");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("arvel daemon: {e}");
                    ExitCode::FAILURE
                }
            },
            None => {
                println!("arvel daemon: not running");
                ExitCode::SUCCESS
            }
        },
        _ => {
            eprintln!("Usage: arvel daemon <start|stop|status>");
            ExitCode::FAILURE
        }
    }
}

pub fn check_via_daemon(target: &Path) -> ExitCode {
    let t0 = Instant::now();
    let Some(port) = read_daemon_port() else {
        eprintln!("error: arvel daemon is not running (run `arvel daemon start` first)");
        return ExitCode::FAILURE;
    };
    let canon = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    let cmd = if canon.is_file() {
        format!("EDIT_CHECK {}", canon.display())
    } else {
        format!("CHECK {}", canon.display())
    };
    match send_daemon_cmd(port, &cmd) {
        Ok(resp) => {
            let rtt_ms = t0.elapsed().as_secs_f64() * 1000.0;
            println!("arvel check --daemon: {resp} rtt_ms={rtt_ms:.3}");
            if resp.contains("errors=0") {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
