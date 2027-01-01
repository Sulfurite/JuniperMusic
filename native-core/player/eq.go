package player

import (
	"encoding/binary"
	"errors"
	"fmt"
	"math"
	"slices"
	"strings"

	"github.com/InkCitrus/apple-music-native-core/codec"
)

// EQFilterType identifies a supported parametric biquad filter shape.
type EQFilterType string

const (
	EQPeaking   EQFilterType = "peaking"
	EQLowShelf  EQFilterType = "lowshelf"
	EQHighShelf EQFilterType = "highshelf"
)

const (
	maxEQBands    = 64
	minPreampDB   = -24.0
	maxPreampDB   = 12.0
	minBandGainDB = -24.0
	maxBandGainDB = 24.0
	minBandFreqHz = 10.0
	maxBandFreqHz = 96000.0
	minBandQ      = 0.1
	maxBandQ      = 20.0
)

// EQBand defines one parametric or graphic equalizer filter stage.
type EQBand struct {
	Enabled bool         `json:"enabled"`
	Type    EQFilterType `json:"type"`
	Freq    float64      `json:"freq"`
	GainDB  float64      `json:"gainDb"`
	Q       float64      `json:"q"`
}

// EQConfig is an immutable equalizer configuration snapshot shared atomically
// between RPC callers and the active playback goroutine.
type EQConfig struct {
	Night    bool     `json:"night"`
	Enabled  bool     `json:"enabled"`
	PreampDB float64  `json:"preampDb"`
	Bands    []EQBand `json:"bands"`
	version  uint64
}

func normalizeFilterType(raw EQFilterType) (EQFilterType, bool) {
	switch strings.ToLower(strings.TrimSpace(string(raw))) {
	case "peaking", "pk":
		return EQPeaking, true
	case "lowshelf", "ls", "lsc", "lsq":
		return EQLowShelf, true
	case "highshelf", "hs", "hsc", "hsq":
		return EQHighShelf, true
	default:
		return "", false
	}
}

func finite(v float64) bool {
	return !math.IsNaN(v) && !math.IsInf(v, 0)
}

// ValidateEQConfig validates and returns an isolated canonical copy of cfg.
func ValidateEQConfig(cfg EQConfig) (EQConfig, error) {
	if !finite(cfg.PreampDB) || cfg.PreampDB < minPreampDB || cfg.PreampDB > maxPreampDB {
		return EQConfig{}, errors.New("invalid")
	}
	if len(cfg.Bands) > maxEQBands {
		return EQConfig{}, errors.New("invalid")
	}
	bands := make([]EQBand, len(cfg.Bands))
	for i, b := range cfg.Bands {
		kind, ok := normalizeFilterType(b.Type)
		if !ok {
			return EQConfig{}, errors.New("invalid")
		}
		if !finite(b.Freq) || !finite(b.GainDB) || !finite(b.Q) {
			return EQConfig{}, errors.New("invalid")
		}
		if b.GainDB < minBandGainDB || b.GainDB > maxBandGainDB {
			return EQConfig{}, errors.New("invalid")
		}
		q := b.Q
		if q == 0 {
			if kind == EQPeaking {
				q = 1.41
			} else {
				q = math.Sqrt2 / 2
			}
		}
		if b.Enabled {
			if b.Freq < minBandFreqHz || b.Freq > maxBandFreqHz || q < minBandQ || q > maxBandQ {
				return EQConfig{}, errors.New("invalid")
			}
		} else {
			if b.Freq < 0 || b.Freq > maxBandFreqHz || q < 0 || q > maxBandQ {
				return EQConfig{}, errors.New("invalid")
			}
		}
		bands[i] = EQBand{
			Enabled: b.Enabled,
			Type:    kind,
			Freq:    b.Freq,
			GainDB:  b.GainDB,
			Q:       q,
		}
	}
	return EQConfig{
		Night:    cfg.Night,
		Enabled:  cfg.Enabled,
		PreampDB: cfg.PreampDB,
		Bands:    bands,
	}, nil
}

