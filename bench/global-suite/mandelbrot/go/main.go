package main

import (
	"fmt"
	"os"
	"strconv"
	"sync"
)

const nThreads = 4

func main() {
	n := 4000
	if len(os.Args) > 1 {
		if v, err := strconv.Atoi(os.Args[1]); err == nil {
			n = v
		}
	} else if env := os.Getenv("GLOBAL_MANDEL_N"); env != "" {
		if v, err := strconv.Atoi(env); err == nil {
			n = v
		}
	}

	rowBytes := (n + 7) / 8
	buf := make([]byte, n*rowBytes)
	invN := 2.0 / float64(n)
	chunk := (n + nThreads - 1) / nThreads

	var wg sync.WaitGroup
	for t := 0; t < nThreads; t++ {
		sy := t * chunk
		ey := sy + chunk
		if sy > n {
			sy = n
		}
		if ey > n {
			ey = n
		}
		if sy >= ey {
			continue
		}
		wg.Add(1)
		go func(startY, endY int) {
			defer wg.Done()
			for y := startY; y < endY; y++ {
				row := buf[y*rowBytes : (y+1)*rowBytes]
				ci := float64(y)*invN - 1.0
				bitNum := 0
				var byteAcc byte = 0
				outIdx := 0
				for x := 0; x < n; x++ {
					cr := float64(x)*invN - 1.5
					zr, zi, tr, ti := 0.0, 0.0, 0.0, 0.0
					for i := 0; i < 50 && tr+ti <= 4.0; i++ {
						zi = 2.0*zr*zi + ci
						zr = tr - ti + cr
						tr = zr * zr
						ti = zi * zi
					}
					byteAcc <<= 1
					if tr+ti <= 4.0 {
						byteAcc |= 1
					}
					bitNum++
					if bitNum == 8 {
						row[outIdx] = byteAcc
						outIdx++
						byteAcc = 0
						bitNum = 0
					} else if x == n-1 {
						byteAcc <<= uint(8 - (n & 7))
						row[outIdx] = byteAcc
						outIdx++
						byteAcc = 0
						bitNum = 0
					}
				}
			}
		}(sy, ey)
	}
	wg.Wait()

	fmt.Printf("P4\n%d %d\n", n, n)
	os.Stdout.Write(buf)
}
