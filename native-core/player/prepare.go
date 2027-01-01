package player

import (
	"fmt"
	"github.com/InkCitrus/apple-music-native-core/audio"
	"github.com/InkCitrus/apple-music-native-core/automix"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"time"
)

// At most 12 MiB per float excerpt. The analysis horizon, queued source
// frames, post-roll and the requested overlap are independent quantities.
func windowSeconds(f codec.Format) int {
	return min(24, (12<<20)/(4*int(f.Channels)*int(f.SampleRate)))
}

func (d *deck) buffered() bool {
	return d.usable() && (d.complete.Load() || len(d.packets)*blockFrames >= int(d.format.SampleRate)*3/4)
}

type queueClock interface{ Stats() audio.Stats }

func (m *mixer) clocked() bool { _, ok := m.j.sink.(queueClock); return ok }
func (m *mixer) cushion() time.Duration {
	if q, ok := m.j.sink.(queueClock); ok {
		return time.Duration(q.Stats().QueuedFrames) * time.Second / time.Duration(m.format.SampleRate)
	}
	// A pull-only offline exporter has no realtime deadline.
	return time.Hour
}

var renderSlot = make(chan struct{}, 1)

type preparedMix struct {
	head, mix []byte
	plan      automix.Plan
	failed    bool
}

func (m *mixer) setPhase(b *deck, phase string) {
	m.p.mu.Lock()
	if m.j.next == b {
		m.j.phase = phase
		if phase == "late" && m.p.job == m.j {
			m.p.state.NextStatus = "late"
		}
	}
	m.p.mu.Unlock()
}

// The worker owns B until it publishes its result. Reading a packet is
// permitted only when already available. No network or lyric rendezvous.
func (m *mixer) prepare(a, b *deck, tail []byte, cfg CrossfadeConfig, limit int) (r preparedMix) {
	f := m.format
	rate, ch, fs := int(f.SampleRate), int(f.Channels), frameSize(f)
	if limit <= 0 || len(tail) == 0 || cfg.Mode == CrossfadeModeOff {
		return
	}
	started := time.Now()
	r.head = make([]byte, 0, (limit+rate+2*blockFrames)*fs)
	for len(r.head) < (limit+rate/2)*fs && len(b.packets) > 0 {
		pcm, err := b.read(m.p, m.j.ctx, f)
		if err != nil {
			r.failed = true
			return
		}
		r.head = append(r.head, pcm...)
	}
	// Leave at least half a second of decoded B beyond the splice.
	n := min(limit, len(r.head)/fs-rate/2)
	if n < rate/2 || b.ctx.Err() != nil {
		return
	}
	m.setPhase(b, "analyzing")
	x, y := unpack(tail, f), unpack(r.head[:n*fs], f)
	auto := cfg.Mode == CrossfadeModeAuto
	var left, right automix.Analysis
	if !auto {
		left, right = automix.Edges(x, rate, ch), automix.Edges(y, rate, ch)
	} else {
		left = m.p.features.Analyze(a.id, a.quality, "tail", x, rate, ch, true)
		right = m.p.features.Analyze(b.id, b.quality, "head", y, rate, ch, true)
		origin := a.offset*int64(rate)/1000 + a.norm.framesIn*int64(rate)/int64(a.format.SampleRate) - int64(len(x)/ch)
		left.Profile = left.Profile.Fuse(b.timing[0], origin, rate)
		right.Profile = right.Profile.Fuse(b.timing[1], 0, rate)
	}
	r.plan = automix.PlanTransition(left, right, rate, cfg.Seconds, a.duration, b.duration)
	r.plan.Normalized = m.p.targetLUFS.Load() != 0
	if b.ctx.Err() != nil || r.plan.Frames == 0 {
		return
	}
	m.setPhase(b, "planned")
	samples := r.plan.Mix(x, y, rate, ch)
	if auto && len(samples) > 0 && r.plan.Kind != "fade" && r.plan.HasVolumeHole(x, y, samples, rate, ch) {
		fallback := automix.PlanTransition(left, right, rate, 2, a.duration, b.duration)
		fallback.Normalized = r.plan.Normalized
		fallback.Reason = "dip"
		if alt := fallback.Mix(x, y, rate, ch); len(alt) > 0 && !fallback.HasVolumeHole(x, y, alt, rate, ch) {
			r.plan, samples = fallback, alt
		} else {
			samples = nil
		}
	}
	if len(samples) == 0 {
		r.plan = automix.Plan{}
		return
	}
	r.mix = pack(samples, f)
	m.p.renderCost.Store(int64(time.Since(started)))
	m.setPhase(b, "prepared")
	return
}

