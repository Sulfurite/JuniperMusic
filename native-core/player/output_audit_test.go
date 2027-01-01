package player

import (
	"github.com/InkCitrus/apple-music-native-core/audio"
	"github.com/InkCitrus/apple-music-native-core/automix"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
	"math"
	"os"
	"testing"
	"time"
)

// Inspect post-DSP samples, but only zeros reach the physical device.
type mutedSink struct {
	*audio.Sink
	player *Player
	stage  string
	zeros  []byte
	peak   float64
}

func (s *mutedSink) Write(data []byte) error {
	s.peak = max(s.peak, peak(data, 2))
	st := s.player.State()
	if st.SignalPath != nil {
		for _, fx := range st.SignalPath.DSP {
			if fx.Kind == "transition" {
				s.stage = fx.Name
			}
		}
	}
	if len(s.zeros) < len(data) {
		s.zeros = make([]byte, len(data))
	}
	return s.Sink.Write(s.zeros[:len(data)])
}
func TestMutedDeviceTransitions(t *testing.T) {
	if os.Getenv("JUNIPER_TEST_MUTED_DEVICE") != "1" {
		t.Skip("physical device opt-in")
	}
	for _, exclusive := range []bool{false, true} {
		rate := 44100
		if exclusive {
			rate = 96000
		}
		f := codec.Format{Codec: "alac", SampleRate: uint32(rate), Channels: 2, Bits: 16}
		var sink mutedSink
		p := New(Config{Native: native.Config{Profile: t.TempDir()}, OpenOutput: func(f codec.Format, v float32) (Output, error) {
			dev, err := audio.NewWithConfig(f.SampleRate, f.Channels, f.Bits, v, audio.OutputConfig{Exclusive: exclusive})
			if err != nil {
				return nil, err
			}
			sink.Sink = dev
			return &sink, nil
		}})
		sink.player = p
		defer p.Close()
		for k, id := range []string{"1", "i.audit"} {
			pcm := make([]byte, 28*rate*4)
			for i := 0; i < len(pcm)/4; i++ {
				v := math.Sin(2*math.Pi*float64(i)*float64(330+k*110)/float64(rate)) * .08
				if i*(120+4*k)%(rate*60) < rate*3 {
					v += .5
				}
				for c := range 2 {
					writeSample(pcm[4*i+c*2:], 2, int32(v*32767))
				}
			}
			_, err := p.offlineStore().Save(t.Context(), id, "lossless", 28000, func(format func(codec.Format) error, send func([]byte) error) error {
				if e := format(f); e != nil {
					return e
				}
				return send(pcm)
			})
			if err != nil {
				t.Fatal(err)
			}
		}
		p.SetCrossfade(CrossfadeConfig{Mode: "auto"})
		if err := p.PlayWithNext(t.Context(), "1", 0, "lossless", "i.audit"); err != nil {
			t.Fatal(err)
		}
		select {
		case <-p.job.done:
		case <-time.After(65 * time.Second):
			t.Fatal("device timeout")
		}
		s := p.State()
		if s.SignalPath == nil || s.OutputStats == nil || s.TrackID != "i.audit" {
			t.Fatal(s.Status, s.Error, s.TrackID)
		}
		t.Logf("device %s %d Hz, %s peak %.4f, underruns %d", s.SignalPath.Output.Mode, s.SignalPath.Output.SampleRate, sink.stage, sink.peak/32768, s.OutputStats.Underruns)
		if sink.stage == "" || s.OutputStats.Underruns != 0 || exclusive != (s.SignalPath.Output.Mode == "exclusive") {
			t.Fail()
		}
		p.Close()
	}
}

// Final PCM, mono: orthogonal sinusoids share the same channel. Measure both
// by projection, and intersample peaks by 4x windowed-sinc reconstruction.
func TestMonoSpliceMeter(t *testing.T) {
	for _, rate := range []int{44100, 48000, 96000, 192000} {
		f := codec.Format{Bits: 16, Channels: 1, SampleRate: uint32(rate)}
		x, y := make([]float32, rate), make([]float32, rate)
		wave := func(i, hz int) float64 { return math.Sin(2 * math.Pi * float64(i*hz) / float64(rate)) }
		for i := range x {
			x[i] = float32(.45 * wave(i, 440))
			y[i] = float32(.32 * wave(i, 760))
		}
		plan := automix.Plan{Kind: "bass", Frames: rate, FramesA: rate, FramesB: rate}
		pcm := pack(plan.Mix(x, y, rate, 1), f)
		if sample(pcm, 2) != sample(pack(x[:1], f), 2) || sample(pcm[len(pcm)-2:], 2) != sample(pack(y[rate-1:], f), 2) {
			t.Fatal("edge")
		}
		pipeline := newAudioPipeline(f, "", "", "", false, false)
		signal := unpack(pipeline.process(nil, pcm, 0, &EQConfig{Enabled: true, PreampDB: 1}, true), f)
		var a, b, sp, tp, power float64
		if len(signal) != rate {
			t.Fatal("missing frames")
		}
		var weights [3][16]float64
		for k := range weights {
			for j := range weights[k] {
				z := float64(j-7) - float64(k+1)/4
				weights[k][j] = math.Sin(math.Pi*z) / (math.Pi * z) * (.5 + .5*math.Cos(math.Pi*z/8))
			}
		}
		for i, s := range signal {
			a += float64(s) * wave(i, 440)
			b += float64(s) * wave(i, 760)
			power += float64(s * s)
			sp = max(sp, math.Abs(float64(s)))
			if i >= 7 && i+8 < len(signal) {
				for _, w := range weights {
					var v float64
					for j, u := range w {
						v += u * float64(signal[i+j-7])
					}
					tp = max(tp, math.Abs(v))
				}
			}
		}
		a *= 2 / float64(rate)
		b *= 2 / float64(rate)
		t.Logf("%d Hz A %.4f B %.4f RMS %.3f sample %.4f 4x estimate %.4f", rate, a, b, math.Sqrt(power/float64(rate)), sp, max(sp, tp))
		if min(a, b) < .1 || max(sp, tp) >= 1 {
			t.Fail()
		}
	}
}
