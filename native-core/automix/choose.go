package automix

import "math"

// Map an output sample back through the same integral as am_glide. Both
// decks have the same normalized trajectory when locked to a common pulse.
func (p Plan) SourceFrames(output int) (int, int) {
	t := float64(output) / float64(max(1, p.Frames))
	if p.Kind == "beat" {
		t = t * (2*p.BPMa + (p.BPMb-p.BPMa)*t) / (p.BPMa + p.BPMb)
	}
	return p.StartA + int(math.Round(t*float64(p.FramesA))), p.StartB + int(math.Round(t*float64(p.FramesB)))
}

func (p Profile) at(frame int) Slice {
	if frame < 0 || p.Step == 0 || frame/p.Step >= len(p.Curve) {
		return Slice{}
	}
	return p.Curve[frame/p.Step]
}
func (p Profile) voice(f Slice) float64 {
	v := max(f.Lead, .48*f.Backing)
	if !p.Instrumental {
		v = max(v, f.Audio*f.Confidence)
	}
	return float64(v)
}

// Measure confidence, accent drift and section energy at the proposed cut.
func (a Analysis) local(start, end, rate int) (drift, accent float64) {
	if a.BPM == 0 || a.Step == 0 {
		return
	}
	beat := 60 * float64(rate) / a.BPM
	var prev, weight, dev float64
	for pos := float64(a.Beat) + math.Ceil(float64(start-a.Beat)/beat)*beat; pos < float64(end); pos += beat {
		frame := int(pos) / a.Step
		best := frame
		for i := max(0, frame-1); i <= min(len(a.Curve)-1, frame+1); i++ {
			if best >= len(a.Curve) || a.Curve[i].Attack > a.Curve[best].Attack {
				best = i
			}
		}
		if best >= len(a.Curve) {
			break
		}
		power := float64(a.Curve[best].Attack)
		if power <= .002 {
			continue
		}
		if prev > 0 && float64(best)-prev < 1.5*beat/float64(a.Step) {
			dev += power * math.Abs((float64(best)-prev)*float64(a.Step)/beat-1)
			weight += power
		}
		prev = float64(best)
		if math.Abs(math.Remainder(pos-float64(a.Downbeat), beat*4)) < beat*.1 {
			accent += power
		}
	}
	return dev / max(.001, weight), accent / max(.001, weight)
}

func score(a, b Analysis, p Plan, rate int) (float64, string) {
	endA, endB := p.StartA+p.FramesA, p.StartB+p.FramesB
	if p.StartA < a.First || p.StartB > b.First || endA != a.Last || endB > b.Last ||
		a.hole(p.StartA, endA) || b.hole(p.StartB, endB) {
		return -1, "gap"
	}
	// Do not trim a labelled breath/phrase or fade its first/last syllable.
	for i, f := range a.Curve {
		if i*a.Step >= endA-rate/10 && max(f.Lead, f.Backing) >= .7 {
			return -1, "phrase"
		}
	}
	for i, f := range b.Curve {
		if i*b.Step > p.StartB+rate/10 {
			break
		}
		if max(f.Lead, f.Backing) >= .7 {
			return -1, "phrase"
		}
	}
	s := map[string]float64{"fade": 3, "bass": 6, "beat": 8}[p.Kind]
	if p.Kind == "fade" && p.Frames < rate {
		s -= .6
	}
	if p.Kind == "beat" {
		da, aa := a.local(p.StartA, endA, rate)
		db, ab := b.local(p.StartB, endB, rate)
		if max(da, db) > .16 {
			return -1, "drift"
		}
		s += float64(p.Beats)/8 - 8*math.Abs(p.BPMa/p.BPMb-1) - 4*(da+db) + min(.6, aa+ab)
	}
	if a.Step == 0 || b.Step == 0 {
		return s, ""
	}
	var ca, cb [12]float64
	var conflict, longest, run, masked, clash, solo float64
	const dt = .025
	for i := 0; i < p.Frames; i += max(1, rate/40) {
		fa, fb := p.SourceFrames(i)
		x, y := a.at(fa), b.at(fb)
		gb, ga := math.Sincos(math.Pi * .5 * float64(i) / float64(p.Frames-1))
		va, vb := a.voice(x), b.voice(y)
		if va > .5 && ga < .30 || vb > .5 && gb < .30 {
			masked += dt
		}
		if min(va, vb) > .4 && min(va*ga, vb*gb) > .22 {
			conflict += dt * math.Sqrt(va*vb*ga*gb)
			run += dt
			longest = max(longest, run)
		} else {
			run = 0
		}
		if va*ga > .55 && vb < .2 || vb*gb > .55 && va < .2 {
			solo += dt
		}
		s -= .002 * min(va*ga, vb*gb)
		if x.Low > x.Mid && y.Low > y.Mid && x.Attack > .1 && y.Attack > .1 {
			clash += dt * ga * gb
		}
		for j := range ca {
			ca[j] += float64(x.Chroma[j]) * ga * gb
			cb[j] += float64(y.Chroma[j]) * ga * gb
		}
	}
	if conflict > .035 || longest > .075 || masked > .10 {
		return -1, "phrase"
	}
	var xy, xx, yy, ma, mb, sa, sb float64
	for j := range ca {
		xx += ca[j] * ca[j]
		yy += cb[j] * cb[j]
		xy += ca[j] * cb[j]
		ma = max(ma, ca[j])
		mb = max(mb, cb[j])
		sa += ca[j]
		sb += cb[j]
	}
	if ma > .25*sa && mb > .25*sb && xx*yy > 1e-8 {
		s -= 1.1 * (1 - xy/math.Sqrt(xx*yy))
	}
	return s - 5*masked - 8*conflict - 2*longest - min(.6, clash) + min(.5, solo*.15), ""
}

