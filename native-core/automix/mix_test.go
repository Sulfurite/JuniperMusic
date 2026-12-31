package automix

import (
	"math"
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
