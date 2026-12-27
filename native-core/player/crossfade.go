package player

import (
	"errors"
	"math"
)

const (
	CrossfadeModeOff    = "off"
	CrossfadeModeAuto   = "auto"
	CrossfadeModeManual = "manual"

	CrossfadeMinSeconds = 2
	CrossfadeMaxSeconds = 12

	autoFadeMinMs     int64   = 1500
	autoFadeMaxMs     int64   = 10000
	autoFadeMinTrack  int64   = 15000
	autoSilenceThresh float64 = -48.0 // dBFS
)

type CrossfadeConfig struct {
	Mode    string `json:"mode"`
	Seconds int    `json:"seconds"`
}

func ValidateCrossfadeConfig(cfg CrossfadeConfig) (CrossfadeConfig, error) {
	switch cfg.Mode {
	case "", CrossfadeModeOff:
		return CrossfadeConfig{Mode: CrossfadeModeOff, Seconds: 0}, nil
	case CrossfadeModeAuto:
		return CrossfadeConfig{Mode: CrossfadeModeAuto, Seconds: 0}, nil
	case CrossfadeModeManual:
		sec := cfg.Seconds
		if sec < CrossfadeMinSeconds {
			sec = CrossfadeMinSeconds
		}
		if sec > CrossfadeMaxSeconds {
			sec = CrossfadeMaxSeconds
		}
		return CrossfadeConfig{Mode: CrossfadeModeManual, Seconds: sec}, nil
	default:
		return CrossfadeConfig{}, errors.New("invalid")
	}
}

// SmoothFadeGain returns an equal-power cosine S-curve gain in [0, 1] for click-free transitions.
func SmoothFadeGain(progress float64, fadeIn bool) float64 {
	if progress <= 0 {
		if fadeIn {
			return 0
		}
		return 1
	}
	if progress >= 1 {
		if fadeIn {
			return 1
		}
		return 0
	}
	if fadeIn {
		return 0.5 * (1.0 - math.Cos(math.Pi*progress))
	}
	return 0.5 * (1.0 + math.Cos(math.Pi*progress))
}

// ComputeAutoFadeMs chooses a smooth crossfade duration (in ms) from the current track's
// duration, trailing silence, loudness decay slope (dB/s), and optional next-track intro silence.
// Protects short tracks from being clipped.
func ComputeAutoFadeMs(durationMs, tailSilenceMs int64, decayRateDbPerSec float64, nextIntroQuietMs int64) int64 {
	if durationMs < autoFadeMinTrack {
		return 0
	}
	// Start from a balanced default for full-level endings.
	fadeMs := 5500.0

	// Gradual natural fade-out in the song itself needs a shorter, tighter handoff.
	if decayRateDbPerSec >= 2.0 {
		reduction := min(decayRateDbPerSec*500.0, 3000.0)
		fadeMs -= reduction
	}
	// Long tail silence: tighten fade to skip dead air cleanly.
	if tailSilenceMs >= 600 {
		fadeMs = min(fadeMs, max(float64(autoFadeMinMs), 3800.0-float64(tailSilenceMs)*0.45))
	}
	// If the next track begins with a quiet intro, allow a slightly more generous overlap window.
	if nextIntroQuietMs >= 800 {
		fadeMs += min(float64(nextIntroQuietMs)*0.35, 1800.0)
	}

	// Never let crossfade consume more than 25% of a short track.
	maxForTrack := durationMs / 4
	clamped := int64(math.Round(fadeMs))
	if clamped < autoFadeMinMs {
		clamped = autoFadeMinMs
	}
	if clamped > autoFadeMaxMs {
		clamped = autoFadeMaxMs
	}
	if clamped > maxForTrack {
		clamped = maxForTrack
	}
	if clamped < 1000 {
		return 0
	}
	return clamped
}

// AutoCrossfadeAnalyzer inspects 50 ms PCM RMS windows in real time to measure
// trailing loudness decay and tail silence without allocating per packet.
type AutoCrossfadeAnalyzer struct {
	rate, width, channels int
	scale                 float64
	hopFrames             int
	accumFrames           int
	accumEnergy           float64

	bodyDbSum    float64
	bodyCount    int
	recentDb     [40]float64 // last 2 seconds (40 × 50 ms windows)
	recentCount  int
	recentCursor int
	tailQuietWin int
}