func (m *mixer) transition(a *deck, tail []byte, resolver Resolver, speed float64) (*deck, []byte, error) {
	p, j, f := m.p, m.j, m.format
	finish := func(rest []byte) (*deck, []byte, error) { return nil, nil, m.write(rest, false) }
	b, cfg := p.schedule(j, resolver)
	if b == nil || !b.buffered() {
		if b != nil {
			m.setPhase(b, "late")
		}
		return finish(tail)
	}
	p.mu.Lock()
	if j.next != b || (j.outputInfo.Mode == "exclusive" && !compatible(f, b.format)) {
		p.mu.Unlock()
		return finish(tail)
	}
	preserve := j.pair.Preserve
	j.mixing = true
	p.mu.Unlock()
	rate, fs := int(f.SampleRate), frameSize(f)
	limit := min(len(tail)/fs, windowSeconds(f)*rate)
	if cfg.Mode == CrossfadeModeManual {
		limit = min(len(tail)/fs, rate*(cfg.Seconds+2))
	}
	// Reserve the observed cost and extra time for a slow decoder. The
	// output loop keeps feeding A even if a stretch takes longer than expected.
	budget := max(500*time.Millisecond, time.Duration(p.renderCost.Load())*3/2)
	if speed < 1.1 {
		budget += 250 * time.Millisecond
	}
	if cfg.Mode == CrossfadeModeAuto && m.cushion() < budget {
		limit = max(0, limit-int((budget-m.cushion())*time.Duration(rate)/time.Second))
	}
	var r preparedMix
	sent := 0
	if limit > 0 && cfg.Mode != CrossfadeModeOff {
		result := make(chan preparedMix, 1)
		p.decks.Add(1)
		go func() {
			defer p.decks.Done()
			// Bound even the non-interruptible part of CGO across rapid skips.
			select {
			case renderSlot <- struct{}{}:
				defer func() { <-renderSlot }()
			case <-b.ctx.Done():
				return
			case <-j.ctx.Done():
				return
			}
			result <- m.prepare(a, b, tail, cfg, limit)
		}()
		tick := time.NewTicker(5 * time.Millisecond)
		defer tick.Stop()
	wait:
		for {
			select {
			case r = <-result:
				break wait
			case <-j.ctx.Done():
				return nil, nil, j.ctx.Err()
			case <-b.ctx.Done():
				return finish(tail[sent:])
			case <-tick.C:
				if m.cushion() > 350*time.Millisecond {
					continue
				}
				if sent == len(tail) {
					m.setPhase(b, "late")
					return nil, nil, nil
				}
				end := min(len(tail), sent+blockFrames*fs)
				if err := m.write(tail[sent:end], false); err != nil {
					return nil, nil, err
				}
				sent = end
			}
		}
		if r.failed {
			return finish(tail[sent:])
		}
	}
	plan := r.plan
	prefix := len(tail)
	if len(r.mix) > 0 && plan.StartA*fs >= sent {
		prefix = plan.StartA * fs
	} else {
		reason := plan.Reason
		if cfg.Mode == CrossfadeModeOff {
			reason = preserve
		}
		if len(r.mix) > 0 {
			reason = "late"
		}
		plan = automix.Plan{}
		r.mix = nil
		p.mu.Lock()
		if j.next == b {
			j.stage = DSPStage{Kind: "gapless", Name: "Gapless", Detail: reason}
		}
		p.mu.Unlock()
	}
	if err := m.write(tail[sent:prefix], false); err != nil {
		return nil, nil, err
	}
	p.mu.Lock()
	if j.next != b || j.ctx.Err() != nil {
		p.mu.Unlock()
		return finish(tail[prefix:])
	}
	// This is the last safe cancellation point, before accepting any mixed
	// frame into the shared lookahead or WASAPI ring. Never replay a prefix.
	j.mixStart = m.eq.framesIn
	at := j.mixStart + int64(plan.Frames)
	consumed := plan.StartB + plan.FramesB
	if len(r.mix) > 0 {
		detail := fmt.Sprintf("%.2f s", float64(plan.Frames)/float64(rate))
		if plan.Reason == "phrase" {
			detail += "|phrase"
		}
		j.stage = DSPStage{Kind: "transition", Name: plan.Label(rate), Detail: detail}
	}
	j.mixing = false
	j.next, j.nextID, j.phase = nil, "", ""
	j.pending = &handoff{b.offline, b.id, b.duration, int64(consumed)*1000/int64(rate) - at*1000/int64(rate), at, b.format}
	p.promote(j)
	p.mu.Unlock()
	if err := m.write(r.mix, false); err != nil {
		b.cancel()
		return nil, nil, err
	}
	return b, r.head[consumed*fs:], nil
}

func (p *Player) VocalTiming(attempt uint64, side int, timing automix.Timing) bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	if attempt == 0 || side < 0 || side > 1 || p.job == nil || p.job.next == nil || p.job.mixing {
		return false
	}
	b := p.job.next
	if attempt != b.attempt {
		return false
	}
	duration := p.state.Duration
	if side == 1 {
		duration = 0
		select {
		case <-b.ready:
			duration = b.duration
		default:
		}
	}
	if !timing.Valid(duration) {
		return false
	}
	b.timing[side] = timing
	return true
}
