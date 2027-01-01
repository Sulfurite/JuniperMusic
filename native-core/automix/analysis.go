// Package automix analyzes bounded PCM excerpts. All positions are frames,
// relative to the supplied excerpt, never wall-clock times.
package automix

import "math"

type Grid struct {
	BPM, Confidence        float64
	Beat, Downbeat, Phrase int
}
type Analysis struct {
	Profile
	Grid
	First, Last, OutA, FullB int
	Energy                   []float32
	Hop                      int
}

func Analyze(pcm []float32, rate, channels int) Analysis {
	hop := max(1, rate/200)
	a := Analysis{Hop: hop}
	n := len(pcm) / channels
	e := make([]float32, (n+hop-1)/hop)
	var peak float32
	for i := range e {
		x := pcm[i*hop*channels : min((i+1)*hop, n)*channels]
		var sum float64
		for _, v := range x {
			sum += float64(v * v)
		}
		e[i] = float32(math.Sqrt(sum / float64(len(x))))
		peak = max(peak, e[i])
	}
	a.Energy = e
	threshold := max(0.00032, peak*0.003)
	for i, v := range e {
		if v > threshold {
			if a.Last == 0 {
				a.First = i * hop
			}
			a.Last = min(n, (i+1)*hop)
		}
		if v >= peak*.18 && v > threshold {
			if a.OutA == 0 {
				a.FullB = i * hop
			}
			a.OutA = min(n, (i+1)*hop)
		}
	}
	if a.Last == 0 || len(e) < 1000 {
		return a
	}
	// Ignore small fluctuations in the RMS of a stationary tone as it
	// moves in and out of phase with the analysis windows.
	onset := make([]float64, len(e))
	var total float64
	for i := 1; i < len(e); i++ {
		v := max(0, float64(e[i]-e[i-1]-.02*peak))
		onset[i] = v
		total += v * v
	}
	if total < 1e-7 {
		return a
	}
	best, lag := 0., 0
	fps := float64(rate) / float64(hop)
	for l := int(math.Ceil(fps * 60 / 184)); l <= int(fps*60/68); l++ {
		var score float64
		for i := l + 1; i < len(e)-1; i++ {
			score += onset[i] * max(onset[i-l], .8*onset[i-l-1], .8*onset[i-l+1])
		}
		score /= total
		if score > best*1.08 {
			best, lag = score, l
		}
	}
	if lag == 0 {
		return a
	}
	phase := make([]float64, lag)
	for i, v := range onset {
		phase[i%lag] += v
	}
	strongest := func(values []float64) int {
		idx := 0
		for i, v := range values {
			if v > values[idx] {
				idx = i
			}
		}
		return idx
	}
	first := strongest(phase)
	// Fit a fractional period to the actual transients (including partial
	// hops). A rounded hop accumulates audible drift over 32 beats.
	var sx, sy, sxx, sxy, weight float64
	for i, v := range onset {
		beat := math.Round(float64(i-first) / float64(lag))
		if v == 0 || math.Abs(float64(i-first)-beat*float64(lag)) > float64(lag)*.23 {
			continue
		}
		sx += beat * v
		sy += float64(i) * v
		sxx += beat * beat * v
		sxy += beat * float64(i) * v
		weight += v
	}
	if weight*sxx-sx*sx <= 0 {
		return a
	}
	period := (weight*sxy - sx*sy) / (weight*sxx - sx*sx)
	if math.Abs(period-float64(lag)) > 1 {
		period = float64(lag)
	}
	offset := math.Mod((sy-period*sx)/weight+period, period)
	accents := make([]float64, 32)
	var aligned float64
	for i, v := range onset {
		k := math.Round((float64(i) - offset) / period)
		if math.Abs(float64(i)-offset-k*period) < period*.12 {
			accents[(int(k)+32)%32] += v * v
			aligned += v * v
		}
	}
	// A sustained low note can correlate at many lags. A credible beat
	// must concentrate onset energy near its predicted grid, not just
	// have a high autocorrelation score.
	if aligned < .40*total {
		return a
	}
	bars := make([]float64, 4)
	for i, v := range accents {
		bars[i%4] += v
	}
	down := strongest(bars)
	for i := range accents {
		if i%4 != down {
			accents[i] = 0
		}
	}
	pos := func(k int) int { return int(math.Round((offset + float64(k)*period) * float64(hop))) }
	a.Grid = Grid{60 * fps / period, min(1, best), pos(0), pos(down), pos(strongest(accents))}
	return a
}

func (a Analysis) hole(start, end int) bool {
	if a.Hop == 0 || end <= start {
		return true
	}
	quiet := 0
	for _, v := range a.Energy[max(0, start/a.Hop):min(len(a.Energy), end/a.Hop)] {
		if v < .001 {
			quiet++
		} else {
			quiet = 0
		}
		if quiet > 220 {
			return true
		}
	}
	return false
}