// Deterministic tie break: insert cheaper, shorter options first. Only the
// confirmed silent prefix may be moved; no beat alignment discards music.
func choose(a, b Analysis, rate int) Plan {
	best := Plan{Reason: "protected"}
	high, second := 0., -2.
	alternative := ""
	phrase := false
	offer := func(p Plan) {
		if p.Frames < rate/2 {
			return
		}
		value, reason := score(a, b, p, rate)
		if reason == "phrase" {
			phrase = true
		}
		if value > high {
			second, alternative = high, best.Kind
			best, high = p, value
		} else if value > second {
			second, alternative = value, p.Kind
		}
	}
	simple := func(kind string, n int) {
		n = min(n, a.Last-a.First, b.Last-b.First)
		for _, lead := range []int{0, min(b.First, rate/3)} {
			offer(Plan{Kind: kind, StartA: a.Last - n, StartB: b.First - lead, Frames: n, FramesA: n, FramesB: n})
			if b.First == 0 {
				break
			}
		}
	}
	simple("fade", rate*2)
	simple("bass", rate*6)
	if min(a.Confidence, b.Confidence) > .32 && a.BPM > 0 {
		for _, bpm := range []float64{b.BPM, b.BPM / 2, b.BPM * 2} {
			if math.Abs(bpm/a.BPM-1) > .095 {
				continue
			}
			sa, sb := 60*float64(rate)/a.BPM, 60*float64(rate)/bpm
			for _, beats := range []int{8, 16, 32} {
				for _, stride := range []int{4, 1} {
					aa, bb := a.Downbeat, b.Downbeat
					if stride == 1 {
						aa, bb = a.Beat, b.Beat
					}
					for _, startB := range []int{b.First, max(0, b.First-rate/3)} {
						// Move A earlier to land the initial B transient on
						// its grid. Extend both excerpts through the last A frame.
						base := float64(aa) - float64(bb-startB)*sa/sb
						span := sa * float64(stride)
						k := math.Floor((float64(a.Last) - sa*float64(beats) - base + float64(a.Hop)) / span)
						startA := min(a.Last-1, int(math.Round(base+k*span)))
						na := a.Last - startA
						nb := int(math.Round(float64(na) * sb / sa))
						offer(Plan{Kind: "beat", StartA: startA, StartB: startB, FramesA: na, FramesB: nb, Frames: int(math.Round(float64(na) * 2 * a.BPM / (a.BPM + bpm))), Beats: beats, BPMa: a.BPM, BPMb: bpm})
						if b.First == 0 {
							break
						}
					}
				}
			}
		}
	}
	if phrase {
		simple("fade", rate*3/4)
		simple("fade", rate/2)
		best.Reason = "phrase"
	}
	best.Alternative = alternative
	return best
}
