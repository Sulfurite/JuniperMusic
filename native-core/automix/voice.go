package automix

import "math"

// Timing contains no text, titles, provider headers or user display offsets.
// [source start ms, end ms, lead/duet/backing, confidence percent].
type Timing struct {
	Instrumental bool       `json:"instrumental"`
	Spans        [][4]int64 `json:"spans"`
}

func (t Timing) Valid(duration int64) bool {
	if len(t.Spans) > 1024 || (t.Instrumental && len(t.Spans) > 0) {
		return false
	}
	last := int64(-1)
	if duration <= 0 {
		duration = 86400000
	}
	for _, s := range t.Spans {
		if s[0] < 0 || s[0] < last || s[1] <= s[0] || s[1] > min(duration+250, 86400000) ||
			s[2] < 0 || s[2] > 2 || s[3] <= 0 || s[3] > 100 {
			return false
		}
		last = s[0]
	}
	return true
}

type Slice struct {
	Low, Mid, High, Attack, Pitch    float32
	Chroma                           [12]float32
	Audio, Confidence, Lead, Backing float32
}
type Profile struct {
	Step         int
	Curve        []Slice
	Instrumental bool
}

// Downsample only a private analysis copy to ~8 kHz, averaging the samples
// of each decimation bin. The 50 ms hop also bounds the voice work at Hi-Res.
func Describe(x []float32, rate, ch int) Profile {
	step := rate / 20
	p := Profile{Step: step, Curve: make([]Slice, (len(x)/ch+step-1)/step)}
	var coefficients [12]float64
	for i := range coefficients {
		coefficients[i] = 2 * math.Cos(2*math.Pi*261.625565*math.Exp2(float64(i)/12)/8000)
	}
	var prev Slice
	for i := range p.Curve {
		frame := x[i*step*ch : min(len(x), (i+1)*step*ch)]
		var mono [400]float64
		var mid, side, low, hi, smooth, slope, energy float64
		for n := range mono {
			var l, r float64
			start, end := n*step/400, (n+1)*step/400
			for k := start * ch; k < min(len(frame), end*ch); k += ch {
				l += float64(frame[k])
				r += float64(frame[k+ch-1])
			}
			scale := .5 / float64(end-start)
			v, s := (l+r)*scale, (l-r)*scale
			mono[n] = v
			energy += v * v
			side += s * s
			smooth += .115 * (v - smooth)
			slope += .72 * (v - slope)
			low += smooth * smooth
			mid += (slope - smooth) * (slope - smooth)
			hi += (v - slope) * (v - slope)
		}
		f := &p.Curve[i]
		f.Low, f.Mid, f.High = float32(math.Sqrt(low)), float32(math.Sqrt(mid)), float32(math.Sqrt(hi))
		f.Attack = max(0, f.Low-prev.Low) + max(0, f.Mid-prev.Mid) + max(0, f.High-prev.High)
		if energy > 1e-6 {
			for j, c := range coefficients {
				u, v := 0., 0.
				for _, s := range mono {
					u, v = s+c*u-v, u
				}
				f.Chroma[j] = float32(math.Sqrt(max(0, u*u+v*v-c*u*v)))
			}
			// Normalized short-lag harmonicity, including quiet passages.
			var strongest float64
			for lag := 18; lag <= 100; lag += 2 {
				var dot, power float64
				for n := lag; n < len(mono); n += 4 {
					a, b := mono[n], mono[n-lag]
					dot += a * b
					power += a*a + b*b
				}
				if q := 2 * dot / (power + 1e-12); q > strongest {
					strongest = q
					f.Pitch = 8000 / float32(lag)
				}
			}
			center := energy / (energy + side)
			motion := math.Abs(float64(f.Mid-prev.Mid)) / (.001 + float64(f.Mid+prev.Mid))
			pitchChange := math.Abs(float64(f.Pitch-prev.Pitch)) / max(1, float64(f.Pitch))
			flux := float64(f.Attack) / (.01 + math.Sqrt(energy))
			speech := min(1, motion*3+min(.3, flux))
			vowel := strongest * min(1, .15+pitchChange*4+motion*3)
			presence := min(1, math.Sqrt(mid/(energy+1e-10))*1.6)
			f.Audio = float32(center * presence * min(1, .65*vowel+.65*speech))
			f.Confidence = float32(.35 * center)
		}
		prev = *f
	}
	return p
}

// Fuse copies only the curve. A late hint cannot alter cached analysis.
// Stereo/speech heuristics never supply the confidence of an annotated word.
func (p Profile) Fuse(t Timing, origin int64, rate int) Profile {
	p.Instrumental = t.Instrumental
	if len(t.Spans) == 0 {
		return p
	}
	p.Curve = append([]Slice(nil), p.Curve...)
	count, match, elsewhere := 0, 0, 0
	for _, span := range t.Spans {
		start := max(0, int(span[0]*int64(rate)/1000-origin)/p.Step)
		end := min(len(p.Curve), int((span[1]*int64(rate)/1000-origin+int64(p.Step)-1)/int64(p.Step)))
		for k := start; k < end; k++ {
			f := &p.Curve[k]
			dst := &f.Lead
			if span[2] == 2 {
				dst = &f.Backing
			}
			*dst = max(*dst, float32(span[3])/100)
		}
	}
	for _, f := range p.Curve {
		if f.Lead > 0 || f.Backing > 0 {
			count++
			if f.Audio > .22 {
				match++
			}
		} else if f.Audio > .55 {
			elsewhere++
		}
	}
	if count >= 30 && match*10 < count && elsewhere > count/2 {
		for i := range p.Curve {
			p.Curve[i].Lead *= .65
			p.Curve[i].Backing *= .65
		}
	}
	return p
}
