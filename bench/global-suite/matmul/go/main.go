package main

import (
	"fmt"
	"os"
	"strconv"
)

func matgen(n int) []float64 {
	a := make([]float64, n*n)
	tmp := 1.0 / float64(n) / float64(n)
	for i := 0; i < n; i++ {
		for j := 0; j < n; j++ {
			a[i*n+j] = tmp * float64(i-j) * float64(i+j)
		}
	}
	return a
}

func matmul(n int, a, b []float64) []float64 {
	bt := make([]float64, n*n)
	for i := 0; i < n; i++ {
		for j := 0; j < n; j++ {
			bt[j*n+i] = b[i*n+j]
		}
	}
	c := make([]float64, n*n)
	for i := 0; i < n; i++ {
		ai := a[i*n : (i+1)*n]
		ci := c[i*n : (i+1)*n]
		for j := 0; j < n; j++ {
			bj := bt[j*n : (j+1)*n]
			sum := 0.0
			for k := 0; k < n; k++ {
				sum += ai[k] * bj[k]
			}
			ci[j] = sum
		}
	}
	return c
}

func main() {
	n := 1000
	if len(os.Args) > 1 {
		if v, err := strconv.Atoi(os.Args[1]); err == nil {
			n = v
		}
	} else if env := os.Getenv("GLOBAL_MATMUL_N"); env != "" {
		if v, err := strconv.Atoi(env); err == nil {
			n = v
		}
	}
	n = (n / 2) * 2
	a := matgen(n)
	b := matgen(n)
	c := matmul(n, a, b)
	fmt.Printf("%.6f\n", c[(n/2)*n+(n/2)])
}
