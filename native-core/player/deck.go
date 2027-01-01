package player

import (
	"context"
	"errors"
	"sync/atomic"
	"time"

	"github.com/InkCitrus/apple-music-native-core/automix"
	"github.com/InkCitrus/apple-music-native-core/catalog"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/stream"
)

// A deck owns one decoder, never an output or the profile's key session.
// ready publishes the immutable format. Closing packets publishes err.
type deck struct {
	replay           []byte
	timing           [2]automix.Timing // p.mu until plan selection
	complete         atomic.Bool
	attempt          uint64
	offline          bool
	id, quality      string
	offset, duration int64
	ctx              context.Context
	cancel           context.CancelFunc
	ready            chan struct{}
	format           codec.Format
	pcmBuffer
	err     error
	suspect bool
	// Accessed only by the render goroutine after ready.
	norm      *audioPipeline
	converter *converter
	done      bool
}

const blockFrames = 4096

type pcmBuffer struct {
	// One consumer returns a block only on the next read, after the
	// synchronous DSP and sink write (including bypass) have finished.
	free    chan []byte
	last    []byte
	packets chan []byte
	partial []byte
	size    int
}

func (d *deck) push(pcm []byte) error {
	for len(pcm) > 0 {
		if d.partial == nil {
			select {
			case d.partial = <-d.free:
			default:
				d.partial = make([]byte, 0, d.size)
			}
		}
		n := min(len(pcm), d.size-len(d.partial))
		d.partial = append(d.partial, pcm[:n]...)
		pcm = pcm[n:]
		if len(d.partial) == d.size {
			if err := d.send(); err != nil {
				return err
			}
		}
	}
	return nil
}
func (d *deck) send() error {
	select {
	case <-d.ctx.Done():
		return d.ctx.Err()
	case d.packets <- d.partial:
		d.partial = nil
		return nil
	}
}
func (d *deck) usable() bool {
	select {
	case <-d.ready:
		return d.packets != nil && len(d.packets) > 0 && d.ctx.Err() == nil
	default:
		return false
	}
}

func (p *Player) cached(id string) bool {
	store := p.offlineStore()
	return store != nil && store.Has(id)
}

func (p *Player) startDeck(j *job, resolver Resolver, id string, offset int64, ahead *preparedTrack, seconds int) *deck {
	ctx, cancel := context.WithCancel(context.WithoutCancel(j.ctx))
	d := &deck{attempt: p.attempt.Add(1), id: id, quality: j.quality, offset: offset, ctx: ctx, cancel: cancel, ready: make(chan struct{})}
	p.decks.Add(1)
	go func() {
		defer p.decks.Done()
		d.err = p.decodeDeck(d, resolver, ahead, seconds)
		if d.packets == nil {
			close(d.ready)
			return
		}
		if d.err == nil && len(d.partial) > 0 {
			d.err = d.send()
		}
		close(d.packets)
		d.complete.Store(true)
	}()
	return d
}