// DSPStage describes this EQ configuration for SignalPath reporting.
func (c *EQConfig) DSPStage() (DSPStage, bool) {
	if c == nil || !c.Enabled {
		return DSPStage{}, false
	}
	activeBands := 0
	for _, b := range c.Bands {
		if b.Enabled {
			activeBands++
		}
	}
	return DSPStage{
		Kind:   "equalizer",
		Name:   "Equalizer",
		Detail: fmt.Sprintf("%+.1f dB · %d bands", c.PreampDB, activeBands),
	}, true
}

// eqCoeffs stores normalized Direct Form II Transposed biquad coefficients.
type eqCoeffs struct {
	b0, b1, b2, a1, a2 float64
	bypass             bool
}

// designBiquad computes Robert Bristow-Johnson Audio EQ Cookbook coefficients
// in double precision at the stream's native sample rate.
func designBiquad(kind EQFilterType, sampleRate, freq, gainDB, q float64) eqCoeffs {
	if sampleRate <= 0 || freq <= 0 || freq >= sampleRate*0.495 || math.Abs(gainDB) < 1e-6 {
		return eqCoeffs{b0: 1, bypass: true}
	}
	q = max(minBandQ, min(maxBandQ, q))
	A := math.Pow(10, gainDB/40.0)
	w0 := 2.0 * math.Pi * freq / sampleRate
	cosW0 := math.Cos(w0)
	sinW0 := math.Sin(w0)
	alpha := sinW0 / (2.0 * q)

	var b0, b1, b2, a0, a1, a2 float64
	switch kind {
	case EQPeaking:
		b0 = 1.0 + alpha*A
		b1 = -2.0 * cosW0
		b2 = 1.0 - alpha*A
		a0 = 1.0 + alpha/A
		a1 = -2.0 * cosW0
		a2 = 1.0 - alpha/A
	case EQLowShelf:
		t := 2.0 * math.Sqrt(A) * alpha
		b0 = A * ((A + 1.0) - (A-1.0)*cosW0 + t)
		b1 = 2.0 * A * ((A - 1.0) - (A+1.0)*cosW0)
		b2 = A * ((A + 1.0) - (A-1.0)*cosW0 - t)
		a0 = (A + 1.0) + (A-1.0)*cosW0 + t
		a1 = -2.0 * ((A - 1.0) + (A+1.0)*cosW0)
		a2 = (A + 1.0) + (A-1.0)*cosW0 - t
	case EQHighShelf:
		t := 2.0 * math.Sqrt(A) * alpha
		b0 = A * ((A + 1.0) + (A-1.0)*cosW0 + t)
		b1 = -2.0 * A * ((A - 1.0) + (A+1.0)*cosW0)
		b2 = A * ((A + 1.0) + (A-1.0)*cosW0 - t)
		a0 = (A + 1.0) - (A-1.0)*cosW0 + t
		a1 = 2.0 * ((A - 1.0) - (A+1.0)*cosW0)
		a2 = (A + 1.0) - (A-1.0)*cosW0 - t
	default:
		return eqCoeffs{b0: 1, bypass: true}
	}
	if a0 == 0 || !finite(a0) {
		return eqCoeffs{b0: 1, bypass: true}
	}
	return eqCoeffs{
		b0: b0 / a0,
		b1: b1 / a0,
		b2: b2 / a0,
		a1: a1 / a0,
		a2: a2 / a0,
	}
}

// magnitudeDB evaluates |H(e^{j*2*pi*f/fs})| in dB for verification tests.
func (c eqCoeffs) magnitudeDB(sampleRate, freq float64) float64 {
	if c.bypass {
		return 0
	}
	w := 2.0 * math.Pi * freq / sampleRate
	cos1, sin1 := math.Cos(w), math.Sin(w)
	cos2, sin2 := math.Cos(2*w), math.Sin(2*w)
	numRe := c.b0 + c.b1*cos1 + c.b2*cos2
	numIm := -(c.b1*sin1 + c.b2*sin2)
	denRe := 1.0 + c.a1*cos1 + c.a2*cos2
	denIm := -(c.a1*sin1 + c.a2*sin2)
	num2 := numRe*numRe + numIm*numIm
	den2 := denRe*denRe + denIm*denIm
	if den2 <= 0 || num2 <= 0 {
		return math.Inf(-1)
	}
	return 10.0 * math.Log10(num2/den2)
}

