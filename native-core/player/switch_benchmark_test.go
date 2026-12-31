package player

import (
	"bytes"
	"context"
	"os"
	"testing"
	"time"

	"github.com/InkCitrus/apple-music-native-core/audio"
	"github.com/InkCitrus/apple-music-native-core/codec"
)

// No artificial delay. Enable the real device explicitly, which receives
// only digital silence. By default capture the exact interleaved samples.
func BenchmarkOutputSwitch(b *testing.B) {
	real := os.Getenv("JUNIPER_WASAPI_BENCH") == "1"
	for _, mode := range []string{"shared", "exclusive", "rate", "device", "mode"} {
		if real && mode == "device" {
			continue
		}
		b.Run(mode, func(b *testing.B) {
			var latency time.Duration
			opens, changes, fallback := 0, 0, 0
			for i := 0; i < b.N; i++ {
				var captured bytes.Buffer
				var sequence []byte
				var active codec.Format
				var config audio.OutputConfig
				p := New(Config{OpenOutputWithConfig: func(f codec.Format, v float32, c audio.OutputConfig) (Output, error) {
					opens++
					active, config = f, c
					if real {
						return audio.NewWithConfig(f.SampleRate, f.Channels, f.Bits, v, c)
					}
					return &sequenceSink{buffer: &captured, rate: f.SampleRate, stubInfoSink: stubInfoSink{info: audio.OutputInfo{Mode: map[bool]string{true: "exclusive", false: "shared"}[c.Exclusive], SampleRate: f.SampleRate, Channels: f.Channels, Bits: f.Bits}}}, nil
				}})
				for k := 0; k < 5; k++ {
					f := codec.Format{Codec: "alac", SampleRate: 44100, Bits: 16, Channels: 2}
					cfg := audio.OutputConfig{DeviceID: "default", Exclusive: mode == "exclusive"}
					if k >= 2 {
						switch mode {
						case "rate":
							f.SampleRate = 96000
						case "mode":
							cfg.Exclusive = true
						case "device":
							cfg.DeviceID = "other"
						}
					}
					block := make([]byte, 4096*4)
					if !real {
						for k := range block {
							block[k] = byte(k)
						}
					}
					sequence = append(sequence, block...)
					j := &job{ctx: context.Background(), cancel: func() {}, done: make(chan struct{}), rate: f.SampleRate}
					p.job = j
					p.outputCfg = cfg
					p.state.Status = "buffering"
					start := time.Now()
					if err := p.openOutput(j, f); err != nil {
						close(j.done)
						p.Close()
						b.Skip("audio device unavailable")
					}
					if active != f || config != cfg {
						b.Fatal("stale format, mode or device")
					}
					if cfg.Exclusive && j.outputInfo.Mode != "exclusive" {
						fallback++
					}
					if j.sink.Position() > .002 {
						b.Fatalf("stale clock: %v", j.sink.Position())
					}
					if err := p.writeOutput(j, f, block); err != nil {
						b.Fatal(err)
					}
					if k > 0 {
						latency += time.Since(start)
						changes++
					}
					if s, ok := j.sink.(interface{ Start() error }); ok {
						if err := s.Start(); err != nil {
							b.Fatal(err)
						}
					}
					deadline := time.Now().Add(2 * time.Second)
					for j.sink.Position()+.002 < float64(j.frames)/float64(f.SampleRate) {
						if time.Now().After(deadline) {
							b.Fatal("output stalled")
						}
						time.Sleep(time.Millisecond)
					}
					p.finishJob(j, nil)
					close(j.done)
				}
				p.Close()
				if !real && !bytes.Equal(captured.Bytes(), sequence) {
					b.Fatal("non-contiguous PCM")
				}
			}
			b.ReportMetric(float64(opens)/float64(b.N), "opens/5")
			b.ReportMetric(float64(latency.Nanoseconds())/float64(changes)/1e6, "ms/switch")
			b.ReportMetric(float64(fallback)/float64(b.N), "fallbacks/5")
		})
	}
}

type sequenceSink struct {
	stubInfoSink
	buffer *bytes.Buffer
	rate   uint32
	frames int
}

func (s *sequenceSink) Write(data []byte) error {
	s.frames += len(data) / 4
	_, err := s.buffer.Write(data)
	return err
}
func (s *sequenceSink) Position() float64 { return float64(s.frames) / float64(s.rate) }

type exclusiveProbe struct {
	stubInfoSink
	closed bool
}

func (s *exclusiveProbe) Close() float64 { s.closed = true; return 0 }

// At a natural end a second WASAPI client must be able to acquire the
// endpoint synchronously, including while our UI still shows the last track.
func TestNaturalEndReleasesExclusiveDevice(t *testing.T) {
	sink := &exclusiveProbe{stubInfoSink: stubInfoSink{info: audio.OutputInfo{Mode: "exclusive", SampleRate: 44100, Bits: 16, Channels: 2}}}
	p := New(Config{OpenOutput: func(codec.Format, float32) (Output, error) { return sink, nil }})
	p.outputCfg = audio.OutputConfig{DeviceID: "default", Exclusive: true}
	j := &job{ctx: context.Background(), cancel: func() {}, done: make(chan struct{}), rate: 44100}
	p.job = j
	if err := p.openOutput(j, codec.Format{Codec: "alac", SampleRate: 44100, Bits: 16, Channels: 2}); err != nil {
		t.Fatal(err)
	}
	p.finishJob(j, nil)
	close(j.done)
	defer p.Close()
	if !sink.closed {
		t.Error("ended player still holds exclusive device")
	}
}
