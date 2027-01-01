// Package automix analyzes bounded PCM excerpts. All positions are frames,
// relative to the supplied excerpt, never wall-clock times.
package automix

import (
	"math"
	"math/cmplx"
)

const (
	fluxWin = 512
	fluxHop = 64
)

var (
	fluxHann [fluxWin]float64
	fluxRev  [fluxWin]uint16
	fluxW    [fluxWin / 2]complex128
)

func init() {
	for i := range fluxWin {
		fluxHann[i] = 0.5 - 0.5*math.Cos(2*math.Pi*float64(i)/fluxWin)
		var r uint16
		for b := range 9 {
			if i&(1<<b) != 0 {
				r |= 1 << (8 - b)
			}
		}
		fluxRev[i] = r
	}
	for k := range fluxWin / 2 {
		fluxW[k] = cmplx.Exp(complex(0, -2*math.Pi*float64(k)/fluxWin))
	}
}

func fft512(x *[fluxWin]complex128) {
	for i := range fluxWin {
		if j := int(fluxRev[i]); i < j {
			x[i], x[j] = x[j], x[i]
		}
	}
	for step := 2; step <= fluxWin; step <<= 1 {
		half := step >> 1
		stride := fluxWin / step
		for i := 0; i < fluxWin; i += step {
			for k := range half {
				u, v := x[i+k], x[i+k+half]*fluxW[k*stride]
				x[i+k], x[i+k+half] = u+v, u-v
			}
		}
	}
}

// spectralFlux computes full-band and kick-band (<160 Hz) log spectral flux on
// a mono signal downsampled to ~8 kHz so Hi-Res and CD audio cost the same.
func spectralFlux(pcm []float32, rate, channels int) (full, kick []float64, decim int, fps float64) {
	decim = max(1, rate/8000)
	n := len(pcm) / channels
	m := n / decim
	if m < fluxWin {
		return nil, nil, decim, 0
	}
	mono := make([]float64, m)
	inv := 1 / float64(decim*channels)
	var power float64
	for i := range m {
		var sum float64
		base := i * decim * channels
		for k := range decim * channels {
			sum += float64(pcm[base+k])
		}
		v := sum * inv
		mono[i] = v
		power += v * v
	}
	rms := math.Sqrt(power / float64(m))
	if rms < 1e-4 {
		return nil, nil, decim, 0
	}
	gain := 0.2 / rms
	aRate := float64(rate) / float64(decim)
	fps = aRate / fluxHop
	kickBins := max(2, min(fluxWin/2-1, int(math.Round(160*fluxWin/aRate))))
	frames := m/fluxHop + 1
	full = make([]float64, frames)
	kick = make([]float64, frames)
	var prev [fluxWin / 2]float64
	var buf [fluxWin]complex128
	for f := range frames {
		centre := f * fluxHop
		for i := range fluxWin {
			j := centre - fluxWin/2 + i
			var v float64
			if j >= 0 && j < m {
				v = mono[j] * gain * fluxHann[i]
			}
			buf[i] = complex(v, 0)
		}
		fft512(&buf)
		for k := 1; k < fluxWin/2; k++ {
			mag := math.Log1p(12 * cmplx.Abs(buf[k]))
			// Skip the leading half-window fade-in so a steady low tone's
			// edge-entry step does not seed the onset curve.
			if d := mag - prev[k]; d > 0 && f > fluxWin/(2*fluxHop) {
				full[f] += d
				if k <= kickBins {
					kick[f] += d
				}
			}
			prev[k] = mag
		}
	}
	// Subtract a local ~220 ms moving mean so sustained pads and vocals vanish
	// and only rhythmic attacks remain.
	detrend := func(x []float64) {
		const r = 14
		src := append([]float64(nil), x...)
		var sum float64
		for i := 0; i < min(r, len(src)); i++ {
			sum += src[i]
		}
		for i := range x {
			if i+r < len(src) {
				sum += src[i+r]
			}
			if i-r-1 >= 0 {
				sum -= src[i-r-1]
			}
			mean := sum / float64(min(i+r, len(src)-1)-max(i-r, 0)+1)
			x[i] = max(0, src[i]-mean)
		}
	}
	detrend(full)
	detrend(kick)
	return full, kick, decim, fps
}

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

