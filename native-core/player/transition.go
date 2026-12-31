package player

import (
	"errors"
	"math"
	"time"

	"github.com/InkCitrus/apple-music-native-core/automix"
	"github.com/InkCitrus/apple-music-native-core/catalog"
	"github.com/InkCitrus/apple-music-native-core/codec"
)

// Control-plane fields are protected by p.mu. The output clock, not the
// decoder (up to two seconds ahead), determines the visible track change.
type handoff struct {
	offline              bool
	id                   string
	duration, offset, at int64
	format               codec.Format
}

func (p *Player) promote(j *job) {
	h := j.pending
	if h == nil || j.sink == nil || int64(j.sink.Position()*1000) < h.at {
		return
	}
	p.state.PreviousID, p.state.TrackID = p.state.TrackID, h.id
	p.state.Duration, p.state.Format = h.duration, &h.format
	p.state.Offline = h.offline
	p.state.Position = 0
	j.offset = h.offset
	j.pending = nil
	j.stage = DSPStage{}
}
func validNext(current, id string) bool {
	return current != id && (catalogID.MatchString(id) || catalog.IsLibraryID(id))
}
func (j *job) cancelNext() {
	if j.next != nil {
		j.next.cancel()
		j.next = nil
	}
	j.mixing = false
	if j.pending == nil {
		j.stage = DSPStage{}
	}
}

// Called with p.mu held. ready publishes either the format and packet channel,
// or the terminal startup error. Never read a running decoder's error field.
func (j *job) standbyStatus(current codec.Format) string {
	d := j.next
	select {
	case <-d.ready:
		if d.packets == nil {
			if errors.Is(d.err, catalog.ErrTrackUnavailable) {
				return "trackUnavailable"
			}
			return "failed"
		}
		if j.outputInfo != nil && j.outputInfo.Mode == "exclusive" && !compatible(current, d.format) {
			return "incompatible"
		}
		if len(d.packets) > 0 || j.mixing {
			return "ready"
		}
	default:
	}
	return "preparing"
}

func (p *Player) SetNext(current, id string) error {
	if id != "" && !validNext(current, id) {
		return errors.New("invalid")
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	j := p.job
	if j == nil || p.state.Live || current != p.state.TrackID || j.pending != nil || j.ctx.Err() != nil {
		return nil
	}
	if j.nextID != id {
		j.cancelNext()
		j.nextID = id
	}
	return nil
}

func (p *Player) schedule(j *job, resolver Resolver) (*deck, CrossfadeConfig) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.promote(j)
	cfg := p.Crossfade()
	if j.nextID == "" || p.state.Status == "paused" || j.ctx.Err() != nil || p.job != j || j.pending != nil {
		return nil, cfg
	}
	if j.next == nil {
		secs := 3
		switch cfg.Mode {
		case CrossfadeModeAuto:
			secs = 150
		case CrossfadeModeManual:
			secs = cfg.Seconds + 5
		}
		j.next = p.startDeck(j, resolver, j.nextID, 0, nil, secs)
	}
	if j.next.usable() && compatible(j.next.format, *p.state.Format) {
		short := cfg.Mode == CrossfadeModeAuto && min(p.state.Duration, j.next.duration) < 20000
		if cfg.Mode == CrossfadeModeOff || short {
			j.stage = DSPStage{Kind: "gapless", Name: "Gapless"}
		}
	}
	return j.next, cfg
}

type mixer struct {
	p      *Player
	j      *job
	format codec.Format
	eq     *audioPipeline
}

// Small writes keep controls responsive during a long mixed passage.
func (m *mixer) write(data []byte, final bool) error {
	for len(data) > 0 || final {
		n := min(len(data), blockFrames*frameSize(m.format))
		pcm := m.eq.process(nil, data[:n], 0, m.p.eqConfig.Load(), final && n == len(data))
		if len(pcm) > 0 {
			if err := m.p.writeOutput(m.j, m.format, pcm); err != nil {
				return err
			}
		}
		data = data[n:]
		if len(data) == 0 {
			break
		}
	}
	return nil
}

func (p *Player) render(j *job, resolver Resolver, id, quality string, ahead *preparedTrack) (codec.Format, error) {
	d := j.prepared
	j.prepared = nil
	if d == nil {
		d = p.startDeck(j, resolver, id, j.offset, ahead, 1)
	} else if ahead != nil {
		ahead.cancel()
	}
	defer func() { d.cancel() }()
	select {
	case <-j.ctx.Done():
		return codec.Format{}, j.ctx.Err()
	case <-d.ready:
	}
	f := d.format
	if d.packets == nil {
		return f, d.err
	}
	p.mu.Lock()
	p.state.Offline = d.offline
	p.state.Duration = d.duration
	j.rate = f.SampleRate
	p.mu.Unlock()
	if err := p.openOutput(j, f); err != nil {
		return f, err
	}
	m := mixer{p, j, f, newAudioPipeline(f, "", "", "", false, false)}
	rate, fs := int(f.SampleRate), frameSize(f)
	for {
		var tail []byte
		for !d.done {
			pcm, err := d.read(p, j.ctx, f)
			if err != nil {
				if d.done {
					j.keysSuspect = d.suspect
				}
				return f, err
			}
			next, cfg := p.schedule(j, resolver)
			// Decode the final window ahead of the DAC. The sliding bound also
			// handles inaccurate catalog durations and long periods of silence.
			seconds := 0
			if next != nil && !d.done {
				switch cfg.Mode {
				case CrossfadeModeAuto:
					if d.duration >= 20000 {
						seconds = 24
					}
				case CrossfadeModeManual:
					seconds = cfg.Seconds + 3
				}
			}
			if seconds > 0 && d.duration > 0 && d.offset+d.norm.framesIn*1000/int64(d.format.SampleRate) < d.duration-int64(seconds+1)*1000 {
				seconds = 0
			}
			if len(tail) == 0 && seconds == 0 {
				if err = m.write(pcm, false); err != nil {
					return f, err
				}
			} else {
				tail = append(tail, pcm...)
				if !d.done {
					flush := len(tail) - seconds*rate*fs
					if flush > 0 {
						if err = m.write(tail[:flush], false); err != nil {
							return f, err
						}
						tail = tail[flush:]
					}
				}
			}
		}
		d.cancel()
		next, head, err := m.transition(d, tail, resolver)
		if err != nil {
			return f, err
		}
		if next == nil {
			return f, m.write(nil, true)
		}
		d = next
		if err = m.write(head, false); err != nil {
			return f, err
		}
	}
}

