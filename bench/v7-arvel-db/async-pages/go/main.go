package main

import (
	"encoding/binary"
	"fmt"
	"os"
	"strconv"
	"sync"
	"time"
)

func readEnvI64(key string, defV int64) int64 {
	if s := os.Getenv(key); s != "" {
		if v, err := strconv.ParseInt(s, 10, 64); err == nil && v > 0 {
			return v
		}
	}
	return defV
}

func main() {
	nPages := readEnvI64("V81_PAGES", 4096)
	nRounds := readEnvI64("V81_ROUNDS", 1024)
	pageMask := nPages - 1
	const qd = 16
	const pageBytes = 4096

	slab := make([]byte, qd*pageBytes)
	path := "v81_async_go.dat"
	f, err := os.OpenFile(path, os.O_RDWR|os.O_CREATE|os.O_TRUNC, 0644)
	if err != nil {
		panic(err)
	}
	defer func() {
		f.Close()
		os.Remove(path)
	}()

	for p := int64(0); p < nPages; p++ {
		clear(slab[:pageBytes])
		binary.LittleEndian.PutUint64(slab[0:8], uint64(p*1000003+7))
		binary.LittleEndian.PutUint64(slab[8:16], uint64(p^1515870810))
		binary.LittleEndian.PutUint64(slab[4088:4096], uint64(p*31+13))
		if _, err := f.WriteAt(slab[:pageBytes], p*pageBytes); err != nil {
			panic(err)
		}
	}
	_ = f.Sync()

	// Persistent 16-goroutine concurrent I/O worker pool (equal QD=16 concurrency)
	type job struct {
		round int64
		pid   int64
	}
	jobs := make([]chan job, qd)
	var wg sync.WaitGroup
	var roundChk [qd]uint64
	for k := 0; k < qd; k++ {
		jobs[k] = make(chan job, 1)
		go func(slot int) {
			buf := slab[slot*pageBytes : (slot+1)*pageBytes]
			for j := range jobs[slot] {
				off := j.pid * pageBytes
				_, _ = f.ReadAt(buf, off)
				cur0 := int64(binary.LittleEndian.Uint64(buf[0:8]))
				cur511 := int64(binary.LittleEndian.Uint64(buf[4088:4096]))
				w0 := cur0 + (j.round*17 + int64(slot) + 1)
				w511 := cur511 ^ w0
				binary.LittleEndian.PutUint64(buf[0:8], uint64(w0))
				binary.LittleEndian.PutUint64(buf[4088:4096], uint64(w511))
				_, _ = f.WriteAt(buf, off)
				roundChk[slot] = uint64(w0 ^ w511)
				wg.Done()
			}
		}(k)
	}

	t0 := time.Now()
	var chk uint64
	for r := int64(0); r < nRounds; r++ {
		wg.Add(qd)
		for k := 0; k < qd; k++ {
			pid := ((r*16 + int64(k)) * 2654435761) & pageMask
			jobs[k] <- job{round: r, pid: pid}
		}
		wg.Wait()
		for k := 0; k < qd; k++ {
			chk += roundChk[k]
		}
	}
	_ = f.Sync()
	dtMs := float64(time.Since(t0).Nanoseconds()) / 1e6

	for k := 0; k < qd; k++ {
		close(jobs[k])
	}
	fmt.Printf("%.6f\n0x%016x\n", dtMs, chk)
}
