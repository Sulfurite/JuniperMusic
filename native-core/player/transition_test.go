package player

import (
	"bytes"
	"context"
	"sync/atomic"
	"testing"
	"time"

	"github.com/InkCitrus/apple-music-native-core/audio"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
)

type memoryOutput struct {
	stubInfoSink
	beforeFirst func()
	data        bytes.Buffer
	frames      atomic.Int64
}

func (s *memoryOutput) Write(b []byte) error {
	if s.beforeFirst != nil {
		s.beforeFirst()
		s.beforeFirst = nil
	}
	s.data.Write(b)
	s.frames.Add(int64(len(b) / 4))
	return nil
}
func (s *memoryOutput) Position() float64 { return float64(s.frames.Load()) / 8000 }

func TestOfflineDeckSplice(t *testing.T) {
	for _, fade := range []bool{false, true} {
		sink := &memoryOutput{}
		opened := 0
		p := New(Config{Native: native.Config{Profile: t.TempDir()}, OpenOutput: func(codec.Format, float32) (Output, error) { opened++; return sink, nil }})
		defer p.Close()
		// The unclocked sink can otherwise finish all of A before the
		// scheduler gives the offline decoder for B its first time slice.
		sink.beforeFirst = func() {
			p.mu.Lock()
			b := p.job.next
			p.mu.Unlock()
			until := time.Now().Add(2 * time.Second)
			for b != nil && !b.complete.Load() && time.Now().Before(until) {
				if b.usable() && len(b.packets) == cap(b.packets) {
					break
				}
				time.Sleep(time.Millisecond)
			}
		}
		f := codec.Format{Codec: "alac", SampleRate: 8000, Bits: 16, Channels: 2}
		var expected []byte
		for i, id := range []string{"123", "i.saved"} {
			if i == 1 {
				f.Codec = "mp3"
			}
			data := bytes.Repeat([]byte{0, byte(12 + i*4), 0, byte(14 + i*4)}, 8*8000)
			expected = append(expected, data...)
			_, err := p.offlineStore().Save(t.Context(), id, "lossless", 8000, func(format func(codec.Format) error, pcm func([]byte) error) error {
				if err := format(f); err != nil {
					return err
				}
				return pcm(data)
			})
			if err != nil {
				t.Fatal(err)
			}
		}
		if fade {
			p.SetCrossfade(CrossfadeConfig{Mode: "manual", Seconds: 2})
		}
		if err := p.PlayWithNext(t.Context(), "123", 0, "lossless", "i.saved"); err != nil {
			t.Fatal(err)
		}
		select {
		case <-p.job.done:
		case <-time.After(5 * time.Second):
			t.Fatal("deadline")
		}
		state := p.State()
		if opened != 1 || state.Status != "ended" || state.TrackID != "i.saved" || !state.Offline || state.PreviousID != "123" {
			t.Fatalf("opened=%d %+v", opened, state)
		}
		if !fade && !bytes.Equal(expected, sink.data.Bytes()) {
			t.Fatal("not lossless")
		}
		if fade && sink.data.Len() != len(expected)-2*8000*4 {
			t.Fatalf("overlap bytes: %d", sink.data.Len())
		}
	}
}

func TestInvalidation(t *testing.T) {
	for _, event := range []string{"next", "pause", "seek", "stop"} {
		p := New(Config{Resolver: &blockedResolver{started: make(chan struct{})}})
		if err := p.PlayWithNext(context.Background(), "1", 0, "lossless", "2"); err != nil {
			t.Fatal(err)
		}
		d, _ := p.schedule(p.job, p.config.Resolver)
		switch event {
		case "next":
			p.SetNext("1", "3")
		case "pause":
			p.Pause(true)
		case "seek":
			p.Seek(t.Context(), 3000, "lossless")
		case "stop":
			p.Stop()
		}
		if d.ctx.Err() == nil {
			t.Fatal(event)
		}
		p.Close()
	}
}
func TestConvertSharedAndGaplessExclusive(t *testing.T) {
	f := codec.Format{SampleRate: 44100, Bits: 16, Channels: 2, Codec: "alac"}
	target := codec.Format{SampleRate: 96000, Bits: 24, Channels: 2}
	c := newConverter(f, target)
	count := 0
	for i := 0; i < 100; i++ {
		count += len(c.convert(make([]byte, 441*4), i == 99)) / 6
	}
	if count != 96000 {
		t.Fatal(count)
	}
	info := &audio.OutputInfo{Mode: "exclusive", SampleRate: 44100, Bits: 16, Channels: 2}
	if !BuildSignalPath(&f, info, 44100, false, 0, DSPStage{Kind: "gapless"}).BitPerfect || BuildSignalPath(&f, info, 44100, false, 0, DSPStage{Kind: "transition"}).BitPerfect {
		t.Fatal("bit-perfect")
	}
}
