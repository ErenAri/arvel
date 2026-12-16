package main

import (
	"fmt"
	"os"
	"sort"
	"strconv"
	"time"
)

const (
	mask48  uint64 = 0xFFFFFFFFFFFF
	mask47  uint64 = 0x7FFFFFFFFFFF
	negXor  uint64 = 0x555555555555
	tagNull int64  = 1
	tagBool int64  = 2
	tagNum  int64  = 3
	tagStr  int64  = 4
	tagArr  int64  = 5
	tagObj  int64  = 6
	tagMem  int64  = 7
)

type JsonNode struct {
	tag, payload, firstChild, nextSibling int64
}

type Parser struct {
	buf   []byte
	pos   int
	err   bool
	arena []JsonNode
}

func newParser(buf []byte) *Parser {
	arena := make([]JsonNode, 1, len(buf)/6+64)
	return &Parser{buf: buf, arena: arena}
}

func (p *Parser) alloc(tag, payload, fc, ns int64) int64 {
	id := int64(len(p.arena))
	p.arena = append(p.arena, JsonNode{tag, payload, fc, ns})
	return id
}

func (p *Parser) skipWs() {
	for p.pos < len(p.buf) {
		switch p.buf[p.pos] {
		case ' ', '\n', '\r', '\t':
			p.pos++
		default:
			return
		}
	}
}

func isHex(c byte) bool {
	return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F')
}

func (p *Parser) parseStrHash() uint64 {
	if p.pos >= len(p.buf) || p.buf[p.pos] != '"' {
		p.err = true
		return 0
	}
	p.pos++
	var h uint64 = 2166136261
	var slen uint64 = 0
	for p.pos < len(p.buf) {
		c := p.buf[p.pos]
		if c == '"' {
			p.pos++
			return (h ^ ((slen * 1315423911) & mask48)) & mask48
		}
		if c == '\\' {
			p.pos++
			if p.pos >= len(p.buf) { p.err = true; return 0 }
			e := p.buf[p.pos]
			p.pos++
			if e == 'u' {
				if p.pos+4 > len(p.buf) { p.err = true; return 0 }
				for k := 0; k < 4; k++ {
					hx := p.buf[p.pos]
					p.pos++
					if !isHex(hx) { p.err = true; return 0 }
					h = ((h ^ uint64(hx)) * 16777619) & mask48
					slen++
				}
			} else if e == '"' || e == '\\' || e == '/' || e == 'b' || e == 'f' || e == 'n' || e == 'r' || e == 't' {
				h = ((h ^ uint64(e)) * 16777619) & mask48
				slen++
			} else {
				p.err = true
				return 0
			}
		} else if c < 32 {
			p.err = true
			return 0
		} else {
			h = ((h ^ uint64(c)) * 16777619) & mask48
			slen++
			p.pos++
		}
	}
	p.err = true
	return 0
}

