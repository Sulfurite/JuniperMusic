package player

import (
	"github.com/InkCitrus/apple-music-native-core/codec"
)

// One contiguous range of transparent PCM, indexed by source frame.
// The single render goroutine appends, a seek detaches the range under p.mu.
type recentPCM struct {
	data       []byte
	deck       *deck
	start, end int64
}

func (w *recentPCM) append(d *deck, first int64, pcm []byte) {
	fs := frameSize(d.format)
	n := int64(len(pcm) / fs)
	if w.deck != d || w.end != first {
		size := min(int(d.format.SampleRate)*8, (8<<20)/fs)
		*w = recentPCM{deck: d, start: first, end: first, data: make([]byte, size*fs)}
	}
	at := int(first%int64(len(w.data)/fs)) * fs
	copied := copy(w.data[at:], pcm)
	copy(w.data, pcm[copied:])
	w.end += n
	w.start = max(w.start, w.end-int64(len(w.data)/fs))
}

func (w *recentPCM) from(frame int64) []byte {
	if frame < w.start || frame >= w.end || w.deck == nil {
		return nil
	}
	fs := frameSize(w.deck.format)
	out := make([]byte, int(w.end-frame)*fs)
	at := int(frame%int64(len(w.data)/fs)) * fs
	copied := copy(out, w.data[at:])
	copy(out[copied:], w.data)
	return out
}

func (p *Player) rememberPCM(j *job, d *deck, pcm []byte, f codec.Format) {
	if len(pcm) == 0 {
		return
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	eq := p.eqConfig.Load()
	if j.pending != nil || j.mixing || p.targetLUFS.Load() != 0 || eq != nil && (eq.Enabled || eq.Night) || !compatible(f, d.format) || d.norm.level != nil {
		j.recent = recentPCM{}
		return
	}
	start := d.offset*int64(f.SampleRate)/1000 + d.norm.framesIn - int64(len(pcm)/frameSize(f))
	j.recent.append(d, start, pcm)
}

// Called with op held. Never take a seek across a converter, a filter
// history or a committed splice. Stop the old ring before moving ownership.
func (p *Player) rewind(j *job, id, quality string, ms int64) *deck {
	if j == nil || j.quality != quality || j.mixing || j.pending != nil || j.ctx.Err() != nil || p.targetLUFS.Load() != 0 {
		return nil
	}
	if cfg := p.eqConfig.Load(); cfg != nil && (cfg.Enabled || cfg.Night) {
		return nil
	}
	d := j.recent.deck
	if d == nil || d.id != id || d.ctx.Err() != nil || j.sink == nil {
		return nil
	}
	frame := ms * int64(d.format.SampleRate) / 1000
	// Save the index; a read in flight may append one more block before
	// observing cancellation. The final snapshot is taken after j.done.
	if frame < j.recent.start || frame >= j.recent.end {
		return nil
	}
	j.keep = d
	j.cancel()
	return d
}
