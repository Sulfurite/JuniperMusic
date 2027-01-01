package player

import (
	"context"
	"testing"

	"github.com/InkCitrus/apple-music-native-core/audio"
	"github.com/InkCitrus/apple-music-native-core/codec"
)

type stubInfoSink struct {
	info audio.OutputInfo
}

func (s *stubInfoSink) Write([]byte) error   { return nil }
func (s *stubInfoSink) Pause(bool) error     { return nil }
func (s *stubInfoSink) Volume(float32) error { return nil }
func (s *stubInfoSink) Position() float64    { return 0 }
func (s *stubInfoSink) Abort()               {}
func (s *stubInfoSink) Close() float64       { return 0 }
func (s *stubInfoSink) Info() audio.OutputInfo {
	return s.info
}

func TestBuildSignalPathBitPerfectClassification(t *testing.T) {
	hiRes := codec.Format{Codec: "alac", SampleRate: 96000, Bits: 24, Channels: 2}
	lossless := codec.Format{Codec: "alac", SampleRate: 44100, Bits: 16, Channels: 2}
	aac := codec.Format{Codec: "aac", SampleRate: 44100, Bits: 16, Channels: 2}

	// Hi-Res + Exclusive + exact rate + 24-bit (or 32-bit container) + no DSP => bit-perfect.
	sp := BuildSignalPath(&hiRes, &audio.OutputInfo{
		DeviceID:   "dac-1",
		DeviceName: "USB DAC",
		Mode:       "exclusive",
		SampleRate: 96000,
		Bits:       32,
		Channels:   2,
	}, 96000, false, 0)
	if sp == nil || !sp.BitPerfect || sp.Source.Quality != "hires" || len(sp.DSP) != 0 {
		t.Fatalf("expected bit-perfect Hi-Res exclusive, got %+v", sp)
	}

	// Lossless + Exclusive + exact rate + 16-bit => bit-perfect.
	sp = BuildSignalPath(&lossless, &audio.OutputInfo{
		DeviceID:   "dac-1",
		DeviceName: "USB DAC",
		Mode:       "exclusive",
		SampleRate: 44100,
		Bits:       16,
		Channels:   2,
	}, 44100, false, 0)
	if !sp.BitPerfect || sp.Source.Quality != "lossless" {
		t.Fatalf("expected bit-perfect lossless exclusive, got %+v", sp)
	}

	// Shared mode is never bit-perfect.
	sp = BuildSignalPath(&hiRes, &audio.OutputInfo{
		DeviceID:   "dac-1",
		DeviceName: "USB DAC",
		Mode:       "shared",
		SampleRate: 96000,
		Bits:       24,
		Channels:   2,
	}, 96000, false, 0)
	if sp.BitPerfect {
		t.Fatalf("shared mode must not be bit-perfect: %+v", sp)
	}

	// Mismatched sample rate is not bit-perfect.
	sp = BuildSignalPath(&hiRes, &audio.OutputInfo{
		DeviceID:   "dac-1",
		DeviceName: "USB DAC",
		Mode:       "exclusive",
		SampleRate: 48000,
		Bits:       24,
		Channels:   2,
	}, 48000, false, 0)
	if sp.BitPerfect {
		t.Fatalf("mismatched rate must not be bit-perfect: %+v", sp)
	}

	// Bit depth truncation is not bit-perfect.
	sp = BuildSignalPath(&hiRes, &audio.OutputInfo{
		DeviceID:   "dac-1",
		DeviceName: "USB DAC",
		Mode:       "exclusive",
		SampleRate: 96000,
		Bits:       16,
		Channels:   2,
	}, 96000, false, 0)
	if sp.BitPerfect {
		t.Fatalf("bit truncation must not be bit-perfect: %+v", sp)
	}

	// Lossy AAC is never bit-perfect even in Exclusive mode.
	sp = BuildSignalPath(&aac, &audio.OutputInfo{
		DeviceID:   "dac-1",
		DeviceName: "USB DAC",
		Mode:       "exclusive",
		SampleRate: 44100,
		Bits:       16,
		Channels:   2,
	}, 44100, false, 0)
	if sp.BitPerfect || sp.Source.Quality != "aac" {
		t.Fatalf("AAC must not be bit-perfect: %+v", sp)
	}

	// LUFS normalization active => DSP listed and not bit-perfect.
	sp = BuildSignalPath(&hiRes, &audio.OutputInfo{
		DeviceID:   "dac-1",
		DeviceName: "USB DAC",
		Mode:       "exclusive",
		SampleRate: 96000,
		Bits:       24,
		Channels:   2,
	}, 96000, false, -14)
	if sp.BitPerfect || len(sp.DSP) != 1 || sp.DSP[0].Kind != "normalization" || sp.DSP[0].Detail != "-14 LUFS" {
		t.Fatalf("expected normalization DSP stage, got %+v", sp)
	}

	// Live radio bypasses normalization.
	sp = BuildSignalPath(&aac, nil, 48000, true, -14)
	if len(sp.DSP) != 0 || sp.Output.SampleRate != 48000 {
		t.Fatalf("live radio should bypass normalization: %+v", sp)
	}
}

