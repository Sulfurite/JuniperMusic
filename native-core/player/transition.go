package player

import (
	"errors"
	"math"
	"time"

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

func outputFrame(j *job) int64 {
	return int64(math.Round(max(0, j.sink.Position()) * float64(j.rate)))
}

func (p *Player) promote(j *job) {
	h := j.pending
	if h == nil || j.sink == nil || outputFrame(j) < h.at {
		return
	}
	p.state.PreviousID, p.state.TrackID = p.state.TrackID, h.id
	p.state.Duration, p.state.Format = h.duration, &h.format
	p.state.Offline = h.offline
	p.state.Entry = j.pair.Next
	p.state.JoinedMs = h.at * 1000 / int64(j.rate)
	j.pair = Entries{Current: p.state.Entry}
	p.state.Position = 0
	j.offset = h.offset
	j.pending = nil
	j.stage = DSPStage{}
}

type Entries struct {
	Current  uint64 `json:"entry"`
	Next     uint64 `json:"nextEntry"`
	Preserve string `json:"preserve"`
}

func (e Entries) valid(current, id string) bool {
	return (current != id || e.Next != 0 && e.Current != 0 && e.Next != e.Current) && (catalogID.MatchString(id) || catalog.IsLibraryID(id))
}
func (j *job) cancelNext() {
	if j.next != nil {
		j.next.cancel()
		j.next = nil
	}
	j.mixing = false
	j.phase = ""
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
			return classify(d.err)
		}
		if j.outputInfo != nil && j.outputInfo.Mode == "exclusive" && !compatible(current, d.format) {
			return "incompatible"
		}
		if j.phase != "" {
			return j.phase
		}
		if d.buffered() {
			return "ready"
		}
		if len(d.packets) > 0 {
			return "buffering"
		}
		return "opened"
	default:
	}
	return "preparing"
}

func (p *Player) SetNext(current, id string) error {
	return p.SetNextEntry(current, id, Entries{})
}
func (p *Player) SetNextEntry(current, id string, pair Entries) error {
	if id != "" && !pair.valid(current, id) {
		return errors.New("invalid")
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	j := p.job
	if j == nil || p.state.Live || current != p.state.TrackID || j.pending != nil || j.ctx.Err() != nil {
		return nil
	}
	if pair.Current != 0 && pair.Current != p.state.Entry {
		return nil
	}
	if j.nextID != id || j.pair != pair {
		j.pair = pair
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
	if cfg.Mode == CrossfadeModeAuto && (j.pair.Preserve == "album" || j.pair.Preserve == "natural") {
		cfg = CrossfadeConfig{Mode: CrossfadeModeOff}
	}
	if j.nextID == "" || p.state.Status == "paused" || j.ctx.Err() != nil || p.job != j || j.pending != nil {
		return nil, cfg
	}
	if j.next == nil {
		secs := 3
		switch cfg.Mode {
		case CrossfadeModeAuto:
			secs = 26
		case CrossfadeModeManual:
			secs = cfg.Seconds + 5
		}
		j.next = p.startDeck(j, resolver, j.nextID, 0, nil, secs)
	}
	if j.next.buffered() && p.state.Format != nil && compatible(j.next.format, *p.state.Format) {
		short := cfg.Mode == CrossfadeModeAuto && min(p.state.Duration, j.next.duration) < 20000
		if cfg.Mode == CrossfadeModeOff || short {
			j.stage = DSPStage{Kind: "gapless", Name: "Gapless", Detail: j.pair.Preserve}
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
	defer func() {
		p.mu.Lock()
		if j.keep != d {
			d.cancel()
		}
		p.mu.Unlock()
	}()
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
	if p.targetLUFS.Load() != 0 {
		p.loudnessMu.Lock()
		if !p.loudness.loaded {
			p.loudness.load(p.config.Native.Profile)
		}
		p.loudnessMu.Unlock()
	}
	if err := p.openOutput(j, f); err != nil {
		return f, err
	}
	m := mixer{p, j, f, newAudioPipeline(f, "", "", "", false, false)}
	rate, fs := int(f.SampleRate), frameSize(f)
	for {
		var tail []byte
		started := time.Now()
		var decoded int
		for !d.done {
			// Only hold the tail while the output has enough PCM. In particular
			// never block on a network read with playable frames in hand.
			for len(tail) > 0 && len(d.packets) == 0 && !d.complete.Load() && (m.clocked() || !d.offline) {
				if m.cushion() < 450*time.Millisecond || (!d.offline && !m.clocked()) {
					n := min(len(tail), blockFrames*fs)
					if err := m.write(tail[:n], false); err != nil {
						return f, err
					}
					tail = tail[n:]
					continue
				}
				select {
				case <-j.ctx.Done():
					return f, j.ctx.Err()
				case <-time.After(2 * time.Millisecond):
				}
			}
			pcm, err := d.read(p, j.ctx, f)
			decoded += len(pcm) / fs
			if err != nil {
				if d.done {
					j.keysSuspect = d.suspect
				}
				return f, err
			}
			p.rememberPCM(j, d, pcm, f)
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
			if cfg.Mode == CrossfadeModeAuto {
				seconds = min(seconds, windowSeconds(f))
			}
			if seconds > 0 && d.duration > 0 && d.offset+d.norm.framesIn*1000/int64(d.format.SampleRate) < d.duration-int64(seconds+1)*1000 {
				seconds = 0
			}
			if len(tail) == 0 && seconds == 0 {
				if err = m.write(pcm, false); err != nil {
					return f, err
				}
			} else {
				if tail == nil {
					tail = make([]byte, 0, seconds*rate*fs+blockFrames*fs*2)
				}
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
		p.mu.Lock()
		j.recent = recentPCM{}
		p.mu.Unlock()
		d.cancel()
		next, head, err := m.transition(d, tail, resolver, float64(decoded)/float64(rate)/max(.001, time.Since(started).Seconds()))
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