func newAutoCrossfadeAnalyzer(rate, width, channels int, scale float64) *AutoCrossfadeAnalyzer {
	hop := max(rate/20, 1) // 50 ms window
	return &AutoCrossfadeAnalyzer{
		rate:      rate,
		width:     width,
		channels:  channels,
		scale:     scale,
		hopFrames: hop,
	}
}

// Reset clears accumulated envelope history (called on seek, pause, or stop to prevent artifacts).
func (a *AutoCrossfadeAnalyzer) Reset() {
	if a == nil {
		return
	}
	a.accumFrames = 0
	a.accumEnergy = 0
	a.bodyDbSum = 0
	a.bodyCount = 0
	a.recentCount = 0
	a.recentCursor = 0
	a.tailQuietWin = 0
}

func (a *AutoCrossfadeAnalyzer) Measure(pcm []byte) {
	if a == nil || a.width <= 0 || a.channels <= 0 || a.scale <= 0 {
		return
	}
	frameBytes := a.width * a.channels
	for len(pcm) >= frameBytes {
		var frameSq float64
		for ch := 0; ch < a.channels; ch++ {
			s := sample(pcm[ch*a.width:], a.width) / a.scale
			frameSq += s * s
		}
		a.accumEnergy += frameSq / float64(a.channels)
		a.accumFrames++
		pcm = pcm[frameBytes:]
		if a.accumFrames >= a.hopFrames {
			a.pushWindow(a.accumEnergy / float64(a.accumFrames))
			a.accumFrames = 0
			a.accumEnergy = 0
		}
	}
}

func (a *AutoCrossfadeAnalyzer) pushWindow(meanSq float64) {
	db := -96.0
	if meanSq > 1e-10 {
		db = 10.0 * math.Log10(meanSq)
	}
	if db > -40.0 {
		a.bodyDbSum += db
		a.bodyCount++
	}
	bodyAvg := -16.0
	if a.bodyCount > 0 {
		bodyAvg = a.bodyDbSum / float64(a.bodyCount)
	}
	quietThresh := max(autoSilenceThresh, bodyAvg-20.0)
	if db <= quietThresh {
		a.tailQuietWin++
	} else {
		a.tailQuietWin = 0
	}
	a.recentDb[a.recentCursor] = db
	a.recentCursor = (a.recentCursor + 1) % len(a.recentDb)
	if a.recentCount < len(a.recentDb) {
		a.recentCount++
	}
}

func (a *AutoCrossfadeAnalyzer) TailSilenceMs() int64 {
	if a == nil {
		return 0
	}
	return int64(a.tailQuietWin) * 50
}

// DecayRateDbPerSec estimates the downward loudness slope (positive dB/s when fading out).
func (a *AutoCrossfadeAnalyzer) DecayRateDbPerSec() float64 {
	if a == nil || a.recentCount < 10 {
		return 0
	}
	n := a.recentCount
	half := n / 2
	var olderSum, newerSum float64
	start := (a.recentCursor - n + len(a.recentDb)) % len(a.recentDb)
	for i := 0; i < n; i++ {
		val := a.recentDb[(start+i)%len(a.recentDb)]
		if i < half {
			olderSum += val
		} else {
			newerSum += val
		}
	}
	olderAvg := olderSum / float64(half)
	newerAvg := newerSum / float64(n-half)
	spanSec := float64(n) * 0.05 * 0.5
	if spanSec <= 0 {
		return 0
	}
	drop := olderAvg - newerAvg
	if drop <= 0 {
		return 0
	}
	return drop / spanSec
}

func (a *AutoCrossfadeAnalyzer) RecommendedFadeMs(durationMs, nextIntroQuietMs int64) int64 {
	if a == nil {
		return ComputeAutoFadeMs(durationMs, 0, 0, nextIntroQuietMs)
	}
	return ComputeAutoFadeMs(durationMs, a.TailSilenceMs(), a.DecayRateDbPerSec(), nextIntroQuietMs)
}
