package player

import (
	"math"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
)

const probeRate = 44100

type probeSink struct {
	stubInfoSink
	p          *Player
	frames     atomic.Int64
	label      string
	peak       int
	rails      int
	maxSilence int
	silence    int
	mixed      int
	capture    []byte
}

func (s *probeSink) Position() float64 { return float64(s.frames.Load()) / probeRate }
func (s *probeSink) Write(b []byte) error {
	// The PCM collector can consume a minute before the second goroutine
	// gets a time slice. Exercise the prepared case deterministically.
	if s.frames.Load() == 0 {
		s.p.mu.Lock()
		standby := s.p.job.next
		s.p.mu.Unlock()
		if standby != nil {
			deadline := time.Now().Add(5 * time.Second)
			for time.Now().Before(deadline) {
				if standby.usable() && len(standby.packets) >= int(min(24000, standby.duration))*probeRate/1000/blockFrames {
					break
				}
				time.Sleep(time.Millisecond)
			}
		}
	}
	if s.capture != nil {
		s.capture = append(s.capture, b...)
	}
	st := s.p.State()
	mixed := false
	if st.SignalPath != nil {
		for _, stage := range st.SignalPath.DSP {
			if stage.Kind == "transition" || stage.Kind == "gapless" {
				s.label = stage.Name
				mixed = stage.Kind == "transition"
			}
		}
	}
	if mixed {
		for i := 0; i < len(b); i += 4 {
			v := int(int16(uint16(b[i]) | uint16(b[i+1])<<8))
			if v < 0 {
				v = -v
			}
			if v >= 32767 {
				s.rails++
			}
			s.peak = max(s.peak, v)
			if v < 8 {
				s.silence++
				s.maxSilence = max(s.maxSilence, s.silence)
			} else {
				s.silence = 0
			}
		}
		s.mixed += len(b) / 4
	}
	s.frames.Add(int64(len(b) / 4))
	return nil
}

func TestPreparedAutoMix(t *testing.T) {
	for _, c := range []struct {
		name          string
		a, b, seconds int
		effect, want  string
	}{
		{"steady", 120, 124, 32, "", "Beat-Match"},
		{"drums", 90, 94, 32, "drums", "Beat-Match"},
		{"electronic", 128, 129, 32, "bass", "Beat-Match"},
		{"live", 110, 119, 32, "wander", "Bass-Swap"},
		{"drift", 105, 128, 32, "ramp", "Bass-Swap"},
		{"slow", 72, 145, 32, "", "Beat-Match"},
		{"tempo_jump", 90, 162, 32, "", "Bass-Swap"},
		{"ambient", 0, 0, 32, "", "Bass-Swap"},
		{"low_signal", 0, 122, 32, "quiet", "Gapless"},
		{"intro_outro", 120, 124, 32, "trim", "Beat-Match"},
		{"gap", 0, 0, 32, "gap", "Crossfade 2s"},
		{"short", 120, 124, 12, "", "Gapless"},
		{"silence", 0, 0, 32, "silence", "Gapless"},
		{"hot", 120, 120, 32, "hot", "Bass-Swap"},
	} {
		t.Run(c.name, func(t *testing.T) {
			s := &probeSink{}
			dir := os.Getenv("JUNIPER_SYNTHETIC_AB")
			if dir != "" {
				s.capture = []byte{}
			}
			p := New(Config{Native: native.Config{Profile: t.TempDir()}, OpenOutput: func(codec.Format, float32) (Output, error) { return s, nil }})
			defer p.Close()
			s.p = p
			for k, id := range []string{"123", "i.saved"} {
				bpm := []int{c.a, c.b}[k]
				b := make([]byte, probeRate*c.seconds*4)
				for i := 0; i < len(b)/4; i++ {
					x := float64(i) / probeRate
					phase := x * float64(bpm) / 60
					switch c.effect {
					case "wander":
						phase += .36*math.Sin(x*1.1) + .09*math.Sin(x*4.1)
					case "ramp":
						phase += .014 * x * x
					}
					f := phase - math.Floor(phase)
					v := .08 * math.Sin(float64(i)*.27)
					if c.effect == "bass" {
						v += .1 * math.Sin(x*2*math.Pi*70)
					}
					if c.effect == "drums" {
						v *= .35
					}
					if bpm > 0 && f < .06 {
						amp := .55
						if int(phase)%4 == 0 {
							amp = .81
						}
						if c.effect == "drums" || c.effect == "bass" {
							v += amp * math.Sin(x*2*math.Pi*90) * math.Exp(-f*22)
						} else {
							v += amp
						}
					}
					if c.effect == "hot" {
						v = .98 * math.Sin(x*2*math.Pi*60)
						if f < .06 {
							v = .98
						}
					}
					if c.effect == "quiet" && k == 0 {
						v *= .015
					}
					if c.effect == "trim" && (k == 0 && x > float64(c.seconds-3) || k == 1 && x < 2) {
						v = 0
					}
					if c.effect == "gap" && k == 1 && x > 1 && x < 5 || c.effect == "silence" {
						v = 0
					}
					for j := 0; j < 2; j++ {
						writeSample(b[i*4+j*2:], 2, int32(32767*v))
					}
				}
				_, err := p.offlineStore().Save(t.Context(), id, "lossless", int64(c.seconds)*1000, func(open func(codec.Format) error, pcm func([]byte) error) error {
					if e := open(codec.Format{Codec: "alac", Bits: 16, SampleRate: probeRate, Channels: 2}); e != nil {
						return e
					}
					return pcm(b)
				})
				if err != nil {
					t.Fatal(err)
				}
			}
			if err := p.SetCrossfade(CrossfadeConfig{Mode: CrossfadeModeAuto}); err != nil {
				t.Fatal(err)
			}
			if err := p.PlayWithNext(t.Context(), "123", 0, "lossless", "i.saved"); err != nil {
				t.Fatal(err)
			}
			select {
			case <-p.job.done:
			case <-time.After(25 * time.Second):
				t.Fatal("timeout")
			}
			if dir != "" {
				if err := os.WriteFile(filepath.Join(dir, c.name+".s16"), s.capture, 0600); err != nil {
					t.Fatal(err)
				}
			}
			st := p.State()
			t.Logf("AUTO %-14s %-46s mix=%.2fs total=%.2fs peak=%.4f clipped=%d silenceInMix=%.3fs", c.name, s.label, float64(s.mixed)/probeRate, s.Position(), float64(s.peak)/32768, s.rails, float64(s.maxSilence)/probeRate)
			if st.Status != "ended" || st.TrackID != "i.saved" || !st.Offline || s.rails != 0 || s.label == "" {
				t.Error("bad output", st.Status)
			}
			if !strings.Contains(s.label, c.want) {
				t.Fatalf("expected %s, got %q", c.want, s.label)
			}
			if c.want == "Gapless" {
				if s.frames.Load() != int64(c.seconds*2*probeRate) || s.mixed != 0 {
					t.Fatal("gapless fallback lost frames")
				}
			} else if s.mixed == 0 || s.maxSilence > probeRate/10 {
				t.Fatal("empty mix or dropout")
			}
		})
	}
}
