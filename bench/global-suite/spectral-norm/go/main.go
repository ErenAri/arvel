package main

import (
	"fmt"
	"math"
	"os"
	"strconv"
	"sync"
)

const nThreads = 4

func evalA(i, j int) float64 {
	ij := i + j
	return 1.0 / float64(ij*(ij+1)/2+i+1)
}

func runParallel(u, v []float64, transpose bool) {
	n := len(u)
	chunk := (n + nThreads - 1) / nThreads
	var wg sync.WaitGroup
	for t := 0; t < nThreads; t++ {
		start := t * chunk
		end := start + chunk
		if start > n {
			start = n
		}
		if end > n {
			end = n
		}
		if start >= end {
			continue
		}
		wg.Add(1)
		go func(s, e int) {
			defer wg.Done()
			if !transpose {
				for i := s; i < e; i++ {
					sum := 0.0
					for j := 0; j < n; j++ {
						sum += evalA(i, j) * u[j]
					}
					v[i] = sum
				}
			} else {
				for i := s; i < e; i++ {
					sum := 0.0
					for j := 0; j < n; j++ {
						sum += evalA(j, i) * u[j]
					}
					v[i] = sum
				}
			}
		}(start, end)
	}
	wg.Wait()
}

func main() {
	n := 3500
	if len(os.Args) > 1 {
		if v, err := strconv.Atoi(os.Args[1]); err == nil {
			n = v
		}
	} else if env := os.Getenv("GLOBAL_SN_N"); env != "" {
		if v, err := strconv.Atoi(env); err == nil {
			n = v
		}
	}

	u := make([]float64, n)
	v := make([]float64, n)
	tmp := make([]float64, n)
	for i := range u {
		u[i] = 1.0
	}

	for i := 0; i < 10; i++ {
		runParallel(u, tmp, false)
		runParallel(tmp, v, true)
		runParallel(v, tmp, false)
		runParallel(tmp, u, true)
	}

	vBv, vv := 0.0, 0.0
	for i := 0; i < n; i++ {
		vBv += u[i] * v[i]
		vv += v[i] * v[i]
	}
	fmt.Printf("%.9f\n", math.Sqrt(vBv/vv))
}
