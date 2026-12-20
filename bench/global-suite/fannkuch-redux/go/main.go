package main

import (
	"fmt"
	"os"
	"strconv"
)

func main() {
	n := 11
	if len(os.Args) > 1 {
		if v, err := strconv.Atoi(os.Args[1]); err == nil {
			n = v
		}
	} else if env := os.Getenv("GLOBAL_FK_N"); env != "" {
		if v, err := strconv.Atoi(env); err == nil {
			n = v
		}
	}

	var perm [32]int
	var perm1 [32]int
	var count [32]int
	for i := 0; i < n; i++ {
		perm1[i] = i
	}

	r := n
	maxFlips := 0
	checksum := 0
	permCount := 0

	for {
		for r != 1 {
			count[r-1] = r
			r--
		}
		for i := 0; i < n; i++ {
			perm[i] = perm1[i]
		}

		flips := 0
		for perm[0] != 0 {
			k := perm[0]
			k2 := (k + 1) >> 1
			for i := 0; i < k2; i++ {
				perm[i], perm[k-i] = perm[k-i], perm[i]
			}
			flips++
		}
		if flips > maxFlips {
			maxFlips = flips
		}
		if (permCount & 1) == 0 {
			checksum += flips
		} else {
			checksum -= flips
		}

		for {
			if r == n {
				fmt.Printf("%d\nPfannkuchen(%d) = %d\n", checksum, n, maxFlips)
				return
			}
			perm0 := perm1[0]
			for i := 0; i < r; i++ {
				perm1[i] = perm1[i+1]
			}
			perm1[r] = perm0
			count[r]--
			if count[r] > 0 {
				break
			}
			r++
		}
		permCount++
	}
}
