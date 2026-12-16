package main

import (
	"encoding/binary"
	"fmt"
	"math"
	"os"
)

func rmsnorm(o, x, w []float32) {
	var ss float32
	for _, v := range x {
		ss += v * v
	}
	ss /= float32(len(x))
	ss += 1e-5
	ss = 1.0 / float32(math.Sqrt(float64(ss)))
	for j := range x {
		o[j] = w[j] * (ss * x[j])
	}
}

func softmax(x []float32) {
	maxVal := x[0]
	for _, v := range x[1:] {
		if v > maxVal {
			maxVal = v
		}
	}
	var sum float32
	for i, v := range x {
		e := float32(math.Exp(float64(v - maxVal)))
		x[i] = e
		sum += e
	}
	for i := range x {
		x[i] /= sum
	}
}

func matmul(xout, x, w []float32, n, d int) {
	for i := 0; i < d; i++ {
		var val float32
		row := w[i*n : (i+1)*n]
		for j := 0; j < n; j++ {
			val += row[j] * x[j]
		}
		xout[i] = val
	}
}

func main() {
	path := ""
	if len(os.Args) > 1 {
		path = os.Args[1]
	} else {
		path = os.Getenv("OSS_LLAMA2_FILE")
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	rdI32 := func(off int) int { return int(int32(binary.LittleEndian.Uint32(raw[off : off+4]))) }
	dim := rdI32(0)
	hidden := rdI32(4)
	nLayers := rdI32(8)
	nHeads := rdI32(12)
	nKvHeads := rdI32(16)
	vocab := rdI32(20)
	seqLen := rdI32(24)
	kvDim := (dim * nKvHeads) / nHeads
	kvMul := nHeads / nKvHeads
	headSize := dim / nHeads

	nFloats := (len(raw) - 28) / 4
	weights := make([]float32, nFloats)
	for i := 0; i < nFloats; i++ {
		weights[i] = math.Float32frombits(binary.LittleEndian.Uint32(raw[28+i*4 : 32+i*4]))
	}
	off := 0
	take := func(n int) []float32 { s := weights[off : off+n]; off += n; return s }
	tokEmb := take(vocab * dim)
	rmsAtt := take(nLayers * dim)
	wq := take(nLayers * dim * dim)
	wk := take(nLayers * dim * kvDim)
	wv := take(nLayers * dim * kvDim)
	wo := take(nLayers * dim * dim)
	rmsFfn := take(nLayers * dim)
	w1 := take(nLayers * hidden * dim)
	w2 := take(nLayers * dim * hidden)
	w3 := take(nLayers * hidden * dim)
	rmsFin := take(dim)

	x := make([]float32, dim)
	xb := make([]float32, dim)
	xb2 := make([]float32, dim)
	hb := make([]float32, hidden)
	hb2 := make([]float32, hidden)
	q := make([]float32, dim)
	att := make([]float32, nHeads*seqLen)
	logits := make([]float32, vocab)
	kcache := make([]float32, nLayers*seqLen*kvDim)
	vcache := make([]float32, nLayers*seqLen*kvDim)

	steps := 128
	tokens := make([]int, steps)
	token := 1
	invSqrtHead := float32(1.0 / math.Sqrt(float64(headSize)))

	for pos := 0; pos < steps; pos++ {
		copy(x, tokEmb[token*dim:(token+1)*dim])
		for l := 0; l < nLayers; l++ {
			rmsnorm(xb, x, rmsAtt[l*dim:(l+1)*dim])
			loff := l * seqLen * kvDim
			kOff := loff + pos*kvDim
			matmul(q, xb, wq[l*dim*dim:(l+1)*dim*dim], dim, dim)
			matmul(kcache[kOff:kOff+kvDim], xb, wk[l*dim*kvDim:(l+1)*dim*kvDim], dim, kvDim)
			matmul(vcache[kOff:kOff+kvDim], xb, wv[l*dim*kvDim:(l+1)*dim*kvDim], dim, kvDim)

			for i := 0; i < dim; i += 2 {
				hd := i % headSize
				freq := float32(1.0 / math.Pow(10000.0, float64(hd)/float64(headSize)))
				val := float64(float32(pos) * freq)
				fcr := float32(math.Cos(val))
				fci := float32(math.Sin(val))
				v0, v1 := q[i], q[i+1]
				q[i] = v0*fcr - v1*fci
				q[i+1] = v0*fci + v1*fcr
				if i < kvDim {
					k0, k1 := kcache[kOff+i], kcache[kOff+i+1]
					kcache[kOff+i] = k0*fcr - k1*fci
					kcache[kOff+i+1] = k0*fci + k1*fcr
				}
			}

			for h := 0; h < nHeads; h++ {
				qh := q[h*headSize : (h+1)*headSize]
				atth := att[h*seqLen : h*seqLen+pos+1]
				for t := 0; t <= pos; t++ {
					khOff := loff + t*kvDim + (h/kvMul)*headSize
					kh := kcache[khOff : khOff+headSize]
					var score float32
					for j := 0; j < headSize; j++ {
						score += qh[j] * kh[j]
					}
					atth[t] = score * invSqrtHead
				}
				softmax(atth)
				xbh := xb[h*headSize : (h+1)*headSize]
				for j := range xbh {
					xbh[j] = 0
				}
				for t := 0; t <= pos; t++ {
					vhOff := loff + t*kvDim + (h/kvMul)*headSize
					vh := vcache[vhOff : vhOff+headSize]
					a := atth[t]
					for j := 0; j < headSize; j++ {
						xbh[j] += a * vh[j]
					}
				}
			}

			matmul(xb2, xb, wo[l*dim*dim:(l+1)*dim*dim], dim, dim)
			for j := 0; j < dim; j++ {
				x[j] += xb2[j]
			}
			rmsnorm(xb, x, rmsFfn[l*dim:(l+1)*dim])
			matmul(hb, xb, w1[l*hidden*dim:(l+1)*hidden*dim], dim, hidden)
			matmul(hb2, xb, w3[l*hidden*dim:(l+1)*hidden*dim], dim, hidden)
			for j := 0; j < hidden; j++ {
				v := hb[j]
				hb[j] = (v * (1.0 / (1.0 + float32(math.Exp(float64(-v)))))) * hb2[j]
			}
			matmul(xb, hb, w2[l*dim*hidden:(l+1)*dim*hidden], hidden, dim)
			for j := 0; j < dim; j++ {
				x[j] += xb[j]
			}
		}

		rmsnorm(xb, x, rmsFin)
		copy(x, xb)
		matmul(logits, x, tokEmb, dim, vocab)

		best := 0
		bestV := logits[0]
		for j := 1; j < vocab; j++ {
			if logits[j] > bestV {
				bestV = logits[j]
				best = j
			}
		}
		token = best
		tokens[pos] = token
	}

	var lsum int64
	for _, v := range logits {
		lsum += int64(math.Round(float64(v * 1000.0)))
	}
	fmt.Print("TOKENS:")
	for _, t := range tokens {
		fmt.Printf(" %d", t)
	}
	fmt.Printf("\nLOGITS_Q1000: %d\n", lsum)
}
