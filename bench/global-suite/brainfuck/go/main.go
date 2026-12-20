package main

import (
	"os"
)

type Instr struct {
	op  byte
	arg int
}

func main() {
	path := ""
	if len(os.Args) > 1 {
		path = os.Args[1]
	} else {
		path = os.Getenv("GLOBAL_BF_FILE")
	}
	if path == "" {
		os.Exit(1)
	}
	src, err := os.ReadFile(path)
	if err != nil {
		os.Exit(1)
	}

	code := make([]Instr, 0, len(src))
	stack := make([]int, 0, 64)
	for _, c := range src {
		switch c {
		case '+', '-', '>', '<', '.', ',':
			code = append(code, Instr{op: c})
		case '[':
			stack = append(stack, len(code))
			code = append(code, Instr{op: '['})
		case ']':
			open := stack[len(stack)-1]
			stack = stack[:len(stack)-1]
			closeIdx := len(code)
			code[open].arg = closeIdx
			code = append(code, Instr{op: ']', arg: open})
		}
	}

	tape := make([]byte, 65536)
	out := make([]byte, 0, 256)
	ptr := 0
	pc := 0
	clen := len(code)
	for pc < clen {
		ins := code[pc]
		switch ins.op {
		case '+':
			tape[ptr]++
		case '-':
			tape[ptr]--
		case '>':
			ptr++
		case '<':
			ptr--
		case '.':
			out = append(out, tape[ptr])
		case ',':
			tape[ptr] = 0
		case '[':
			if tape[ptr] == 0 {
				pc = ins.arg
			}
		case ']':
			if tape[ptr] != 0 {
				pc = ins.arg
			}
		}
		pc++
	}
	os.Stdout.Write(out)
}
