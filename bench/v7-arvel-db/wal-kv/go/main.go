package main

import (
	"encoding/binary"
	"fmt"
	"os"
	"strconv"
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

func walCrc(magic, ok, val int64) int64 {
	return int64(uint64(magic^ok^val) * 7046029254386353131)
}

const (
	kvCap  = 32768
	kvMask = kvCap - 1
)

type kvTable struct {
	keys   []int64
	vals   []int64
	states []uint8
}

func newKvTable() *kvTable {
	return &kvTable{
		keys:   make([]int64, kvCap),
		vals:   make([]int64, kvCap),
		states: make([]uint8, kvCap),
	}
}

func (t *kvTable) put(key, val int64) {
	slot := int((uint64(key) * 7046029254386353131) & kvMask)
	for s := 0; s < kvCap; s++ {
		if t.states[slot] == 0 || t.keys[slot] == key {
			t.keys[slot] = key
			t.vals[slot] = val
			t.states[slot] = 1
			return
		}
		slot = (slot + 1) & kvMask
	}
}

func (t *kvTable) del(key int64) {
	slot := int((uint64(key) * 7046029254386353131) & kvMask)
	for s := 0; s < kvCap; s++ {
		if t.states[slot] == 0 {
			return
		}
		if t.states[slot] == 1 && t.keys[slot] == key {
			t.states[slot] = 2
			return
		}
		slot = (slot + 1) & kvMask
	}
}

func (t *kvTable) get(key int64) int64 {
	slot := int((uint64(key) * 7046029254386353131) & kvMask)
	for s := 0; s < kvCap; s++ {
		if t.states[slot] == 0 {
			return 0
		}
		if t.states[slot] == 1 && t.keys[slot] == key {
			return t.vals[slot]
		}
		slot = (slot + 1) & kvMask
	}
	return 0
}

func main() {
	batches := readEnvI64("V7_WAL_BATCHES", 64)
	batchSize := readEnvI64("V7_WAL_BSIZE", 256)
	lookups := readEnvI64("V7_WAL_LOOKUPS", 100000)
	preinit := readEnvI64("V7_WAL_PREINIT", 0)
	const magic int64 = 4706902966564560945
	bufBytes := int(batchSize) * 32
	buf := make([]byte, bufBytes)
	path := "v7_bench_go.wal"

	t0 := time.Now()
	f, err := os.OpenFile(path, os.O_RDWR|os.O_CREATE|os.O_TRUNC, 0644)
	if err != nil {
		panic(err)
	}
	if preinit != 0 {
		t0 = time.Now()
	}
	defer func() {
		f.Close()
		os.Remove(path)
	}()

	for b := int64(0); b < batches; b++ {
		for r := int64(0); r < batchSize; r++ {
			seq := b*batchSize + r
			key := (seq * 2654435761) & 8191
			op := int64(1)
			if seq%10 == 9 {
				op = 2
			}
			ok := (op * 72057594037927936) | key
			val := seq*131 + 17
			crc := walCrc(magic, ok, val)
			off := int(r) * 32
			binary.LittleEndian.PutUint64(buf[off:off+8], uint64(magic))
			binary.LittleEndian.PutUint64(buf[off+8:off+16], uint64(ok))
			binary.LittleEndian.PutUint64(buf[off+16:off+24], uint64(val))
			binary.LittleEndian.PutUint64(buf[off+24:off+32], uint64(crc))
		}
		foff := b * int64(bufBytes)
		if _, err := f.WriteAt(buf, foff); err != nil {
			panic(err)
		}
		if err := f.Sync(); err != nil {
			panic(err)
		}
	}

	kv := newKvTable()
	for b := int64(0); b < batches; b++ {
		foff := b * int64(bufBytes)
		got, _ := f.ReadAt(buf, foff)
		for off := 0; off+32 <= got; off += 32 {
			m := int64(binary.LittleEndian.Uint64(buf[off : off+8]))
			ok := int64(binary.LittleEndian.Uint64(buf[off+8 : off+16]))
			v := int64(binary.LittleEndian.Uint64(buf[off+16 : off+24]))
			c := int64(binary.LittleEndian.Uint64(buf[off+24 : off+32]))
			if m != magic || c != walCrc(m, ok, v) {
				break
			}
			op := ok / 72057594037927936
			key := ok & 72057594037927935
			if op == 1 {
				kv.put(key, v)
			} else if op == 2 {
				kv.del(key)
			}
		}
	}

	var chk uint64
	for l := int64(0); l < lookups; l++ {
		key := (l * 2654435761) & 8191
		chk += uint64(kv.get(key))
	}
	dtMs := float64(time.Since(t0).Nanoseconds()) / 1e6
	fmt.Printf("%.6f\n0x%016x\n", dtMs, chk)
}
