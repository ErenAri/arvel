package main

import (
	"bytes"
	"encoding/binary"
	"fmt"
	"os"
	"strconv"
	"time"
)

func lz4CompressBlock(src []byte, dst []byte) []byte {
	dst = dst[:0]
	var htab [4096]int32
	for i := range htab {
		htab[i] = -1
	}
	srcLen := len(src)
	mflimit := 0
	if srcLen >= 12 {
		mflimit = srcLen - 12
	}
	matchlimit := 0
	if srcLen >= 5 {
		matchlimit = srcLen - 5
	}
	ip, anchor := 0, 0
	for ip < mflimit {
		v := binary.LittleEndian.Uint32(src[ip : ip+4])
		h := (v * 2654435761) >> 20
		r := htab[h]
		htab[h] = int32(ip)

		if r >= 0 && ip-int(r) <= 65535 && binary.LittleEndian.Uint32(src[r:r+4]) == v {
			ref := int(r)
			litLen := ip - anchor
			matchLen := 4
			for ip+matchLen < matchlimit && src[ref+matchLen] == src[ip+matchLen] {
				matchLen++
			}
			mlCode := matchLen - 4
			hi := litLen
			if hi > 15 {
				hi = 15
			}
			lo := mlCode
			if lo > 15 {
				lo = 15
			}
			dst = append(dst, byte((hi<<4)|lo))
			if litLen >= 15 {
				rem := litLen - 15
				for rem >= 255 {
					dst = append(dst, 255)
					rem -= 255
				}
				dst = append(dst, byte(rem))
			}
			if litLen > 0 {
				dst = append(dst, src[anchor:anchor+litLen]...)
			}
			off := uint16(ip - ref)
			dst = append(dst, byte(off&0xFF), byte(off>>8))
			if mlCode >= 15 {
				rem := mlCode - 15
				for rem >= 255 {
					dst = append(dst, 255)
					rem -= 255
				}
				dst = append(dst, byte(rem))
			}
			ip += matchLen
			anchor = ip
		} else {
			ip++
		}
	}
	lastLit := srcLen - anchor
	hi := lastLit
	if hi > 15 {
		hi = 15
	}
	dst = append(dst, byte(hi<<4))
	if lastLit >= 15 {
		rem := lastLit - 15
		for rem >= 255 {
			dst = append(dst, 255)
			rem -= 255
		}
		dst = append(dst, byte(rem))
	}
	if lastLit > 0 {
		dst = append(dst, src[anchor:srcLen]...)
	}
	return dst
}

func lz4DecompressBlock(src, dst []byte) (int, bool) {
	ip, op := 0, 0
	srcLen, dstCap := len(src), len(dst)
	for ip < srcLen {
		tok := src[ip]
		ip++
		litLen := int(tok >> 4)
		if litLen == 15 {
			for {
				if ip >= srcLen {
					return 0, false
				}
				s := int(src[ip])
				ip++
				litLen += s
				if s != 255 {
					break
				}
			}
		}
		if ip+litLen > srcLen || op+litLen > dstCap {
			return 0, false
		}
		if litLen > 0 {
			copy(dst[op:op+litLen], src[ip:ip+litLen])
			ip += litLen
			op += litLen
		}
		if ip >= srcLen {
			break
		}
		if ip+2 > srcLen {
			return 0, false
		}
		off := int(src[ip]) | (int(src[ip+1]) << 8)
		ip += 2
		if off == 0 || off > op {
			return 0, false
		}
		matchLen := int(tok&0x0F) + 4
		if (tok & 0x0F) == 15 {
			for {
				if ip >= srcLen {
					return 0, false
				}
				s := int(src[ip])
				ip++
				matchLen += s
				if s != 255 {
					break
				}
			}
		}
		if op+matchLen > dstCap {
			return 0, false
		}
		msrc := op - off
		for i := 0; i < matchLen; i++ {
			dst[op+i] = dst[msrc+i]
		}
		op += matchLen
	}
	return op, true
}

func main() {
	mode := os.Getenv("OSS_LZ4_MODE")
	if mode == "" {
		mode = "bench"
	}
	inPath := ""
	if len(os.Args) > 1 {
		inPath = os.Args[1]
	} else {
		inPath = os.Getenv("OSS_LZ4_IN")
	}
	inBuf, err := os.ReadFile(inPath)
	if err != nil {
		os.Exit(1)
	}
	if mode == "compress" {
		outPath := os.Getenv("OSS_LZ4_OUT")
		if len(os.Args) > 2 {
			outPath = os.Args[2]
		}
		comp := lz4CompressBlock(inBuf, make([]byte, 0, len(inBuf)+len(inBuf)/255+64))
		os.WriteFile(outPath, comp, 0644)
		return
	}
	if mode == "decompress" {
		outPath := os.Getenv("OSS_LZ4_OUT")
		if len(os.Args) > 2 {
			outPath = os.Args[2]
		}
		capSz := len(inBuf)*8 + 65536
		if s := os.Getenv("OSS_LZ4_ORIG_LEN"); s != "" {
			if v, e := strconv.Atoi(s); e == nil {
				capSz = v
			}
		}
		out := make([]byte, capSz)
		n, ok := lz4DecompressBlock(inBuf, out)
		if !ok {
			os.Exit(3)
		}
		os.WriteFile(outPath, out[:n], 0644)
		return
	}

	comp := make([]byte, 0, len(inBuf)+len(inBuf)/255+64)
	decomp := make([]byte, len(inBuf))
	bestC, bestD := 1e9, 1e9
	for it := 0; it < 5; it++ {
		t0 := time.Now()
		comp = lz4CompressBlock(inBuf, comp)
		dt := time.Since(t0).Seconds()
		if dt < bestC {
			bestC = dt
		}
	}
	dlen := 0
	okD := false
	for it := 0; it < 5; it++ {
		t0 := time.Now()
		dlen, okD = lz4DecompressBlock(comp, decomp)
		dt := time.Since(t0).Seconds()
		if dt < bestD {
			bestD = dt
		}
	}
	ok := okD && dlen == len(inBuf) && bytes.Equal(inBuf, decomp)
	mb := float64(len(inBuf)) / (1024.0 * 1024.0)
	okInt := 0
	if ok {
		okInt = 1
	}
	fmt.Printf("LZ4: comp_bytes=%d comp_mb_s=%.2f decomp_mb_s=%.2f ok=%d\n", len(comp), mb/bestC, mb/bestD, okInt)
	if !ok {
		os.Exit(1)
	}
}
