package main

import (
	"fmt"
	"os"
	"strconv"
	"sync"
	"time"
)

func readEnvInt(key string, defV int) int {
	if s := os.Getenv(key); s != "" {
		if v, err := strconv.Atoi(s); err == nil && v > 0 {
			return v
		}
	}
	return defV
}

type workerOut struct {
	q6Rev   float64
	cnt     [4]int64
	sumQty  [4]int64
	sumBase [4]float64
	sumDisc [4]float64
	sumChg  [4]float64
}

func main() {
	n := readEnvInt("V7_OLAP_N", 10000000)
	nt := readEnvInt("V7_THREADS", 4)

	sd := make([]int64, n)
	qty := make([]int64, n)
	ep := make([]float64, n)
	disc := make([]float64, n)
	tax := make([]float64, n)
	fs := make([]int, n)

	for i := 0; i < n; i++ {
		ii := int64(i)
		yr := 1992 + (ii % 7)
		mo := 1 + ((ii / 7) % 12)
		dy := 1 + ((ii / 84) % 28)
		sd[i] = yr*10000 + mo*100 + dy
		qty[i] = 1 + ((ii*17 + 3) % 50)
		ep[i] = float64(100 + ((ii*31 + 7) % 9900))
		disc[i] = float64(ii%11) / 100.0
		tax[i] = float64(ii%9) / 100.0
		fs[i] = i % 4
	}

	t0 := time.Now()
	outs := make([]workerOut, nt)
	var wg sync.WaitGroup
	wg.Add(nt)
	for t := 0; t < nt; t++ {
		go func(tid int) {
			defer wg.Done()
			start := (tid * n) / nt
			end := ((tid + 1) * n) / nt
			o := &outs[tid]
			var q6 float64
			for i := start; i < end; i++ {
				sdi := sd[i]
				if sdi >= 19940101 && sdi < 19950101 && qty[i] < 24 && disc[i] >= 0.049999 && disc[i] <= 0.070001 {
					q6 += ep[i] * disc[i]
				}
				if sdi <= 19980902 {
					b := fs[i]
					e := ep[i]
					d := disc[i]
					dp := e * (1.0 - d)
					o.cnt[b]++
					o.sumQty[b] += qty[i]
					o.sumBase[b] += e
					o.sumDisc[b] += dp
					o.sumChg[b] += dp * (1.0 + tax[i])
				}
			}
			o.q6Rev = q6
		}(t)
	}
	wg.Wait()

	var totalQ6, totalBase, totalDisc, totalChg float64
	var totalCnt, totalQty int64
	for i := range outs {
		o := &outs[i]
		totalQ6 += o.q6Rev
		for b := 0; b < 4; b++ {
			totalCnt += o.cnt[b]
			totalQty += o.sumQty[b]
			totalBase += o.sumBase[b]
			totalDisc += o.sumDisc[b]
			totalChg += o.sumChg[b]
		}
	}
	chk := int64(totalQ6*100.0+0.5) + totalCnt + totalQty +
		int64(totalBase/100.0+0.5) + int64(totalDisc/100.0+0.5) + int64(totalChg/100.0+0.5)
	dtMs := float64(time.Since(t0).Nanoseconds()) / 1e6
	fmt.Printf("%.6f\n0x%016x\n", dtMs, uint64(chk))
}