func (p *Parser) parseValue() int64 {
	p.skipWs()
	if p.pos >= len(p.buf) || p.err { p.err = true; return 0 }
	c := p.buf[p.pos]
	switch c {
	case '{':
		p.pos++
		p.skipWs()
		if p.pos < len(p.buf) && p.buf[p.pos] == '}' {
			p.pos++
			return p.alloc(tagObj, 0, 0, 0)
		}
		var first, last int64
		for !p.err {
			p.skipWs()
			kh := p.parseStrHash()
			if p.err { return 0 }
			p.skipWs()
			if p.pos >= len(p.buf) || p.buf[p.pos] != ':' { p.err = true; return 0 }
			p.pos++
			valH := p.parseValue()
			if p.err { return 0 }
			memH := p.alloc(tagMem, int64(kh), valH, 0)
			if first == 0 { first = memH } else { p.arena[last].nextSibling = memH }
			last = memH
			p.skipWs()
			if p.pos < len(p.buf) && p.buf[p.pos] == ',' { p.pos++; continue }
			if p.pos < len(p.buf) && p.buf[p.pos] == '}' { p.pos++; break }
			p.err = true
			return 0
		}
		return p.alloc(tagObj, 0, first, 0)
	case '[':
		p.pos++
		p.skipWs()
		if p.pos < len(p.buf) && p.buf[p.pos] == ']' {
			p.pos++
			return p.alloc(tagArr, 0, 0, 0)
		}
		var first, last int64
		for !p.err {
			elH := p.parseValue()
			if p.err { return 0 }
			if first == 0 { first = elH } else { p.arena[last].nextSibling = elH }
			last = elH
			p.skipWs()
			if p.pos < len(p.buf) && p.buf[p.pos] == ',' { p.pos++; continue }
			if p.pos < len(p.buf) && p.buf[p.pos] == ']' { p.pos++; break }
			p.err = true
			return 0
		}
		return p.alloc(tagArr, 0, first, 0)
	case '"':
		sh := p.parseStrHash()
		if p.err { return 0 }
		return p.alloc(tagStr, int64(sh), 0, 0)
	case 't':
		if p.pos+4 <= len(p.buf) && string(p.buf[p.pos:p.pos+4]) == "true" {
			p.pos += 4
			return p.alloc(tagBool, 1, 0, 0)
		}
		p.err = true
		return 0
	case 'f':
		if p.pos+5 <= len(p.buf) && string(p.buf[p.pos:p.pos+5]) == "false" {
			p.pos += 5
			return p.alloc(tagBool, 0, 0, 0)
		}
		p.err = true
		return 0
	case 'n':
		if p.pos+4 <= len(p.buf) && string(p.buf[p.pos:p.pos+4]) == "null" {
			p.pos += 4
			return p.alloc(tagNull, 0, 0, 0)
		}
		p.err = true
		return 0
	default:
		neg := false
		if c == '-' { neg = true; p.pos++ }
		if p.pos >= len(p.buf) || p.buf[p.pos] < '0' || p.buf[p.pos] > '9' { p.err = true; return 0 }
		var intPart uint64
		for p.pos < len(p.buf) && p.buf[p.pos] >= '0' && p.buf[p.pos] <= '9' {
			intPart = (intPart*10 + uint64(p.buf[p.pos]-'0')) & mask47
			p.pos++
		}
		var frac4 uint64
		if p.pos < len(p.buf) && p.buf[p.pos] == '.' {
			p.pos++
			if p.pos >= len(p.buf) || p.buf[p.pos] < '0' || p.buf[p.pos] > '9' { p.err = true; return 0 }
			fc := 0
			for p.pos < len(p.buf) && p.buf[p.pos] >= '0' && p.buf[p.pos] <= '9' {
				if fc < 4 { frac4 = frac4*10 + uint64(p.buf[p.pos]-'0'); fc++ }
				p.pos++
			}
			for fc < 4 { frac4 *= 10; fc++ }
		}
		hasExp := false
		var expNeg, expVal uint64
		if p.pos < len(p.buf) && (p.buf[p.pos] == 'e' || p.buf[p.pos] == 'E') {
			hasExp = true
			p.pos++
			if p.pos < len(p.buf) && (p.buf[p.pos] == '+' || p.buf[p.pos] == '-') {
				if p.buf[p.pos] == '-' { expNeg = 1 }
				p.pos++
			}
			if p.pos >= len(p.buf) || p.buf[p.pos] < '0' || p.buf[p.pos] > '9' { p.err = true; return 0 }
			for p.pos < len(p.buf) && p.buf[p.pos] >= '0' && p.buf[p.pos] <= '9' {
				expVal = (expVal*10 + uint64(p.buf[p.pos]-'0')) & 0xFFFF
				p.pos++
			}
		}
		q := (intPart*10000 + frac4) & mask48
		if neg { q = (q ^ negXor) & mask48 }
		if hasExp { q = (q ^ ((expVal*131 + expNeg) & mask48)) & mask48 }
		return p.alloc(tagNum, int64(q), 0, 0)
	}
}

type Stats struct {
	obj, arr, str, num, bl, nl int64
	chk                        uint64
}

func queryDom(arena []JsonNode, root int64) Stats {
	var st Stats
	stack := make([]int64, 0, 1024)
	stack = append(stack, root)
	for len(stack) > 0 {
		h := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		n := arena[h]
		switch n.tag {
		case tagObj: st.obj++
		case tagArr: st.arr++
		case tagStr: st.str++
		case tagNum: st.num++
		case tagBool: st.bl++
		case tagNull: st.nl++
		}
		c := st.chk
		st.chk = ((c*31 + uint64(n.tag)*7 + uint64(n.payload)) ^ (c >> 5)) & mask48
		if n.nextSibling != 0 { stack = append(stack, n.nextSibling) }
		if n.firstChild != 0 { stack = append(stack, n.firstChild) }
	}
	return st
}

func main() {
	path := os.Getenv("OSS_JSON_FILE")
	if len(os.Args) > 1 { path = os.Args[1] }
	if path == "" { os.Exit(1) }
	iters := 5
	if len(os.Args) > 2 {
		if v, err := strconv.Atoi(os.Args[2]); err == nil && v >= 1 { iters = v }
	} else if s := os.Getenv("OSS_JSON_ITERS"); s != "" {
		if v, err := strconv.Atoi(s); err == nil && v >= 1 { iters = v }
	}
	data, err := os.ReadFile(path)
	if err != nil { os.Exit(1) }

	times := make([]float64, 0, iters)
	var last Stats
	for it := 0; it < iters; it++ {
		t0 := time.Now()
		p := newParser(data)
		root := p.parseValue()
		p.skipWs()
		if p.err || p.pos != len(p.buf) || root == 0 {
			fmt.Fprintln(os.Stderr, "invalid json")
			os.Exit(2)
		}
		last = queryDom(p.arena, root)
		times = append(times, float64(time.Since(t0).Nanoseconds())*1e-6)
	}
	sort.Float64s(times)
	med := times[len(times)/2]
	mbS := (float64(len(data)) / (1024.0 * 1024.0)) / (med / 1000.0)
	fmt.Printf("NATIVEJSON: bytes=%d obj=%d arr=%d str=%d num=%d bool=%d null=%d chk=%012x ms=%.2f mb_s=%.2f\n",
		len(data), last.obj, last.arr, last.str, last.num, last.bl, last.nl, last.chk, med, mbS)
}
