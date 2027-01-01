package automix

import (
	"math"
	"slices"
	"testing"
)

func rhythm(rate, bpm, seconds int) []float32 {
	x := make([]float32, rate*seconds)
	for i := range x {
		phase := float64(i*bpm) / float64(rate*60)
		x[i] = float32(.08 * math.Sin(float64(i)*.27))
		if phase-math.Floor(phase) < .06 {
			kick := .55
			if int(phase)%4 == 0 {
				kick = .83
			}
			x[i] += float32(kick)
		}
	}
	return x
}

func TestGridsFallbackAndGlide(t *testing.T) {
	const rate = 8000
	x, y := rhythm(rate, 120, 24), rhythm(rate, 124, 24)
	a, b := Analyze(x, rate, 1), Analyze(y, rate, 1)
	if math.Abs(a.BPM-120) > 1 || math.Abs(b.BPM-124) > 1 {
		t.Fatalf("%+v %+v", a.Grid, b.Grid)
	}
	plan := func(a, b Analysis) Plan { return PlanTransition(a, b, rate, 0, 50000, 50000) }
	p := plan(a, b)
	if p.Kind != "beat" || p.Beats != 32 {
		t.Fatalf("%+v, %+v %+v", p, a.Grid, b.Grid)
	}
	mix := p.Mix(x, y, rate, 1)
	if len(mix) != p.Frames || math.Abs(float64(mix[0]-x[p.StartA])) > 1e-5 || math.Abs(float64(mix[len(mix)-1]-y[p.StartB+p.FramesB-1])) > 1e-5 {
		t.Fatal("splice")
	}
	var energy float64
	for i, v := range mix {
		if !(v < 1 && v > -1) {
			t.Fatal("clipped or nonfinite")
		}
		energy += float64(v * v)
		if (i+1)%(rate/4) == 0 {
			if energy < .1 {
				t.Fatal("hole")
			}
			energy = 0
		}
	}
	for _, tempo := range []float64{60, 240} {
		b.BPM = tempo
		if p = plan(a, b); p.Kind != "beat" || p.BPMb != 120 {
			t.Fatalf("half/double %+v", p)
		}
	}
	b.BPM = 153
	if p = plan(a, b); p.Kind != "bass" || len(p.Mix(x, y, rate, 1)) != 6*rate {
		t.Fatal(p)
	}
	if PlanTransition(a, b, rate, 0, 19999, 40000).Kind != "" {
		t.Fatal("short")
	}
	clear(b.Energy[100:390])
	if plan(a, b).Kind == "bass" {
		t.Fatal("hole not handled")
	}
}
func TestEqualPowerTrim(t *testing.T) {
	x, y := make([]float32, 32000), make([]float32, 32000)
	for i := 0; i < 24000; i++ {
		x[i] = .25
		y[i+8000] = .25
	}
	p := PlanTransition(Analyze(x, 8000, 1), Analyze(y, 8000, 1), 8000, 2, 4000, 4000)
	z := p.Mix(x, y, 8000, 1)
	if p.StartB != 8000 || p.StartA != 8000 || len(z) != 16000 || math.Abs(float64(z[8000])-.25*math.Sqrt2) > .001 {
		t.Fatal(p)
	}
}

func TestGlideKeepsPitch(t *testing.T) {
	const rate = 44100
	const pitch = 440
	x := make([]float32, rate*8)
	for i := range x {
		x[i] = .34 * float32(math.Sin(2*math.Pi*pitch*float64(i)/rate))
	}
	for _, speed := range []float64{.93, 1.08} {
		frames := int(math.Round(2 * float64(len(x)) / (1 + speed)))
		y := glide(x, frames, rate, 1, 1, speed)
		if len(y) != frames {
			t.Fatal("unexpected output length")
		}
		// Allow the priming and splice windows at the edges. A resampler would
		// shift this tone by around 30 Hz near the end of the ramp.
		for start := rate / 2; start+rate < frames-rate/4; start += rate {
			crossings := 0
			var energy float64
			for i := start; i < start+rate; i++ {
				if y[i-1] < 0 && y[i] >= 0 {
					crossings++
				}
				energy += float64(y[i]) * float64(y[i])
			}
			t.Logf("speed %.2f second %d: %d Hz", speed, start/rate, crossings)
			if math.Abs(float64(crossings-pitch)) > 2 || !(energy > 100) {
				t.Fatal("pitch shift or silence")
			}
		}
	}
}

