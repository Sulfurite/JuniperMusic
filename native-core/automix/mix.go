package automix

import (
	"fmt"
	"math"
)

type Plan struct {
	Normalized          bool
	Reason, Alternative string

	Kind                                            string
	StartA, StartB, FramesA, FramesB, Frames, Beats int
	BPMa, BPMb                                      float64
}

func (p Plan) Label(rate int) string {
	switch p.Kind {
	case "beat":
		return fmt.Sprintf("AutoMix · Beat-Match %.0f→%.0f BPM (%d beats)", p.BPMa, p.BPMb, p.Beats)
	case "bass":
		return "AutoMix · Bass-Swap"
	case "fade":
		return fmt.Sprintf("Crossfade %gs", math.Round(float64(p.Frames)*10/float64(rate))/10)
	}
	return "Gapless"
}

// PlanTransition uses zero manual seconds for automatic selection.
func PlanTransition(a, b Analysis, rate, manual int, durA, durB int64) Plan {
	if a.Last <= a.First || b.Last <= b.First || manual == 0 && min(durA, durB) < 20000 {
		return Plan{}
	}
	simple := func(kind string, seconds int) Plan {
		n := min(rate*seconds, a.Last-a.First, b.Last-b.First)
		if n < rate/2 {
			return Plan{}
		}
		return Plan{Kind: kind, StartA: a.Last - n, StartB: b.First, FramesA: n, FramesB: n, Frames: n}
	}
	if manual > 0 {
		p := simple("fade", manual)
		p.Reason = "manual"
		return p
	}
	return choose(a, b, rate)
}

// Forward/backward one-pole filtering cancels group delay in the overlap.
func lowpass(in []float32, rate, ch int) []float32 {
	out := append([]float32(nil), in...)
	alpha := float32(1 - math.Exp(-2*math.Pi*155/float64(rate)))
	for i := ch; i < len(out); i++ {
		out[i] = out[i-ch] + alpha*(out[i]-out[i-ch])
	}
	for i := len(out) - ch - 1; i >= 0; i-- {
		out[i] = out[i+ch] + alpha*(out[i]-out[i+ch])
	}
	return out
}

func (p Plan) Mix(a, b []float32, rate, ch int) []float32 {
	if p.Frames < 2 || ch < 1 || p.StartA < 0 || p.StartB < 0 || p.FramesA <= 0 || p.FramesB <= 0 ||
		p.StartA+p.FramesA > len(a)/ch || p.StartB+p.FramesB > len(b)/ch {
		return nil
	}
	x := a[p.StartA*ch : (p.StartA+p.FramesA)*ch]
	y := b[p.StartB*ch : (p.StartB+p.FramesB)*ch]
	var loA, loB []float32
	if p.Kind == "beat" && p.BPMa != p.BPMb {
		// Independent, deterministic phase states. Run both channels of a
		// deck together and parallelize only the two independent stretches.
		left := make(chan []float32, 1)
		go func(input []float32) { left <- glide(input, p.Frames, rate, ch, 1, p.BPMb/p.BPMa) }(x)
		v := glide(y, p.Frames, rate, ch, p.BPMa/p.BPMb, 1)
		u := <-left
		if u == nil || v == nil {
			return nil
		}
		// Splice back to the unprocessed signal with zero slope at both ends.
		n := min(rate/8, min(len(x), len(y), len(u))/ch)
		for i := 0; i < n; i++ {
			w := float32(.5 + .5*math.Cos(math.Pi*float64(i)/float64(n)))
			for c := 0; c < ch; c++ {
				j := i*ch + c
				u[j] += w * (x[j] - u[j])
				v[len(v)-1-j] += w * (y[len(y)-1-j] - v[len(v)-1-j])
			}
		}
		x, y = u, v
	}
	if len(x) != p.Frames*ch || len(y) != len(x) {
		return nil
	}
	if p.Kind == "bass" || p.Kind == "beat" {
		loA, loB = lowpass(x, rate, ch), lowpass(y, rate, ch)
	}
	// Local RMS trim is bounded to +/-1.5 dB and vanishes at the
	// endpoints. Normalized decks use unity trim (no second normalizer).
	var xx, yy, xy float64
	if p.Reason != "manual" {
		for i := range x {
			xx += float64(x[i] * x[i])
			yy += float64(y[i] * y[i])
			xy += float64(x[i] * y[i])
		}
	}
	rho := max(0., min(1., xy/math.Sqrt(max(1e-20, xx*yy))))
	trim := 0.
	if p.Kind != "fade" && !p.Normalized && xx > 0 && yy > 0 {
		trim = max(-.17, min(.17, .25*math.Log(yy/xx)))
	}
	if p.Kind == "fade" && p.Reason == "manual" {
		rho = 0
	}
	out := make([]float32, p.Frames*ch)
	for i := 0; i < p.Frames; i++ {
		t := float64(i) / float64(p.Frames-1)
		s, c := math.Sincos(t * math.Pi / 2)
		// Reduce coherent gain only. Never boost cancellation.
		bridge := 2 * s * c
		gain := 1 / math.Sqrt(1+rho*bridge)
		c *= gain * (1 + trim*bridge)
		s *= gain * (1 - trim*bridge)
		w := float32(.5 - .5*math.Cos(math.Pi*max(0, min(1, (t-.375)*4))))
		for channel := 0; channel < ch; channel++ {
			j := i*ch + channel
			value := float32(c)*x[j] + float32(s)*y[j]
			if loA != nil {
				value += (1-w-float32(c))*loA[j] + (w-float32(s))*loB[j]
			}
			// Soft knee above -1 dBFS, bounded even for correlated peaks.
			if abs := math.Abs(float64(value)); abs > .89 {
				value = float32(math.Copysign(.89+.109*math.Tanh((abs-.89)/.109), float64(value)))
			}
			out[j] = value
		}
	}
	return out
}