type eqChain struct {
	channels int
	preamp   float64
	active   bool
	stages   []eqCoeffs
	state    [][2]float64 // Direct Form II Transposed [z1, z2] per stage*channels+ch
}

func newEQChain(rate, channels int, cfg *EQConfig) *eqChain {
	chain := &eqChain{
		channels: channels,
		preamp:   1.0,
	}
	if cfg == nil || !cfg.Enabled || rate <= 0 || channels <= 0 {
		return chain
	}
	preamp := math.Pow(10, cfg.PreampDB/20.0)
	var stages []eqCoeffs
	for _, b := range cfg.Bands {
		if !b.Enabled {
			continue
		}
		c := designBiquad(b.Type, float64(rate), b.Freq, b.GainDB, b.Q)
		if !c.bypass {
			stages = append(stages, c)
		}
	}
	if len(stages) == 0 && math.Abs(cfg.PreampDB) < 1e-6 {
		// Enabled but acoustically flat (0 dB preamp, 0 dB bands): transparent bypass.
		return chain
	}
	chain.active = true
	chain.preamp = preamp
	chain.stages = stages
	chain.state = make([][2]float64, len(stages)*channels)
	return chain
}

func (c *eqChain) processFrame(frame []float64) {
	if !c.active {
		return
	}
	for ch := 0; ch < c.channels; ch++ {
		x := frame[ch] * c.preamp
		for s, coef := range c.stages {
			st := &c.state[s*c.channels+ch]
			y := coef.b0*x + st[0]
			st[0] = coef.b1*x - coef.a1*y + st[1]
			st[1] = coef.b2*x - coef.a2*y
			x = y
		}
		frame[ch] = x
	}
}

// eqProcessor manages live hot-swapping of EQ settings with a 15 ms raised-cosine
// dual-bank crossfade so parameter updates never produce clicks or unstable poles.
type eqProcessor struct {
	rate, channels int
	initialized    bool
	version        uint64
	current        *eqChain
	fadeFrom       *eqChain
	fadePos        int
	fadeLen        int
	scratch        []float64
}

func newEQProcessor(rate, channels int) *eqProcessor {
	return &eqProcessor{
		rate:     rate,
		channels: channels,
		current:  newEQChain(rate, channels, nil),
		scratch:  make([]float64, channels),
	}
}

func (e *eqProcessor) update(cfg *EQConfig) {
	var ver uint64
	if cfg != nil {
		ver = cfg.version
	}
	// Complete the current ramp before switching banks again. Otherwise a
	// fast slider jumps straight to the previous ramp's unfinished target.
	if e.fadeFrom != nil || (e.initialized && ver == e.version) {
		return
	}
	next := newEQChain(e.rate, e.channels, cfg)
	if e.initialized && (e.current.active || next.active) {
		e.fadeFrom = e.current
		e.fadePos = 0
		// 15 ms crossfade window at the native sample rate.
		e.fadeLen = max(1, e.rate*15/1000)
	} else {
		e.fadeFrom = nil
	}
	e.current = next
	e.version = ver
	e.initialized = true
}

func (e *eqProcessor) active() bool {
	return (e.current != nil && e.current.active) || e.fadeFrom != nil
}