func TestPlayerOutputConfigAndSignalPathInState(t *testing.T) {
	var seenCfg audio.OutputConfig
	p := New(Config{
		OpenOutputWithConfig: func(f codec.Format, _ float32, cfg audio.OutputConfig) (Output, error) {
			seenCfg = cfg
			return &stubInfoSink{info: audio.OutputInfo{
				DeviceID:          cfg.DeviceID,
				DeviceName:        "Headphones DAC",
				Mode:              "shared",
				SampleRate:        48000,
				Bits:              24,
				Channels:          f.Channels,
				DeviceFallback:    false,
				ExclusiveFallback: "busy",
			}}, nil
		},
	})
	defer p.Close()

	ctx := context.Background()
	if err := p.SetOutputConfig(ctx, audio.OutputConfig{DeviceID: "wasapi-headphones", Exclusive: true}); err != nil {
		t.Fatal(err)
	}
	if got := p.OutputConfig(); got.DeviceID != "wasapi-headphones" || !got.Exclusive {
		t.Fatalf("unexpected config: %+v", got)
	}
	// Empty device ID normalizes to "default".
	if err := p.SetOutputConfig(ctx, audio.OutputConfig{DeviceID: "   ", Exclusive: true}); err != nil {
		t.Fatal(err)
	}
	if got := p.OutputConfig(); got.DeviceID != "default" || !got.Exclusive {
		t.Fatalf("expected normalized default, got %+v", got)
	}
	// Invalid control chars rejected.
	if err := p.SetOutputConfig(ctx, audio.OutputConfig{DeviceID: "bad\nid"}); err == nil {
		t.Fatal("expected invalid device ID rejection")
	}

	// Opening output populates SignalPath and fallback info in State().
	if err := p.SetOutputConfig(ctx, audio.OutputConfig{DeviceID: "wasapi-headphones", Exclusive: true}); err != nil {
		t.Fatal(err)
	}
	jctx, cancel := context.WithCancel(ctx)
	defer cancel()
	j := &job{ctx: jctx, cancel: cancel, done: make(chan struct{})}
	p.mu.Lock()
	p.job = j
	p.mu.Unlock()

	f := codec.Format{Codec: "alac", SampleRate: 96000, Bits: 24, Channels: 2}
	if err := p.openOutput(j, f); err != nil {
		t.Fatal(err)
	}
	if seenCfg.DeviceID != "wasapi-headphones" || !seenCfg.Exclusive {
		t.Fatalf("output config not forwarded: %+v", seenCfg)
	}
	st := p.State()
	if st.SignalPath == nil {
		t.Fatal("expected signalPath in state")
	}
	if st.SignalPath.Output.ExclusiveFallback != "busy" || st.SignalPath.Output.DeviceName != "Headphones DAC" || st.SignalPath.BitPerfect {
		t.Fatalf("unexpected signalPath: %+v", st.SignalPath)
	}
	// Toggling normalization reflects live in SignalPath.
	if err := p.Normalization("normal"); err != nil {
		t.Fatal(err)
	}
	st = p.State()
	if len(st.SignalPath.DSP) != 1 || st.SignalPath.DSP[0].Kind != "normalization" {
		t.Fatalf("normalization missing from signalPath: %+v", st.SignalPath)
	}
	// Enabling EQ reflects live in SignalPath alongside normalization.
	if err := p.SetEqualizer(EQConfig{
		Enabled:  true,
		PreampDB: -3.0,
		Bands:    []EQBand{{Enabled: true, Type: EQPeaking, Freq: 1000, GainDB: 3.0, Q: 1.41}},
	}); err != nil {
		t.Fatal(err)
	}
	st = p.State()
	if len(st.SignalPath.DSP) != 2 || st.SignalPath.DSP[1].Kind != "equalizer" {
		t.Fatalf("equalizer missing from signalPath: %+v", st.SignalPath)
	}
	close(j.done)
}

func TestSignalRequiresDeviceConfirmation(t *testing.T) {
	f := codec.Format{Codec: "alac", Bits: 24, SampleRate: 48000, Channels: 2}
	for _, info := range []*audio.OutputInfo{nil, {Mode: "exclusive", SampleRate: 48000, Channels: 2}, {Mode: "exclusive", SampleRate: 48000, Bits: 24, Channels: 1}} {
		if BuildSignalPath(&f, info, 48000, false, 0).BitPerfect {
			t.Fatal(info)
		}
	}
	info := &audio.OutputInfo{Mode: "exclusive", SampleRate: 48000, Bits: 24, Channels: 2}
	for _, kind := range []string{"volume", "normalization", "equalizer", "resample", "transition", "night"} {
		if BuildSignalPath(&f, info, 48000, false, 0, DSPStage{Kind: kind}).BitPerfect {
			t.Fatal(kind)
		}
	}
}
