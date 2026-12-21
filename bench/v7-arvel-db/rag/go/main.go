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

func main() {
	nDocs := readEnvInt("V7_RAG_N", 65536)
	nQueries := readEnvInt("V7_RAG_Q", 64)
	nt := readEnvInt("V7_THREADS", 4)
	reps := readEnvInt("V7_RAG_REPS", 1)

	ten := make([]int64, nDocs)
	cat := make([]int64, nDocs)
	ts := make([]int64, nDocs)
	boost := make([]float32, nDocs)
	emb := make([]float32, nDocs*128)
	qemb := make([]float32, nQueries*128)

	for i := 0; i < nDocs; i++ {
		ii := int64(i)
		ten[i] = ii % 16
		cat[i] = (ii / 16) % 8
		ts[i] = 1700000000 + (ii % 100000)
		boost[i] = float32(ii%17) * 0.015625
		base := i * 128
		for d := 0; d < 128; d++ {
			emb[base+d] = float32(((ii*131+int64(d)*17)%64)-32) * 0.03125
		}
	}
	for q := 0; q < nQueries; q++ {
		qq := int64(q)
		base := q * 128
		for d := 0; d < 128; d++ {
			qemb[base+d] = float32(((qq*73+int64(d)*29)%32)-16) * 0.0625
		}
	}

	outs := make([]uint64, nt)
	runBatch := func() uint64 {
		var wg sync.WaitGroup
		wg.Add(nt)
		for t := 0; t < nt; t++ {
			go func(tid int) {
				defer wg.Done()
				qs := (tid * nQueries) / nt
				qe := ((tid + 1) * nQueries) / nt
				var topIds [10]int64
				var topSc [10]float32
				var localChk uint64
				for q := qs; q < qe; q++ {
					qq := int64(q)
					qt := qq % 16
					qc := (qq / 16) % 8
					qts := 1700000000 + (qq%5)*10000
					qv := qemb[q*128 : (q+1)*128]
					topN, minIdx := 0, 0
					var minSc float32
					var minId int64
					for d := 0; d < nDocs; d++ {
						if ten[d] == qt && cat[d] == qc && ts[d] >= qts {
							dv := emb[d*128 : (d+1)*128]
							var s0, s1, s2, s3 float32
							for k := 0; k < 128; k += 4 {
								s0 += dv[k] * qv[k]
								s1 += dv[k+1] * qv[k+1]
								s2 += dv[k+2] * qv[k+2]
								s3 += dv[k+3] * qv[k+3]
							}
							sc := (s0 + s1) + (s2 + s3) + boost[d]
							di := int64(d)
							if topN < 10 {
								topIds[topN] = di
								topSc[topN] = sc
								topN++
								if topN == 10 {
									minIdx, minSc, minId = 0, topSc[0], topIds[0]
									for k := 1; k < 10; k++ {
										if topSc[k] < minSc || (topSc[k] == minSc && topIds[k] > minId) {
											minIdx, minSc, minId = k, topSc[k], topIds[k]
										}
									}
								}
							} else if sc > minSc || (sc == minSc && di < minId) {
								topIds[minIdx] = di
								topSc[minIdx] = sc
								minIdx, minSc, minId = 0, topSc[0], topIds[0]
								for k := 1; k < 10; k++ {
									if topSc[k] < minSc || (topSc[k] == minSc && topIds[k] > minId) {
										minIdx, minSc, minId = k, topSc[k], topIds[k]
									}
								}
							}
						}
					}
					for a := 1; a < topN; a++ {
						kid, ksc := topIds[a], topSc[a]
						j := a - 1
						for j >= 0 && (topSc[j] < ksc || (topSc[j] == ksc && topIds[j] > kid)) {
							topIds[j+1] = topIds[j]
							topSc[j+1] = topSc[j]
							j--
						}
						topIds[j+1] = kid
						topSc[j+1] = ksc
					}
					for r := 0; r < topN; r++ {
						qsc := int64(float64(topSc[r]) * 64.0)
						localChk += uint64(topIds[r])*1000003 + uint64(qsc)
					}
				}
				outs[tid] = localChk
			}(t)
		}
		wg.Wait()
		var sum uint64
		for _, x := range outs {
			sum += x
		}
		return sum
	}

	if reps > 1 {
		_ = runBatch()
	}
	t0 := time.Now()
	var totalChk uint64
	for r := 0; r < reps; r++ {
		totalChk = runBatch()
	}
	dtMs := float64(time.Since(t0).Nanoseconds()) / 1e6
	fmt.Printf("%.6f\n0x%016x\n", dtMs, totalChk)
}