func (e *eqProcessor) processInterleaved(samples []float64) {
	if !e.active() {
		return
	}
	ch := e.channels
	if e.fadeFrom == nil {
		for i := 0; i+ch <= len(samples); i += ch {
			e.current.processFrame(samples[i : i+ch])
		}
		return
	}
	for i := 0; i+ch <= len(samples); i += ch {
		frame := samples[i : i+ch]
		if e.fadeFrom != nil {
			copy(e.scratch, frame)
			e.fadeFrom.processFrame(e.scratch)
			e.current.processFrame(frame)
			e.fadePos++
			t := float64(e.fadePos) / float64(e.fadeLen)
			w := 0.5 * (1.0 - math.Cos(math.Pi*t))
			inv := 1.0 - w
			for c := 0; c < ch; c++ {
				frame[c] = inv*e.scratch[c] + w*frame[c]
			}
			if e.fadePos >= e.fadeLen {
				e.fadeFrom = nil
			}
		} else {
			e.current.processFrame(frame)
		}
	}
}

// audioPipeline chains pre-EQ LUFS metering, floating-point parametric EQ with
// unlimited headroom, and a linked 5 ms lookahead limiter (-1 dBFS) before
// quantizing back to packed PCM. When both normalization and EQ are inactive
// and settled, input PCM is returned unmodified for bit-exact transparency.
type audioPipeline struct {
	night     nightCompressor
	format    codec.Format
	width     int
	channels  int
	scale     float64
	eq        *eqProcessor
	level     *normalizer
	floatBuf  []float64
	consumed  int
	gain      float64
	outBuf    []byte
	profile   string
	trackID   string
	quality   string
	fromStart bool
	allowNorm bool
	framesIn  int64
}

func newAudioPipeline(format codec.Format, profile, trackID, quality string, fromStart, allowNorm bool) *audioPipeline {
	return &audioPipeline{
		format:    format,
		width:     int(format.Bits / 8),
		channels:  int(format.Channels),
		scale:     math.Ldexp(1, int(format.Bits)-1),
		eq:        newEQProcessor(int(format.SampleRate), int(format.Channels)),
		gain:      1.0,
		profile:   profile,
		trackID:   trackID,
		quality:   quality,
		fromStart: fromStart,
		allowNorm: allowNorm,
	}
}

func floatPeak(samples []float64) float64 {
	var high float64
	for _, s := range samples {
		if a := math.Abs(s); a > high {
			high = a
		}
	}
	return high
}

func writeSample(b []byte, width int, x int32) {
	switch width {
	case 2:
		binary.LittleEndian.PutUint16(b, uint16(x))
	case 3:
		b[0], b[1], b[2] = byte(x), byte(x>>8), byte(x>>16)
	case 4:
		binary.LittleEndian.PutUint32(b, uint32(x))
	}
}

func (a *audioPipeline) rampAndQuantize(dst []byte, samples []float64, end float64) {
	frames := len(samples) / a.channels
	if frames == 0 {
		return
	}
	delta := (end - a.gain) / float64(frames)
	pos := 0
	for i := 0; i < len(samples); i += a.channels {
		a.gain += delta
		for ch := 0; ch < a.channels; ch++ {
			scaled := math.Round(samples[i+ch] * a.gain * a.scale)
			x := int32(max(-a.scale, min(a.scale-1, scaled)))
			writeSample(dst[pos:], a.width, x)
			pos += a.width
		}
	}
	a.gain = end
}