// Both decks take the same cache, upload and catalog paths. Network waits
// stay outside DecoderQueue, which serializes SDK use one segment at a time.
func (p *Player) decodeDeck(d *deck, resolver Resolver, ahead *preparedTrack, seconds int) error {
	ctx, id, q := d.ctx, d.id, d.quality
	start := float64(d.offset) / 1000
	var input decoding
	var keys Keys
	var err error
	offline := p.cached(id)
	d.offline = offline
	upload := catalog.IsLibraryID(id)
	if ahead != nil {
		defer ahead.cancel()
	}
	if offline {
		input, d.duration, err = p.offlineStore().Open(id, start)
		if err != nil {
			return errors.New("offline decode failed")
		}
	} else {
		if resolver == nil {
			if keys, err = p.openKeys(ctx); err != nil {
				return err
			}
			tokens, e := catalog.LoadTokens(p.config.Native.Profile)
			if e != nil {
				return e
			}
			resolver = catalog.New(tokens)
		}
		if ahead != nil && ahead.account == accountOf(resolver) {
			select {
			case <-ctx.Done():
				return ctx.Err()
			case <-ahead.ready:
				if time.Now().Before(ahead.until) && ahead.input != nil {
					input, d.duration = ahead.input, ahead.duration
				}
			}
		}
		if upload {
			input, d.duration, err = p.uploadedSong(ctx, resolver, id, start)
		} else if input == nil {
			plan, e := p.resolve(ctx, resolver, id, q)
			if e != nil {
				return e
			}
			d.duration = plan.DurationMs
			input, err = stream.Prepare(ctx, plan, start, 0)
			if err != nil && ctx.Err() == nil {
				p.forgetPlan(resolver, id, q)
			}
		}
		if err != nil {
			return err
		}
		if !upload && keys == nil {
			if keys, err = p.openKeys(ctx); err != nil {
				return err
			}
		}
	}
	if prepared, ok := input.(*stream.Prepared); ok {
		p.decoder.Schedule(prepared, false)
	}
	err = input.Decode(ctx, keys, func(f codec.Format) error {
		if !offline && !upload && (q == "aac") != (f.Codec == "aac") {
			return errors.New("selected quality does not match the audio codec")
		}
		if d.packets != nil || f.SampleRate < 8000 || f.SampleRate > 384000 || f.Channels < 1 || f.Channels > 2 || (f.Bits != 16 && f.Bits != 24 && f.Bits != 32) {
			return errors.New("changing audio format unsupported")
		}
		d.format = f
		d.size = blockFrames * frameSize(f)
		d.free = make(chan []byte, 16)
		d.packets = make(chan []byte, min((40<<20)/d.size, 1+seconds*int(f.SampleRate)/blockFrames))
		close(d.ready)
		return nil
	}, d.push)
	if err != nil && ctx.Err() == nil {
		if offline {
			return errors.New("offline decode failed")
		}
		if !upload {
			p.forgetPlan(resolver, id, q)
			d.suspect = true
		}
	}
	if err == nil && d.packets == nil {
		return errors.New("empty media playlist")
	}
	return err
}

func frameSize(f codec.Format) int { return int(f.Bits/8) * int(f.Channels) }

// Normalization has one independent gain envelope per deck. The EQ and
// output limiter belong to the sink and continue across every splice.
func (d *deck) read(p *Player, ctx context.Context, output codec.Format) ([]byte, error) {
	if len(d.replay) > 0 {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		n := min(len(d.replay), blockFrames*frameSize(d.format))
		data := d.replay[:n]
		d.replay = d.replay[n:]
		if d.norm == nil {
			d.norm = newAudioPipeline(d.format, p.config.Native.Profile, d.id, d.quality, false, true)
		}
		p.loudnessMu.Lock()
		defer p.loudnessMu.Unlock()
		return d.norm.process(&p.loudness, data, p.targetLUFS.Load(), nil, false), nil
	}
	select {
	case <-ctx.Done():
		return nil, ctx.Err()
	case <-d.ctx.Done():
		return nil, d.ctx.Err()
	case pcm, ok := <-d.packets:
		if d.last != nil {
			select {
			case d.free <- d.last[:0]:
			default:
			}
		}
		d.last = pcm
		if !ok {
			d.done = true
			if d.err != nil {
				return nil, d.err
			}
		}
		if d.norm == nil {
			d.norm = newAudioPipeline(d.format, p.config.Native.Profile, d.id, d.quality, d.offset == 0, true)
		}
		p.loudnessMu.Lock()
		pcm = d.norm.process(&p.loudness, pcm, p.targetLUFS.Load(), nil, d.done)
		if d.done && d.norm.level != nil {
			p.loudness.remember("", d.norm.level)
			if p.config.Native.Profile != "" {
				p.decks.Add(1)
				go p.persistLevels()
			}
		}
		p.loudnessMu.Unlock()
		if !compatible(d.format, output) {
			if d.converter == nil {
				d.converter = newConverter(d.format, output)
			}
			pcm = d.converter.convert(pcm, d.done)
		}
		return pcm, nil
	}
}
