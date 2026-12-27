package player

import (
	"bytes"
	"math"
	"testing"

	"github.com/InkCitrus/apple-music-native-core/codec"
)

func TestRapidPresetChangesFinishCurrentRamp(t *testing.T) {
	e := newEQProcessor(48000, 1)
	e.update(nil)
	previous := 0.2
	for i := 1; i < 2200; i++ {
		e.update(&EQConfig{Enabled: true, PreampDB: []float64{-18, 9}[i%2], version: uint64(i)})
		frame := []float64{0.2}
		e.processInterleaved(frame)
		if math.IsNaN(frame[0]) || math.Abs(frame[0]-previous) > 0.002 {
			t.Fatalf("abrupt change at %d: %v -> %v", i, previous, frame[0])
		}
		previous = frame[0]
	}
}

func rmsDB(pcm []byte, width int) float64 {
	if len(pcm) == 0 {
		return math.Inf(-1)
	}
	scale := math.Ldexp(1, width*8-1)
	var sum float64
	count := 0
	for off := 0; off+width <= len(pcm); off += width {
		x := sample(pcm[off:], width) / scale
		sum += x * x
		count++
	}
	if count == 0 || sum == 0 {
		return math.Inf(-1)
	}
	return 10 * math.Log10(sum/float64(count))
}

func runPipelinePackets(t *testing.T, pipe *audioPipeline, cache *loudnessCache, pcm []byte, target int32, cfg *EQConfig) []byte {
	t.Helper()
	var out bytes.Buffer
	chunk := 1021 * pipe.width * pipe.channels
	for rest := pcm; len(rest) > 0; {
		n := min(len(rest), chunk)
		out.Write(pipe.process(cache, rest[:n], target, cfg, false))
		rest = rest[n:]
	}
	out.Write(pipe.process(cache, nil, target, cfg, true))
	if out.Len() != len(pcm) {
		t.Fatalf("pipeline changed byte count: got %d, want %d", out.Len(), len(pcm))
	}
	return out.Bytes()
}

func TestBiquadFrequencyResponseAcrossSampleRates(t *testing.T) {
	rates := []uint32{44100, 48000, 96000, 192000}
	for _, rate := range rates {
		fs := float64(rate)
		// 1. Peaking +6 dB at 1 kHz: ~+6 dB at 1 kHz, ~0 dB far away.
		pk := designBiquad(EQPeaking, fs, 1000, 6.0, 1.41)
		if got := pk.magnitudeDB(fs, 1000); math.Abs(got-6.0) > 0.05 {
			t.Fatalf("rate=%d PK@1kHz got %.3f dB, want +6.0", rate, got)
		}
		if got := pk.magnitudeDB(fs, 60); math.Abs(got) > 0.25 {
			t.Fatalf("rate=%d PK@60Hz got %.3f dB, want ~0", rate, got)
		}
		// 2. LowShelf +6 dB at 200 Hz: ~+6 dB at 30 Hz, ~+3 dB at 200 Hz, ~0 dB at 8 kHz.
		ls := designBiquad(EQLowShelf, fs, 200, 6.0, math.Sqrt2/2)
		if got := ls.magnitudeDB(fs, 30); math.Abs(got-6.0) > 0.25 {
			t.Fatalf("rate=%d LS@30Hz got %.3f dB, want ~+6.0", rate, got)
		}
		if got := ls.magnitudeDB(fs, 200); math.Abs(got-3.0) > 0.15 {
			t.Fatalf("rate=%d LS@200Hz got %.3f dB, want ~+3.0", rate, got)
		}
		if got := ls.magnitudeDB(fs, 8000); math.Abs(got) > 0.15 {
			t.Fatalf("rate=%d LS@8kHz got %.3f dB, want ~0", rate, got)
		}
		// 3. HighShelf -6 dB at 4 kHz: ~0 dB at 100 Hz, ~-3 dB at 4 kHz, ~-6 dB at 16 kHz.
		hs := designBiquad(EQHighShelf, fs, 4000, -6.0, math.Sqrt2/2)
		if got := hs.magnitudeDB(fs, 100); math.Abs(got) > 0.15 {
			t.Fatalf("rate=%d HS@100Hz got %.3f dB, want ~0", rate, got)
		}
		if got := hs.magnitudeDB(fs, 4000); math.Abs(got-(-3.0)) > 0.25 {
			t.Fatalf("rate=%d HS@4kHz got %.3f dB, want ~-3.0", rate, got)
		}
		if got := hs.magnitudeDB(fs, 16000); math.Abs(got-(-6.0)) > 0.7 {
			t.Fatalf("rate=%d HS@16kHz got %.3f dB, want ~-6.0", rate, got)
		}

		// Time-domain PCM verification through the actual audioPipeline at each sample rate.
		f := codec.Format{Codec: "alac", SampleRate: rate, Bits: 24, Channels: 2}
		in := tone(f, 1, 1000, 0.1)
		cfg := &EQConfig{
			Enabled:  true,
			PreampDB: 0,
			Bands:    []EQBand{{Enabled: true, Type: EQPeaking, Freq: 1000, GainDB: 6.0, Q: 1.41}},
			version:  1,
		}
		pipe := newAudioPipeline(f, "", "eq-test", "hires", true, true)
		out := runPipelinePackets(t, pipe, nil, in, 0, cfg)
		// Measure steady-state second half to exclude filter startup transient.
		half := len(in) / 2
		diff := rmsDB(out[half:], 3) - rmsDB(in[half:], 3)
		if math.Abs(diff-6.0) > 0.15 {
			t.Fatalf("rate=%d time-domain PK gain diff=%.3f dB, want +6.0 dB", rate, diff)
		}
	}
}

