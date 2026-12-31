package player

import (
	"hash/crc32"
	"math"
	"sync/atomic"
	"testing"

	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
)

type digestOutput struct {
	stubInfoSink
	frames atomic.Int64
	crc    uint32
}

func (s *digestOutput) Write(b []byte) error {
	s.crc = crc32.Update(s.crc, crc32.IEEETable, b)
	s.frames.Add(int64(len(b) / 6))
	return nil
}
func (s *digestOutput) Position() float64 { return float64(s.frames.Load()) / 192000 }

// Two 30 second encrypted local tracks, first-play LUFS measurement,
// two seconds of overlap and a parametric peaking filter on the output.
// Fixture generation and encryption happen outside the measured interval.
func BenchmarkPCM60(b *testing.B) {
	b.StopTimer()
	f := codec.Format{Codec: "alac", SampleRate: 192000, Bits: 24, Channels: 2}
	const rate = 192000
	data := make([]byte, blockFrames*6)
	for i := 0; i < b.N; i++ {
		sink := &digestOutput{}
		p := New(Config{Native: native.Config{Profile: b.TempDir()}, OpenOutput: func(codec.Format, float32) (Output, error) { return sink, nil }})
		if err := p.Normalization("normal"); err != nil {
			b.Fatal(err)
		}
		if err := p.SetEqualizer(EQConfig{Enabled: true, Bands: []EQBand{{Type: EQPeaking, Enabled: true, Freq: 900, GainDB: -2, Q: 1.2}}}); err != nil {
			b.Fatal(err)
		}
		if err := p.SetCrossfade(CrossfadeConfig{Mode: "manual", Seconds: 2}); err != nil {
			b.Fatal(err)
		}
		for k, id := range []string{"1", "2"} {
			for frame := 0; frame < blockFrames; frame++ {
				v := int32(math.Sin(float64(frame)*float64(8+2*k)*2*math.Pi/blockFrames) * 2380000)
				writeSample(data[6*frame:], 3, v)
				writeSample(data[6*frame+3:], 3, v/2)
			}
			_, err := p.offlineStore().Save(b.Context(), id, "lossless", 30000, func(format func(codec.Format) error, pcm func([]byte) error) error {
				if err := format(f); err != nil {
					return err
				}
				for remain := 30 * rate; remain > 0; remain -= blockFrames {
					if err := pcm(data[:min(remain, blockFrames)*6]); err != nil {
						return err
					}
				}
				return nil
			})
			if err != nil {
				b.Fatal(err)
			}
		}
		b.StartTimer()
		if err := p.PlayWithNext(b.Context(), "1", 0, "lossless", "2"); err != nil {
			b.Fatal(err)
		}
		<-p.job.done
		b.StopTimer()
		state := p.State()
		if state.Status != "ended" || state.TrackID != "2" || sink.frames.Load() != 58*rate {
			b.Fatalf("status=%s track=%s frames=%d", state.Status, state.TrackID, sink.frames.Load())
		}
		b.ReportMetric(float64(sink.crc), "crc32")
		p.Close()
	}
}
