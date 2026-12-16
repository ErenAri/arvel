package main

import (
	"bytes"
	"fmt"
	"os"
	"runtime"
	"sort"
	"strconv"
	"sync"
)

const (
	tableCap  = 2048
	tableMask = tableCap - 1
)

type slot struct {
	hash    uint64
	nameOff uint32
	nameLen uint32
	minV    int64
	maxV    int64
	sum     int64
	count   int64
}

type table struct {
	slots [tableCap]slot
	names []byte
}

func (t *table) record(name []byte, h uint64, temp int64) {
	idx := uint32(h) & tableMask
	for {
		s := &t.slots[idx]
		if s.count == 0 {
			s.hash = h
			s.nameOff = uint32(len(t.names))
			s.nameLen = uint32(len(name))
			t.names = append(t.names, name...)
			s.minV = temp
			s.maxV = temp
			s.sum = temp
			s.count = 1
			return
		}
		if s.hash == h && int(s.nameLen) == len(name) &&
			bytes.Equal(t.names[s.nameOff:s.nameOff+s.nameLen], name) {
			if temp < s.minV {
				s.minV = temp
			}
			if temp > s.maxV {
				s.maxV = temp
			}
			s.sum += temp
			s.count++
			return
		}
		idx = (idx + 1) & tableMask
	}
}

func (t *table) mergeFrom(o *table) {
	for i := range o.slots {
		os := &o.slots[i]
		if os.count == 0 {
			continue
		}
		name := o.names[os.nameOff : os.nameOff+os.nameLen]
		idx := uint32(os.hash) & tableMask
		for {
			s := &t.slots[idx]
			if s.count == 0 {
				*s = *os
				s.nameOff = uint32(len(t.names))
				t.names = append(t.names, name...)
				break
			}
			if s.hash == os.hash && s.nameLen == os.nameLen &&
				bytes.Equal(t.names[s.nameOff:s.nameOff+s.nameLen], name) {
				if os.minV < s.minV {
					s.minV = os.minV
				}
				if os.maxV > s.maxV {
					s.maxV = os.maxV
				}
				s.sum += os.sum
				s.count += os.count
				break
			}
			idx = (idx + 1) & tableMask
		}
	}
}

func parseChunk(data []byte) *table {
	t := &table{names: make([]byte, 0, 16384)}
	n := len(data)
	i := 0
	for i < n {
		start := i
		var h uint64 = 1469598103934665603
		for i < n && data[i] != ';' {
			h = (h ^ uint64(data[i])) * 1099511628211
			i++
		}
		end := i
		if i >= n {
			break
		}
		i++ // ';'
		var neg int64 = 1
		if data[i] == '-' {
			neg = -1
			i++
		}
		var val int64
		if data[i+1] == '.' {
			val = int64(data[i]-'0')*10 + int64(data[i+2]-'0')
			i += 3
		} else {
			val = int64(data[i]-'0')*100 + int64(data[i+1]-'0')*10 + int64(data[i+3]-'0')
			i += 4
		}
		if i < n && data[i] == '\r' {
			i++
		}
		if i < n && data[i] == '\n' {
			i++
		}
		t.record(data[start:end], h, val*neg)
	}
	return t
}

func roundMean(sum, count int64) int64 {
	if sum >= 0 {
		return (sum*2 + count) / (2 * count)
	}
	return -(((-sum)*2 + count - 1) / (2 * count))
}

func fmtTenths(b []byte, v int64) []byte {
	if v < 0 {
		b = append(b, '-')
		v = -v
	}
	b = strconv.AppendInt(b, v/10, 10)
	b = append(b, '.', byte('0'+v%10))
	return b
}

func main() {
	var path string
	if len(os.Args) > 1 {
		path = os.Args[1]
	} else {
		path = os.Getenv("OSS_1BRC_FILE")
	}
	if path == "" {
		fmt.Fprintln(os.Stderr, "missing input file")
		os.Exit(1)
	}
	buf, err := os.ReadFile(path)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	sz := len(buf)
	nthreads := runtime.NumCPU()
	if nthreads > 8 {
		nthreads = 8
	}
	if sz < 65536 {
		nthreads = 1
	}
	bounds := make([]int, nthreads+1)
	bounds[nthreads] = sz
	for t := 1; t < nthreads; t++ {
		pos := (sz * t) / nthreads
		for pos < sz && buf[pos] != '\n' {
			pos++
		}
		if pos < sz {
			pos++
		}
		bounds[t] = pos
	}

	tables := make([]*table, nthreads)
	var wg sync.WaitGroup
	for t := 0; t < nthreads; t++ {
		wg.Add(1)
		go func(idx int) {
			defer wg.Done()
			tables[idx] = parseChunk(buf[bounds[idx]:bounds[idx+1]])
		}(t)
	}
	wg.Wait()

	merged := &table{names: make([]byte, 0, 16384)}
	for _, t := range tables {
		merged.mergeFrom(t)
	}

	type outRow struct {
		name           string
		mn, mean, mx int64
	}
	rows := make([]outRow, 0, 512)
	for i := range merged.slots {
		s := &merged.slots[i]
		if s.count == 0 {
			continue
		}
		rows = append(rows, outRow{
			name: string(merged.names[s.nameOff : s.nameOff+s.nameLen]),
			mn:   s.minV,
			mean: roundMean(s.sum, s.count),
			mx:   s.maxV,
		})
	}
	sort.Slice(rows, func(i, j int) bool { return rows[i].name < rows[j].name })

	out := make([]byte, 0, len(rows)*32)
	out = append(out, '{')
	for i, r := range rows {
		if i > 0 {
			out = append(out, ',', ' ')
		}
		out = append(out, r.name...)
		out = append(out, '=')
		out = fmtTenths(out, r.mn)
		out = append(out, '/')
		out = fmtTenths(out, r.mean)
		out = append(out, '/')
		out = fmtTenths(out, r.mx)
	}
	out = append(out, '}', '\n')
	os.Stdout.Write(out)
}