func unpack(b []byte, f codec.Format) []float32 {
	w := int(f.Bits / 8)
	scale := math.Ldexp(1, 1-int(f.Bits))
	out := make([]float32, len(b)/w)
	for i := range out {
		out[i] = float32(sample(b[i*w:], w) * scale)
	}
	return out
}
func pack(x []float32, f codec.Format) []byte {
	w := int(f.Bits / 8)
	scale := math.Ldexp(1, int(f.Bits)-1)
	out := make([]byte, len(x)*w)
	for i, v := range x {
		writeSample(out[i*w:], w, int32(max(-scale, min(scale-1, math.Round(float64(v)*scale)))))
	}
	return out
}

func (m *mixer) transition(a *deck, tail []byte, resolver Resolver) (*deck, []byte, error) {
	p, j, f := m.p, m.j, m.format
	finish := func(rest []byte) (*deck, []byte, error) { return nil, nil, m.write(rest, false) }
	b, cfg := p.schedule(j, resolver)
	if b == nil {
		return finish(tail)
	}
	// Never wait on an unavailable next track beyond the output cushion.
	if !b.usable() {
		deadline := time.NewTimer(120 * time.Millisecond)
		defer deadline.Stop()
		tick := time.NewTicker(time.Millisecond)
		defer tick.Stop()
		for !b.usable() {
			select {
			case <-j.ctx.Done():
				return nil, nil, j.ctx.Err()
			case <-b.ctx.Done():
				return finish(tail)
			case <-deadline.C:
				return finish(tail)
			case <-tick.C:
			}
		}
	}
	p.mu.Lock()
	if j.next != b || (j.outputInfo.Mode == "exclusive" && !compatible(f, b.format)) {
		p.mu.Unlock()
		return finish(tail)
	}
	j.mixing = true
	p.mu.Unlock()
	rate, ch, fs := int(f.SampleRate), int(f.Channels), frameSize(f)
	var head []byte
	var plan automix.Plan
	var mix []byte
	if len(tail) > 0 && cfg.Mode != CrossfadeModeOff {
		seconds := cfg.Seconds + 3
		if cfg.Mode == CrossfadeModeAuto {
			seconds = 24
		}
		for len(head) < rate*seconds*fs && len(b.packets) > 0 {
			pcm, err := b.read(p, j.ctx, f)
			if err != nil {
				return finish(tail)
			}
			head = append(head, pcm...)
		}
		if len(head) > 0 {
			x, y := unpack(tail, f), unpack(head, f)
			left, right := automix.Analyze(x, rate, ch), automix.Analyze(y, rate, ch)
			plan = automix.PlanTransition(left, right, rate, cfg.Seconds, a.duration, b.duration)
			if samples := plan.Mix(x, y, rate, ch); samples != nil {
				mix = pack(samples, f)
			} else {
				plan = automix.Plan{}
			}
		}
	}
	prefix := len(tail)
	if len(mix) > 0 {
		prefix = plan.StartA * fs
	} else {
		// With no overlap the last write of A can also be the last
		// chance to report the fallback before the output clock advances.
		p.mu.Lock()
		if j.next == b {
			j.stage = DSPStage{Kind: "gapless", Name: "Gapless"}
		}
		p.mu.Unlock()
	}
	if err := m.write(tail[:prefix], false); err != nil {
		return nil, nil, err
	}
	tail = tail[prefix:]
	p.mu.Lock()
	if j.next != b || j.ctx.Err() != nil {
		p.mu.Unlock()
		return finish(tail)
	}
	if len(mix) > 0 {
		j.stage = DSPStage{Kind: "transition", Name: plan.Label(rate)}
	}
	p.mu.Unlock()
	for written := 0; written < len(mix); {
		if b.ctx.Err() != nil {
			consumed := (written / fs) * plan.FramesA / plan.Frames
			return finish(tail[consumed*fs:])
		}
		end := min(len(mix), written+blockFrames*fs)
		if err := m.write(mix[written:end], false); err != nil {
			return nil, nil, err
		}
		written = end
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if j.next != b || j.ctx.Err() != nil {
		return nil, nil, j.ctx.Err()
	}
	j.mixing = false
	j.next, j.nextID = nil, ""
	consumed := plan.StartB + plan.FramesB
	at := j.frames * 1000 / int64(rate)
	j.pending = &handoff{b.offline, b.id, b.duration, int64(consumed)*1000/int64(rate) - at, at, b.format}
	p.promote(j)
	return b, head[consumed*fs:], nil
}