func TestEQPreampAndBypassTransparency(t *testing.T) {
	f := codec.Format{Codec: "alac", SampleRate: 48000, Bits: 24, Channels: 2}
	in := tone(f, 1, 1000, 0.2)

	// Bypass when disabled must be bit-for-bit identical.
	pipe := newAudioPipeline(f, "", "1", "lossless", true, true)
	outOff := runPipelinePackets(t, pipe, nil, in, 0, &EQConfig{Enabled: false, PreampDB: -6, version: 1})
	if !bytes.Equal(outOff, in) {
		t.Fatal("disabled EQ modified PCM bytes")
	}

	// Preamp -6 dB with flat bands halves amplitude (-6 dB).
	pipe = newAudioPipeline(f, "", "1", "lossless", true, true)
	outPre := runPipelinePackets(t, pipe, nil, in, 0, &EQConfig{Enabled: true, PreampDB: -6.0, version: 2})
	half := len(in) / 2
	diff := rmsDB(outPre[half:], 3) - rmsDB(in[half:], 3)
	if math.Abs(diff-(-6.0)) > 0.1 {
		t.Fatalf("preamp -6 dB produced %.3f dB delta", diff)
	}
}

func TestEQClippingProtectionEvenWithoutNormalization(t *testing.T) {
	f := codec.Format{Codec: "alac", SampleRate: 48000, Bits: 16, Channels: 2}
	// Loud 0.75 amplitude sine boosted by +12 dB EQ + +6 dB preamp would massively clip without limiter.
	in := tone(f, 1, 1000, 0.75)
	cfg := &EQConfig{
		Enabled:  true,
		PreampDB: 6.0,
		Bands:    []EQBand{{Enabled: true, Type: EQPeaking, Freq: 1000, GainDB: 12.0, Q: 1.0}},
		version:  1,
	}
	pipe := newAudioPipeline(f, "", "clip", "lossless", true, true)
	out := runPipelinePackets(t, pipe, nil, in, 0, cfg)
	high := peak(out, 2) / 32768.0
	// Must stay safely capped at ~-1 dBFS (0.8913), never hitting full-scale clipping (~1.0).
	if high > 0.8925 || high < 0.88 {
		t.Fatalf("expected limiter peak near -1 dBFS (0.891), got %.4f", high)
	}
}

func TestEQCompatibleWithLUFSNormalizationAndCache(t *testing.T) {
	f := codec.Format{Codec: "alac", SampleRate: 48000, Bits: 24, Channels: 2}
	in := tone(f, 3, 1000, 0.1) // -20 LUFS sine
	var cacheWithEQ, cacheFlat loudnessCache

	// Run flat normalization to get reference cached loudness.
	pFlat := newAudioPipeline(f, "", "track-1", "lossless", true, true)
	runPipelinePackets(t, pFlat, &cacheFlat, in, -14, nil)
	cacheFlat.remember("", pFlat.level)

	// Run normalization with +9 dB EQ active: pre-EQ loudness cache must match flat, and peaks must not clip.
	pEQ := newAudioPipeline(f, "", "track-1", "lossless", true, true)
	cfg := &EQConfig{
		Enabled:  true,
		PreampDB: 0,
		Bands:    []EQBand{{Enabled: true, Type: EQPeaking, Freq: 1000, GainDB: 9.0, Q: 1.41}},
		version:  1,
	}
	out := runPipelinePackets(t, pEQ, &cacheWithEQ, in, -14, cfg)
	cacheWithEQ.remember("", pEQ.level)

	if len(cacheFlat.tracks) != 1 || len(cacheWithEQ.tracks) != 1 {
		t.Fatalf("expected 1 cached loudness entry each: flat=%d withEQ=%d", len(cacheFlat.tracks), len(cacheWithEQ.tracks))
	}
	flatLUFS := cacheFlat.tracks[0].Level
	eqLUFS := cacheWithEQ.tracks[0].Level
	if math.Abs(flatLUFS-eqLUFS) > 0.01 {
		t.Fatalf("EQ polluted cached track LUFS: flat=%.3f withEQ=%.3f", flatLUFS, eqLUFS)
	}
	if high := peak(out, 3) / math.Ldexp(1, 23); high > 0.8925 {
		t.Fatalf("EQ + normalization exceeded -1 dBFS ceiling: %.4f", high)
	}
}

