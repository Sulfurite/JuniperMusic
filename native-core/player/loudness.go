package player

import "math"

// Two cascaded ITU-R BS.1770 K-weighting stages per channel. Derive the
// coefficients at the source rate so Hi-Res audio never needs resampling.
type biquad struct {
	b0, b1, b2, a1, a2 float64
	z1, z2             float64
}

func (b *biquad) filter(x float64) float64 {
	y := b.b0*x + b.z1
	b.z1 = b.b1*x - b.a1*y + b.z2
	b.z2 = b.b2*x - b.a2*y
	return y
}

type kWeight struct{ shelf, highPass biquad }

func weighting(rate float64) kWeight {
	k := math.Tan(math.Pi * 1681.974450955533 / rate)
	q := 0.7071752369554196
	vh := math.Pow(10, 3.999843853973347/20)
	vb := math.Pow(vh, 0.4996667741545416)
	d := 1 + k/q + k*k
	shelf := biquad{
		b0: (vh + vb*k/q + k*k) / d, b1: 2 * (k*k - vh) / d,
		b2: (vh - vb*k/q + k*k) / d, a1: 2 * (k*k - 1) / d, a2: (1 - k/q + k*k) / d,
	}
	k = math.Tan(math.Pi * 38.13547087602444 / rate)
	q = 0.5003270373238773
	d = 1 + k/q + k*k
	return kWeight{shelf, biquad{b0: 1, b1: -2, b2: 1, a1: 2 * (k*k - 1) / d, a2: (1 - k/q + k*k) / d}}
}

// Retain the sum of linear energies (not averaged dB) in 0.1 LU bins.
// The relative gate can then move without keeping an entire song's windows.
type energyBin struct {
	sum   float64
	count int
}

type loudnessMeter struct {
	filter      [2]kWeight
	hop, frames int
	energy      float64
	history     [4]float64
	hops        int
	total       energyBin
	bins        [900]energyBin
}

func newLoudnessMeter(rate int) *loudnessMeter {
	k := weighting(float64(rate))
	return &loudnessMeter{filter: [2]kWeight{k, k}, hop: rate / 10}
}

func (m *loudnessMeter) measure(pcm []byte, width, channels int, scale float64) {
	for len(pcm) > 0 {
		for ch := 0; ch < channels; ch++ {
			k := &m.filter[ch]
			x := k.highPass.filter(k.shelf.filter(sample(pcm, width) / scale))
			m.energy += x * x
			pcm = pcm[width:]
		}
		m.frames++
		if m.frames == m.hop {
			m.recordHop()
		}
	}
}

func lufs(power float64) float64 { return -0.691 + 10*math.Log10(power) }

func (m *loudnessMeter) recordHop() {
	// One 400 ms block every 100 ms (75% overlap).
	m.history[m.hops%4] = m.energy / float64(m.hop)
	m.hops++
	m.frames, m.energy = 0, 0
	if m.hops < 4 {
		return
	}
	window := (m.history[0] + m.history[1] + m.history[2] + m.history[3]) / 4
	level := lufs(window)
	if level < -70 {
		return
	}
	bin := &m.bins[min(int((level+70)*10), len(m.bins)-1)]
	bin.sum += window
	bin.count++
	m.total.sum += window
	m.total.count++
}

func (m *loudnessMeter) integrated() float64 {
	if m.total.count == 0 {
		return math.Inf(-1)
	}
	// Exclude blocks 10 LU below the mean of the absolute-gated blocks.
	gate := lufs(m.total.sum/float64(m.total.count)) - 10
	first := max(0, int(math.Round((gate+70)*10)))
	var gated energyBin
	for i := first; i < len(m.bins); i++ {
		gated.sum += m.bins[i].sum
		gated.count += m.bins[i].count
	}
	return lufs(gated.sum / float64(gated.count))
}
