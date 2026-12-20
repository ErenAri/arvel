use std::env;
use std::fs;
use std::io::{self, Write};

#[derive(Clone, Copy)]
struct Instr {
    op: u8,
    arg: usize,
}

fn main() {
    let path = env::args()
        .nth(1)
        .or_else(|| env::var("GLOBAL_BF_FILE").ok())
        .expect("usage: bf <file.b>");
    let src = fs::read(&path).expect("read bf file");

    let mut code: Vec<Instr> = Vec::with_capacity(src.len());
    let mut stack: Vec<usize> = Vec::new();
    for &c in &src {
        match c {
            b'+' | b'-' | b'>' | b'<' | b'.' | b',' => code.push(Instr { op: c, arg: 0 }),
            b'[' => {
                stack.push(code.len());
                code.push(Instr { op: b'[', arg: 0 });
            }
            b']' => {
                let open = stack.pop().expect("unmatched ]");
                let close = code.len();
                code[open].arg = close;
                code.push(Instr { op: b']', arg: open });
            }
            _ => {}
        }
    }

    let mut tape = vec![0u8; 65536];
    let mut ptr: usize = 0;
    let mut pc: usize = 0;
    let mut out: Vec<u8> = Vec::new();
    let clen = code.len();
    while pc < clen {
        let ins = code[pc];
        match ins.op {
            b'+' => tape[ptr] = tape[ptr].wrapping_add(1),
            b'-' => tape[ptr] = tape[ptr].wrapping_sub(1),
            b'>' => ptr += 1,
            b'<' => ptr -= 1,
            b'.' => out.push(tape[ptr]),
            b',' => tape[ptr] = 0,
            b'[' => {
                if tape[ptr] == 0 {
                    pc = ins.arg;
                }
            }
            b']' => {
                if tape[ptr] != 0 {
                    pc = ins.arg;
                }
            }
            _ => {}
        }
        pc += 1;
    }
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    lock.write_all(&out).unwrap();
}