func Analyze(pcm []float32, rate, channels int) Analysis { return analyze(pcm, rate, channels, true) }
func Edges(pcm []float32, rate, channels int) Analysis   { return analyze(pcm, rate, channels, false) }
func analyze(pcm []float32, rate, channels int, grid bool) Analysis {
	hop := max(1, rate/200)
	a := Analysis{Hop: hop}
	n := len(pcm) / channels
	e := make([]float32, (n+hop-1)/hop)
	var peak float32
	var sumSq float64
	for i := range e {
		x := pcm[i*hop*channels : min((i+1)*hop, n)*channels]
		size := len(x)
		var u, v, w, z float64
		for len(x) >= 4 {
			u += float64(x[0] * x[0])
			v += float64(x[1] * x[1])
			w += float64(x[2] * x[2])
			z += float64(x[3] * x[3])
			x = x[4:]
		}
		sum := u + v + w + z
		for _, sample := range x {
			sum += float64(sample * sample)
		}
		e[i] = float32(math.Sqrt(sum / float64(size)))
		peak = max(peak, e[i])
		sumSq += sum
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
	if !grid || a.Last == 0 || len(e) < 1000 {
		return a
	}
	// Severely brick-walled / flat-topped audio rings under time-stretching;
	// skip beat-matching when almost the entire signal sits near full scale.
	rms := math.Sqrt(sumSq / float64(max(1, n*channels)))
	if rms > 0.60 && float64(peak)/rms < 1.55 {
		return a
	}
	full, kick, decim, fps := spectralFlux(pcm, rate, channels)
	if len(full) < 64 {
		return a
	}
	onset := make([]float64, len(full))
	var maxOnset float64
	for i := range full {
		v := full[i] + 1.5*kick[i]
		onset[i] = v
		maxOnset = max(maxOnset, v)
	}
	if maxOnset < 0.05 {
		return a
	}
	var total float64
	floor := 0.02 * maxOnset
	for i, v := range onset {
		if v <= floor {
			onset[i] = 0
		} else {
			v -= floor
			onset[i] = v
			total += v * v
		}
	}
	if total < 1e-6 {
		return a
	}
	best, lag := 0., 0
	for l := int(math.Ceil(fps * 60 / 184)); l <= int(fps*60/68); l++ {
		if l+1 >= len(onset)-1 {
			break
		}
		var score float64
		for i := l + 1; i < len(onset)-1; i++ {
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
	var aligned, alignedLo, alignedHi, totalLo, totalHi float64
	mid := (a.First + a.Last) / (2 * fluxHop * decim)
	for i, v := range onset {
		e2 := v * v
		if i < mid {
			totalLo += e2
		} else {
			totalHi += e2
		}
		k := math.Round((float64(i) - offset) / period)
		if math.Abs(float64(i)-offset-k*period) < period*.12 {
			accents[(int(k)+32)%32] += e2 + 2*kick[i]*kick[i]
			aligned += e2
			if i < mid {
				alignedLo += e2
			} else {
				alignedHi += e2
			}
		}
	}
	// A sustained low note, wandering live rhythm, or ramping tempo can match
	// a constant period only in part of the excerpt. Require consistent grid
	// alignment across both halves of the audible span.
	if aligned < .40*total ||
		(totalLo > .15*total && alignedLo < .32*totalLo) ||
		(totalHi > .15*total && alignedHi < .32*totalHi) {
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
	shift := float64(fluxWin/4) * float64(decim)
	pos := func(k int) int {
		return max(0, int(math.Round((offset+float64(k)*period)*float64(fluxHop*decim)+shift)))
	}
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