func TestEQLiveHotSwapHasNoClickDiscontinuity(t *testing.T) {
	f := codec.Format{Codec: "alac", SampleRate: 48000, Bits: 24, Channels: 2}
	// Smooth 100 Hz sine wave (small max sample-to-sample step: 2*pi*100/48000 * 0.25 ≈ 0.0033).
	in := tone(f, 1, 100, 0.25)
	pipe := newAudioPipeline(f, "", "clickless", "lossless", true, true)

	cfgA := &EQConfig{
		Enabled:  true,
		PreampDB: 0,
		Bands:    []EQBand{{Enabled: true, Type: EQPeaking, Freq: 100, GainDB: -6.0, Q: 1.0}},
		version:  1,
	}
	cfgB := &EQConfig{
		Enabled:  true,
		PreampDB: 0,
		Bands:    []EQBand{{Enabled: true, Type: EQPeaking, Freq: 100, GainDB: 6.0, Q: 1.0}},
		version:  2,
	}

	// Feed first half with cfgA, then hot-swap to cfgB mid-stream.
	mid := (len(in) / 2) / 6 * 6
	var out bytes.Buffer
	out.Write(pipe.process(nil, in[:mid], 0, cfgA, false))
	out.Write(pipe.process(nil, in[mid:], 0, cfgB, false))
	out.Write(pipe.process(nil, nil, 0, cfgB, true))

	pcm := out.Bytes()
	scale := math.Ldexp(1, 23)
	// Skip initial startup fade-in (first 100 ms) and check max sample-to-sample delta across transition.
	startFrame := 4800
	prevL := sample(pcm[startFrame*6:], 3) / scale
	var maxStep float64
	for frame := startFrame + 1; frame < len(pcm)/6; frame++ {
		curL := sample(pcm[frame*6:], 3) / scale
		if d := math.Abs(curL - prevL); d > maxStep {
			maxStep = d
		}
		prevL = curL
	}
	// An abrupt 12 dB jump on a 0.25-amplitude wave would cause a ~0.35 jump; smooth crossfade stays < 0.02.
	if maxStep > 0.02 {
		t.Fatalf("detected click/discontinuity on live EQ hot-swap: max sample step=%.5f", maxStep)
	}
}

func TestValidateEQConfigRejectsInvalid(t *testing.T) {
	if _, err := ValidateEQConfig(EQConfig{Enabled: true, PreampDB: math.NaN()}); err == nil {
		t.Fatal("accepted NaN preamp")
	}
	if _, err := ValidateEQConfig(EQConfig{Enabled: true, PreampDB: 20}); err == nil {
		t.Fatal("accepted preamp > +12 dB")
	}
	if _, err := ValidateEQConfig(EQConfig{
		Enabled: true,
		Bands:   []EQBand{{Enabled: true, Type: "bandpass", Freq: 1000, GainDB: 3, Q: 1}},
	}); err == nil {
		t.Fatal("accepted unsupported filter type")
	}
	if _, err := ValidateEQConfig(EQConfig{
		Enabled: true,
		Bands:   []EQBand{{Enabled: true, Type: EQPeaking, Freq: 200000, GainDB: 3, Q: 1}},
	}); err == nil {
		t.Fatal("accepted out-of-range frequency")
	}
	valid, err := ValidateEQConfig(EQConfig{
		Enabled:  true,
		PreampDB: -5.5,
		Bands: []EQBand{
			{Enabled: true, Type: "LSC", Freq: 105, GainDB: 4.5, Q: 0},
			{Enabled: true, Type: "PK", Freq: 1000, GainDB: -2.0, Q: 1.41},
			{Enabled: false, Type: "HS", Freq: 0, GainDB: 0, Q: 0},
		},
	})
	if err != nil {
		t.Fatalf("valid config rejected: %v", err)
	}
	if valid.Bands[0].Type != EQLowShelf || valid.Bands[0].Q <= 0.7 || valid.Bands[1].Type != EQPeaking {
		t.Fatalf("unexpected normalized bands: %+v", valid.Bands)
	}
}