func TestGridRejectsContinuousTones(t *testing.T) {
	const rate = 44100
	x := make([]float32, rate*12)
	for _, hz := range []float64{40, 60, 65, 80, 110, 220, 440, 523.25, 1895} {
		for i := range x {
			x[i] = float32(.4 * math.Sin(float64(i)*2*math.Pi*hz/rate))
		}
		a := Analyze(x, rate, 1)
		t.Logf("steady %.2f Hz: BPM %.2f confidence %.2f", hz, a.BPM, a.Confidence)
		if plan := PlanTransition(a, a, rate, 0, 50000, 50000); plan.Kind == "beat" {
			t.Errorf("false beat at %.2f Hz", hz)
		}
	}
}

func TestBeatWindows(t *testing.T) {
	const rate = 8000
	for _, c := range []struct{ seconds, beats int }{{7, 8}, {12, 16}, {24, 32}} {
		a, b := Analyze(rhythm(rate, 120, c.seconds), rate, 1), Analyze(rhythm(rate, 124, c.seconds), rate, 1)
		plan := PlanTransition(a, b, rate, 0, 50000, 50000)
		t.Logf("available %ds: %s", c.seconds, plan.Label(rate))
		if plan.Beats != c.beats {
			t.Errorf("want %d beats", c.beats)
		}
	}
}

func TestCoherenceAndMono(t *testing.T) {
	const n = 16000
	x, y := make([]float32, n), make([]float32, n)
	for i := range x {
		x[i] = float32(.45 * math.Sin(float64(i)*.45))
	}
	p := Plan{Kind: "bass", Frames: n, FramesA: n, FramesB: n}
	for _, sign := range []float32{1, -1} {
		for i := range x {
			y[i] = x[i] * sign
		}
		z := p.Mix(x, y, 8000, 1)
		if z[0] != x[0] || math.Abs(float64(z[n-1]-y[n-1])) > 1e-6 {
			t.Fatal("edge")
		}
		for _, v := range z {
			if math.Abs(float64(v)) > .46 {
				t.Fatal("gain", sign, v)
			}
		}
	}
}

// Measure the *rendered* pulse trains independently. No planner confidence,
// score, source projection or timing metadata enters the onset detector.
func TestRenderedBeatAlignment(t *testing.T) {
	for _, rate := range []int{8000, 44100, 48000} {
		a, b := rhythm(rate, 120, 24), rhythm(rate, 124, 24)
		plan := PlanTransition(Analyze(a, rate, 1), Analyze(b, rate, 1), rate, 0, 32000, 32000)
		if plan.Kind != "beat" {
			t.Fatalf("no beat plan at %d: %+v", rate, plan)
		}
		stereo := func(mono []float32, side int) []float32 {
			out := make([]float32, len(mono)*2)
			for i, v := range mono {
				out[2*i+side] = v
			}
			return out
		}
		pcm := plan.Mix(stereo(a, 0), stereo(b, 1), rate, 2)
		detect := func(side int) []int {
			var at []int
			last := -rate
			for i := plan.Frames / 4; i < plan.Frames*3/4; i++ {
				if i-last < rate/3 || pcm[2*i+side]-pcm[2*i+side-2] < .11 {
					continue
				}
				at = append(at, i)
				last = i
			}
			return at
		}
		x, y := detect(0), detect(1)
		var delta []int
		for _, i := range x {
			best := rate
			for _, j := range y {
				best = min(best, int(math.Abs(float64(i-j))))
			}
			if best < rate/4 {
				delta = append(delta, best)
			}
		}
		slices.Sort(delta)
		if len(delta) < 12 {
			t.Fatalf("paired %d of %d and %d", len(delta), len(x), len(y))
		}
		p95 := 1000 * float64(delta[(len(delta)*95-1)/100]) / float64(rate)
		t.Logf("rate=%d measured=%d p50=%.2f ms p95=%.2f ms", rate, len(delta), 1000*float64(delta[len(delta)/2])/float64(rate), p95)
		if p95 > 45 {
			t.Error("attacks not locked", delta)
		}
	}
}
