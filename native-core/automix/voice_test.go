package automix

import (
	"math"
	"testing"
)

func TestTimingBoundsAndMapping(t *testing.T) {
	for _, bad := range []Timing{{Spans: make([][4]int64, 1025)}, {Spans: [][4]int64{{10, 20, 0, 90}, {5, 8, 2, 70}}}, {Spans: [][4]int64{{0, 1, 3, 80}}}, {Spans: [][4]int64{{0, 1300, 1, 90}}}} {
		if bad.Valid(1000) {
			t.Fatal("unsafe span")
		}
	}
	for _, rate := range []int{44100, 48000, 96000, 192000} {
		p := Profile{Step: rate / 20, Curve: make([]Slice, 40)}
		v := p.Fuse(Timing{Spans: [][4]int64{{11500, 12000, 0, 90}, {11600, 11900, 2, 60}}}, int64(11*rate), rate)
		if v.Curve[9].Lead != 0 || v.Curve[10].Lead != .9 || v.Curve[13].Backing != .6 || v.Curve[20].Lead != 0 || p.Curve[10].Lead != 0 {
			t.Fatal(rate)
		}
	}
}

// Common labels for all three detectors. Timed text deliberately misses quiet
// speech. The instrument names describe timbral proxies, not recordings.
func TestVoiceAblation(t *testing.T) {
	const rate = 8000
	var failures [3]int
	for k, name := range []string{"rap", "quiet", "guitar", "synth", "sax", "clap", "instrumental"} {
		x := make([]float32, rate*4)
		for i := range x {
			s := float64(i) / rate
			a := 2 * math.Pi * s
			v := math.Sin(a*300 + .4*math.Sin(a*6))
			switch k {
			case 0, 1:
				if s < 1 || s >= 3 {
					continue
				}
				v = (v + .45*math.Sin(a*601) + .3*math.Sin(a*1837)) * (.5 + .45*math.Sin(a*5))
				if k == 1 {
					v *= .012
				}
			case 2:
				v *= math.Exp(-math.Mod(s, .4) * 9)
			case 3:
				v = math.Copysign(.8, v)
			case 4:
				v += .4 * math.Sin(a*601)
			case 5:
				v = math.Sin(a*1777) * math.Exp(-math.Mod(s, .4)*70)
			default:
				v = math.Sin(a * 55)
			}
			x[i] = float32(v * .3)
		}
		timing := Timing{}
		if k == 0 {
			timing.Spans = [][4]int64{{1000, 3000, 0, 95}}
		}
		p := Describe(x, rate, 1).Fuse(timing, 0, rate)
		var wrong [3]int
		for i, f := range p.Curve {
			actual := k < 2 && i >= 20 && i < 60
			for j, detected := range []bool{f.Lead > .5, f.Audio > .35, f.Lead > .5 || f.Audio > .65} {
				if detected != actual {
					wrong[j]++
					failures[j]++
				}
			}
		}
		t.Logf("%s errors/80 text audio both %v", name, wrong)
	}
	t.Log("errors/560", failures)
}
