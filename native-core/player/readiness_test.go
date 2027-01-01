package player

import (
	"context"
	"github.com/InkCitrus/apple-music-native-core/automix"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
	"math"
	"slices"
	"testing"
	"time"
)

// A decoder stalled 9 s into a 32 s recording, while B has opened
// but has supplied only one packet. No wall clock is used for the DAC.
func TestTailSupply(t *testing.T) {
	sink := &memoryOutput{}
	p := New(Config{Native: native.Config{Profile: t.TempDir()}, OpenOutput: func(codec.Format, float32) (Output, error) { return sink, nil }})
	p.SetCrossfade(CrossfadeConfig{Mode: "auto"})
	makeDeck := func(id string, blocks int) *deck {
		ctx, cancel := context.WithCancel(t.Context())
		d := &deck{ctx: ctx, cancel: cancel, id: id, format: codec.Format{Codec: "alac", SampleRate: 8000, Bits: 16, Channels: 2}, duration: 32000, ready: make(chan struct{})}
		d.packets = make(chan []byte, blocks)
		for i := 0; i < blocks; i++ {
			d.packets <- make([]byte, blockFrames*4)
		}
		close(d.ready)
		return d
	}
	a, b := makeDeck("1", 18), makeDeck("2", 1)
	ctx, cancel := context.WithCancel(t.Context())
	j := &job{ctx: ctx, cancel: cancel, done: make(chan struct{}), quality: "lossless", next: b, nextID: "2", prepared: a}
	p.job = j
	p.state = State{TrackID: "1", Status: "buffering"}
	go p.run(j, nil, "1", "lossless", nil)
	defer p.Close()
	until := time.Now().Add(time.Second)
	for (len(a.packets) > 0 || sink.frames.Load() < 18*blockFrames) && time.Now().Before(until) {
		time.Sleep(time.Millisecond)
	}
	t.Logf("supplied=%d written=%d B=%s", 18*blockFrames, sink.frames.Load(), p.State().NextStatus)
	if sink.frames.Load() != 18*blockFrames || p.State().NextStatus == "ready" {
		t.Fatal("withheld playable PCM or premature readiness")
	}
	if len(a.packets) != 0 {
		t.Fatal("decoder still blocked")
	}
}

func BenchmarkReadyMix(b *testing.B) {
	const rate = 44100
	tone := func(bpm int) []byte {
		x := make([]float32, rate*24*2)
		for i := 0; i < len(x)/2; i++ {
			v := .08 * math.Sin(float64(i)*.27)
			if (i*bpm)%(rate*60) < rate*3 {
				v += .7
			}
			x[i*2], x[i*2+1] = float32(v), float32(v)
		}
		return pack(x, codec.Format{Bits: 16})
	}
	a, c := tone(120), tone(124)
	times := make([]int64, b.N)
	late := 0
	b.ResetTimer()
	for i := range times {
		start := time.Now()
		x, y := unpack(a, codec.Format{Bits: 16}), unpack(c, codec.Format{Bits: 16})
		var cache automix.Cache
		plan := automix.PlanTransition(cache.Analyze("a", "q", "tail", x, rate, 2, true), cache.Analyze("b", "q", "head", y, rate, 2, true), rate, 0, 32000, 32000)
		data := pack(plan.Mix(x, y, rate, 2), codec.Format{Bits: 16})
		if len(data) == 0 {
			b.Fatal("no mix")
		}
		times[i] = time.Since(start).Microseconds()
		if times[i] > 2e6 {
			late++
		}
	}
	b.StopTimer()
	slices.Sort(times)
	b.ReportMetric(float64(times[(len(times)-1)*95/100])/1000, "ms-p95")
	b.ReportMetric(float64(late), "over-2s")
}

func TestOccurrenceHandoff(t *testing.T) {
	sink := &memoryOutput{}
	p := New(Config{})
	p.state = State{TrackID: "1", Entry: 10}
	j := &job{ctx: t.Context(), sink: sink, rate: 8000, pair: Entries{Current: 10, Next: 11}, pending: &handoff{id: "1", at: 8000}}
	p.job = j
	sink.frames.Store(7999)
	if p.State().Entry != 10 {
		t.Fatal("promoted early")
	}
	sink.frames.Store(8000)
	if p.State().Entry != 11 || p.State().Entry != 11 {
		t.Fatal("missed or repeated handoff")
	}
	if err := p.SetNextEntry("1", "1", Entries{Current: 10, Next: 12}); err != nil || j.nextID != "" {
		t.Fatal("accepted stale pair")
	}
	if err := p.SetNextEntry("1", "1", Entries{Current: 11, Next: 12}); err != nil || j.nextID != "1" {
		t.Fatal("lost duplicate")
	}
}
