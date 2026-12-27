package player

import (
	"encoding/binary"
	"math"
	"testing"
)

func synthPCM16Stereo(sampleRate int, durationSec float64, ampFn func(t float64) float64) []byte {
	frames := int(float64(sampleRate) * durationSec)
	out := make([]byte, frames*4)
	for i := 0; i < frames; i++ {
		t := float64(i) / float64(sampleRate)
		amp := ampFn(t)
		val := int16(max(-32767.0, min(32767.0, amp*math.Sin(2*math.Pi*440.0*t)*32767.0)))
		binary.LittleEndian.PutUint16(out[i*4:], uint16(val))
		binary.LittleEndian.PutUint16(out[i*4+2:], uint16(val))
	}
	return out
}

func TestAutoFadeDiscardsPreviousEnvelope(t *testing.T) {
	a := newAutoCrossfadeAnalyzer(48000, 2, 2, 32768)
	a.pushWindow(1)
	a.Reset()
	a.pushWindow(0.001)
	if a.TailSilenceMs() != 0 || a.bodyCount != 1 || ComputeAutoFadeMs(9999, 500, 4, 0) != 0 {
		t.Fatal("previous track or mode influenced new envelope")
	}
	p := &Player{job: &job{}}
	for _, mode := range []string{"auto", "manual", "auto", "off", "auto"} {
		p.state.AutoFadeMs = 3500
		if err := p.SetCrossfade(CrossfadeConfig{Mode: mode}); err != nil || p.state.AutoFadeMs != 0 {
			t.Fatalf("switch to %s retained stale recommendation", mode)
		}
	}
	p.state.AutoFadeMs = 4000
	if err := p.Pause(true); err != nil || p.state.AutoFadeMs != 0 {
		t.Fatal("pause retained stale recommendation")
	}
}

func TestAutoCrossfadeDetectsTailSilenceGradualFadeAndProtectsShortTracks(t *testing.T) {
	// 1. Short tracks (< 15s) must never be clipped by auto crossfade.
	if got := ComputeAutoFadeMs(10_000, 0, 0, 0); got != 0 {
		t.Fatalf("expected 0 ms fade for 10s track, got %d", got)
	}
	// 18s track caps fade at 25% (<= 4500 ms).
	if got := ComputeAutoFadeMs(18_000, 0, 0, 0); got > 4500 || got < 1500 {
		t.Fatalf("expected capped fade for 18s track in [1500,4500], got %d", got)
	}

	// 2. Abrupt loud ending vs gradual fade-out vs long tail silence.
	abrupt := ComputeAutoFadeMs(210_000, 0, 0, 0)
	gradual := ComputeAutoFadeMs(210_000, 200, 6.0, 0)
	silent := ComputeAutoFadeMs(210_000, 3000, 2.0, 0)
	if !(abrupt > gradual && gradual >= 1500) {
		t.Fatalf("expected abrupt (%d) > gradual (%d) >= 1500", abrupt, gradual)
	}
	if silent > abrupt {
		t.Fatalf("expected tail silence (%d) <= abrupt (%d)", silent, abrupt)
	}

	// 3. Real PCM analysis: 2s loud body + 1.5s silence.
	analyzer := newAutoCrossfadeAnalyzer(44100, 2, 2, 32768.0)
	pcm := synthPCM16Stereo(44100, 3.5, func(t float64) float64 {
		if t < 2.0 {
			return 0.5
		}
		return 0.0
	})
	analyzer.Measure(pcm)
	if analyzer.TailSilenceMs() < 1200 {
		t.Fatalf("expected >= 1200ms tail silence, got %d", analyzer.TailSilenceMs())
	}
	fadeWithSilence := analyzer.RecommendedFadeMs(200_000, 0)
	if fadeWithSilence >= abrupt {
		t.Fatalf("expected shorter fade with tail silence (%d < %d)", fadeWithSilence, abrupt)
	}

	// 4. Reset clears tail silence cleanly (e.g. on Seek / Pause).
	analyzer.Reset()
	if analyzer.TailSilenceMs() != 0 || analyzer.DecayRateDbPerSec() != 0 {
		t.Fatalf("expected clean reset, got silence=%d decay=%f", analyzer.TailSilenceMs(), analyzer.DecayRateDbPerSec())
	}

	// 5. Real PCM gradual fade-out slope detection.
	fadePCM := synthPCM16Stereo(44100, 2.0, func(t float64) float64 {
		return 0.6 * math.Pow(0.05, t/2.0)
	})
	analyzer.Measure(fadePCM)
	if analyzer.DecayRateDbPerSec() < 3.0 {
		t.Fatalf("expected noticeable decay slope >= 3 dB/s, got %.2f", analyzer.DecayRateDbPerSec())
	}
}

func TestSmoothFadeGainAndConfigValidation(t *testing.T) {
	if SmoothFadeGain(0, true) != 0 || SmoothFadeGain(1, true) != 1 {
		t.Fatalf("fade-in endpoints wrong")
	}
	if SmoothFadeGain(0, false) != 1 || SmoothFadeGain(1, false) != 0 {
		t.Fatalf("fade-out endpoints wrong")
	}
	if math.Abs(SmoothFadeGain(0.5, true)-0.5) > 1e-6 {
		t.Fatalf("fade-in midpoint should be 0.5")
	}
	cfg, err := ValidateCrossfadeConfig(CrossfadeConfig{Mode: CrossfadeModeAuto})
	if err != nil || cfg.Mode != CrossfadeModeAuto {
		t.Fatalf("auto mode validation failed: %+v %v", cfg, err)
	}
	cfg, err = ValidateCrossfadeConfig(CrossfadeConfig{Mode: CrossfadeModeManual, Seconds: 20})
	if err != nil || cfg.Seconds != CrossfadeMaxSeconds {
		t.Fatalf("manual clamping failed: %+v %v", cfg, err)
	}
	if _, err := ValidateCrossfadeConfig(CrossfadeConfig{Mode: "bogus"}); err == nil {
		t.Fatalf("expected error on unknown crossfade mode")
	}
}
