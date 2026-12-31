package player

import (
	"context"
	"encoding/binary"
	"errors"
	"math"
	"testing"
	"time"

	"github.com/InkCitrus/apple-music-native-core/catalog"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
)

type missingSongResolver struct{}

func (missingSongResolver) Resolve(context.Context, string, string) (catalog.Plan, error) {
	return catalog.Plan{}, catalog.ErrTrackUnavailable
}

// Stop the in-memory clock until the desktop's setNext replacement would arrive.
// Each source uses a different stereo channel, so we can detect real overlap.
type relinkOutput struct {
	memoryOutput
	p              *Player
	swapped, ready bool
	stage          string
	both           int
}

func (s *relinkOutput) Write(b []byte) error {
	if !s.ready {
		deadline := time.Now().Add(5 * time.Second)
		for {
			st := s.p.State()
			if !s.swapped && st.NextStatus == "trackUnavailable" && st.NextID == "22" {
				if st.TrackID != "11" || st.Error != "" {
					return errors.New("standby stopped current track")
				}
				if err := s.p.SetNext("11", "33"); err != nil {
					return err
				}
				s.swapped = true
				break
			}
			if s.swapped && st.NextStatus == "ready" && st.NextID == "33" {
				s.ready = true
				break
			}
			if time.Now().After(deadline) {
				return errors.New("standby deadline")
			}
			time.Sleep(time.Millisecond)
		}
	}
	if sp := s.p.State().SignalPath; sp != nil {
		for _, stage := range sp.DSP {
			if stage.Kind == "transition" {
				s.stage = stage.Name
			}
		}
	}
	for i := 0; i < len(b); i += 4 {
		left, right := int16(binary.LittleEndian.Uint16(b[i:])), int16(binary.LittleEndian.Uint16(b[i+2:]))
		if math.Abs(float64(left)) > 128 && math.Abs(float64(right)) > 128 {
			s.both++
		}
	}
	return s.memoryOutput.Write(b)
}

func TestAutoMixReplacesMissingStandbyAndActuallyOverlapsBothSignals(t *testing.T) {
	sink := &relinkOutput{}
	opened := 0
	p := New(Config{Native: native.Config{Profile: t.TempDir()}, Resolver: missingSongResolver{},
		OpenOutput: func(codec.Format, float32) (Output, error) { opened++; return sink, nil }})
	sink.p = p
	defer p.Close()
	f := codec.Format{Codec: "alac", SampleRate: 8000, Bits: 16, Channels: 2}
	for channel, id := range []string{"11", "33"} {
		b := make([]byte, 32*8000*4)
		for i := 0; i < len(b)/4; i++ {
			v := int16(10000 * math.Sin(float64(i)*2*math.Pi*float64(300+channel*200)/8000))
			binary.LittleEndian.PutUint16(b[i*4+channel*2:], uint16(v))
		}
		_, err := p.offlineStore().Save(t.Context(), id, "lossless", 32000, func(format func(codec.Format) error, pcm func([]byte) error) error {
			if err := format(f); err != nil {
				return err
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
	if err := p.PlayWithNext(t.Context(), "11", 0, "lossless", "22"); err != nil {
		t.Fatal(err)
	}
	select {
	case <-p.job.done:
	case <-time.After(12 * time.Second):
		t.Fatal("playback deadline")
	}
	st := p.State()
	t.Logf("stage=%s played=%.3fs frames with both channels=%d outputs=%d", sink.stage, sink.Position(), sink.both, opened)
	if st.Status != "ended" || st.TrackID != "33" || st.PreviousID != "11" || st.Error != "" ||
		!sink.swapped || !sink.ready || opened != 1 || sink.both < 8000 || sink.stage == "" || sink.Position() >= 64 {
		t.Errorf("broken handoff: status=%q code=%q", st.Status, st.Error)
	}
}