// process runs decoded PCM through LUFS measurement (pre-EQ), EQ, normalization
// gain, and linked lookahead peak limiting. Returns a slice valid until the next call.
func (a *audioPipeline) process(cache *loudnessCache, pcm []byte, target int32, eqCfg *EQConfig, final bool) []byte {
	if !a.allowNorm {
		target = 0
	}
	a.eq.update(eqCfg)
	night := !a.allowNorm && eqCfg != nil && eqCfg.Night
	eqActive := a.eq.active() || night || a.night.mix > 0

	// Complete transparent bypass when neither normalization nor EQ is active and
	// the lookahead buffer has drained back to exact unity gain.
	if target == 0 && !eqActive && len(a.floatBuf) == a.consumed && a.gain == 1.0 {
		if a.level != nil {
			a.level.complete = false
		}
		a.framesIn += int64(len(pcm)) / int64(a.channels*a.width)
		return pcm
	}

	// Lazily initialize LUFS normalizer on first active target, preserving full-track accuracy.
	if a.level == nil && target != 0 && cache != nil {
		a.level = cache.start(a.profile, a.trackID, a.quality, a.format, a.fromStart && a.framesIn == 0)
		if a.level != nil && a.framesIn != 0 {
			a.gain = 1.0
		}
	}

	// Measure K-weighted loudness on pre-EQ decoded PCM so cached LUFS reflects the track itself.
	if a.level != nil {
		if target == 0 {
			a.level.complete = false
		} else if m := a.level.meter; m != nil && len(pcm) > 0 {
			before := m.total.count
			m.measure(pcm, a.width, a.channels, a.scale)
			if before != m.total.count {
				a.level.level = m.integrated()
			}
		}
	}

	// Compact pending lookahead samples and append newly decoded float64 samples.
	left := copy(a.floatBuf, a.floatBuf[a.consumed:])
	a.floatBuf = a.floatBuf[:left]
	a.consumed = 0

	if len(pcm) > 0 {
		nSamples := len(pcm) / a.width
		a.framesIn += int64(nSamples / a.channels)
		startIdx := len(a.floatBuf)
		a.floatBuf = slices.Grow(a.floatBuf, nSamples)[:startIdx+nSamples]
		invScale := 1.0 / a.scale
		for i, off := 0, 0; i < nSamples; i, off = i+1, off+a.width {
			a.floatBuf[startIdx+i] = sample(pcm[off:], a.width) * invScale
		}
		// Run parametric EQ with unlimited float64 headroom before lookahead limiting.
		a.eq.processInterleaved(a.floatBuf[startIdx:])
		a.night.process(a.floatBuf[startIdx:], a.channels, a.format.SampleRate, night)
	}

	// Wait for the initial 400 ms loudness window on first play when normalizing.
	if !final && target != 0 && a.level != nil && a.level.meter != nil && a.level.meter.hops < 4 {
		return nil
	}

	desired := 1.0
	if target != 0 && a.level != nil && !math.IsInf(a.level.level, -1) {
		boost := 12.0
		if a.level.meter != nil {
			boost = min(boost, 0.6*float64(a.level.meter.total.count-1))
		}
		desired = math.Pow(10, min(boost, float64(target)-a.level.level)/20.0)
	}

	// Linked 5 ms lookahead limiter holds peaks to -1 dBFS whenever normalization
	// OR EQ is active, preventing clipping while preserving stereo imaging.
	stepSamples := max(a.channels, (int(a.format.SampleRate)/200)*a.channels)
	const ceilingMinus1dB = 0.8912509381337456 // 10^(-1/20)
	ceiling := ceilingMinus1dB
	if target == 0 && !eqActive {
		ceiling = 1.0
	}

	a.outBuf = a.outBuf[:0]
	rem := a.floatBuf
	current := floatPeak(rem[:min(stepSamples, len(rem))])
	flushAll := final || (target == 0 && !eqActive)

	for len(rem) >= 2*stepSamples || (flushAll && len(rem) > 0) {
		block := rem[:min(stepSamples, len(rem))]
		rem = rem[len(block):]
		next := floatPeak(rem[:min(stepSamples, len(rem))])

		tau := 0.35
		if target == 0 && !eqActive {
			tau = 0.015
		} else if desired < a.gain {
			tau = 0.08
		}
		seconds := float64(len(block)/a.channels) / float64(a.format.SampleRate)
		end := desired + (a.gain-desired)*math.Exp(-seconds/tau)
		if math.Abs(end-desired) < 1e-5 {
			end = desired
		}
		if current > 0 {
			a.gain = min(a.gain, ceiling/current)
		}
		peakPair := max(current, next)
		if peakPair > 0 {
			end = min(end, ceiling/peakPair)
		}

		needBytes := len(block) * a.width
		outStart := len(a.outBuf)
		a.outBuf = slices.Grow(a.outBuf, needBytes)[:outStart+needBytes]
		a.rampAndQuantize(a.outBuf[outStart:], block, end)
		current = next
	}

	a.consumed = len(a.floatBuf) - len(rem)
	return a.outBuf
}
