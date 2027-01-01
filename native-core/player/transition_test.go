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

// A synchronous driver simulates the UI's poll after each write. No second
// output may open, even when two consecutive occurrences have the same ID.
type occurrenceSink struct {
	memoryOutput
	p           *Player
	ids         []string
	entries     []uint64
	lastAttempt uint64
	bad         string
}

func (s *occurrenceSink) Write(data []byte) error {
	if err := s.memoryOutput.Write(data); err != nil {
		return err
	}
	state := s.p.State()
	if state.Entry == uint64(len(s.entries)) {
		return nil
	}
	s.entries = append(s.entries, state.Entry)
	i := len(s.entries)
	if state.Entry != uint64(i) || i > len(s.ids) || state.TrackID != s.ids[i-1] {
		s.bad = "cursor"
		return nil
	}
	if i == len(s.ids) {
		return nil
	}
	set := func(next uint64, id string) {
		if s.p.SetNextEntry(state.TrackID, id, Entries{Current: state.Entry, Next: next, Preserve: "album"}) != nil {
			s.bad = "setNext"
		}
	}
	set(uint64(i+1), s.ids[i])
	d, _ := s.p.schedule(s.p.job, nil)
	if d == nil {
		s.bad = "no deck"
		return nil
	}
	if i%3 == 0 {
		set(uint64(i+1000), s.ids[i])
		if d.ctx.Err() == nil {
			s.bad = "not cancelled"
		}
		set(uint64(i+1), s.ids[i])
		d, _ = s.p.schedule(s.p.job, nil)
	}
	if d == nil || d.attempt <= s.lastAttempt {
		s.bad = "stale attempt"
		return nil
	}
	s.lastAttempt = d.attempt
	// Only the fake driver waits, giving the offline reader a time slice.
	until := time.Now().Add(2 * time.Second)
	for !d.buffered() && time.Now().Before(until) {
		time.Sleep(time.Millisecond)
	}
	return nil
}

func TestRepeatedEntriesKeepOneClockAndOneCopy(t *testing.T) {
	sink := &occurrenceSink{}
	opened := 0
	p := New(Config{Native: native.Config{Profile: t.TempDir()}, OpenOutput: func(codec.Format, float32) (Output, error) { opened++; return sink, nil }})
	sink.p = p
	defer p.Close()
	f := codec.Format{Codec: "alac", SampleRate: 8000, Channels: 2, Bits: 16}
	samples := map[string][]byte{}
	for i, id := range []string{"1", "2", "3"} {
		samples[id] = bytes.Repeat([]byte{0, byte(2 + i), 0, byte(5 + i)}, 16000)
		if _, err := p.offlineStore().Save(t.Context(), id, "lossless", 2000, func(format func(codec.Format) error, pcm func([]byte) error) error {
			if err := format(f); err != nil {
				return err
			}
			return pcm(samples[id])
		}); err != nil {
			t.Fatal(err)
		}
	}
	var expected []byte
	for range 10 {
		sink.ids = append(sink.ids, "1", "2", "2", "3")
	}
	for _, id := range sink.ids {
		expected = append(expected, samples[id]...)
	}
	p.SetCrossfade(CrossfadeConfig{Mode: "auto"})
	if err := p.PlayEntries(t.Context(), "1", 0, "lossless", "2", Entries{Current: 1, Next: 2, Preserve: "album"}); err != nil {
		t.Fatal(err)
	}
	select {
	case <-p.job.done:
	case <-time.After(10 * time.Second):
		t.Fatal("deadline")
	}
	state := p.State()
	if opened != 1 || len(sink.entries) != 40 || sink.bad != "" || !bytes.Equal(expected, sink.data.Bytes()) || state.OutputMs != 80000 {
		t.Fatalf("outputs=%d entries=%v issue=%q bytes=%d ms=%d", opened, sink.entries, sink.bad, sink.data.Len(), state.OutputMs)
	}
}
