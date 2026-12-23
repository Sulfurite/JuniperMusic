package player

import (
	"encoding/binary"
	"errors"
	"math"
)

// Normalization is independent of the output volume, mute and crossfade.
// The decoder reads this setting between packets. Radio has its own decoder.
func (p *Player) Normalization(mode string) error {
	var target int32
	switch mode {
	case "off":
	case "quiet":
		target = -19
	case "normal":
		target = -14
	case "loud":
		target = -11
	default:
		return errors.New("invalid")
	}
	p.targetLUFS.Store(target)
	return nil
}

type normalizer struct {
	key                   string
	rate, width, channels int
	scale                 float64
	meter                 *loudnessMeter // nil on replay of a fully measured song
	complete              bool
	level                 float64
	buffer                []byte
	consumed              int
	gain                  float64
}

// Interleaved packed signed PCM, as used by both native audio outputs.
func sample(b []byte, width int) float64 {
	switch width {
	case 2:
		return float64(int16(binary.LittleEndian.Uint16(b)))
	case 3:
		return float64(int32(b[0]) | int32(b[1])<<8 | int32(int8(b[2]))<<16)
	default:
		return float64(int32(binary.LittleEndian.Uint32(b)))
	}
}

func peak(b []byte, width int) float64 {
	var high float64
	for len(b) > 0 {
		high = max(high, math.Abs(sample(b, width)))
		b = b[width:]
	}
	return high
}

func (n *normalizer) ramp(b []byte, end float64) {
	delta := (end - n.gain) / float64(len(b)/(n.channels*n.width))
	for len(b) > 0 {
		n.gain += delta
		for ch := 0; ch < n.channels; ch++ {
			scaled := math.Round(sample(b, n.width) * n.gain)
			x := int32(max(-n.scale, min(n.scale-1, scaled)))
			switch n.width {
			case 2:
				binary.LittleEndian.PutUint16(b, uint16(x))
			case 3:
				b[0], b[1], b[2] = byte(x), byte(x>>8), byte(x>>16)
			case 4:
				binary.LittleEndian.PutUint32(b, uint32(x))
			}
			b = b[n.width:]
		}
	}
	n.gain = end
}

// process returns PCM valid until the next call. On the first play, decode a
// full loudness window before sending the first sample. Never amplify silence
// or guess the track's dynamic range from a quiet introduction.
func (n *normalizer) process(pcm []byte, target int32, final bool) []byte {
	if target == 0 {
		n.complete = false
		if len(n.buffer) == n.consumed && n.gain == 1 {
			return pcm
		}
	} else if m := n.meter; m != nil {
		before := m.total.count
		m.measure(pcm, n.width, n.channels, n.scale)
		if before != m.total.count {
			n.level = m.integrated()
		}
	}
	left := copy(n.buffer, n.buffer[n.consumed:])
	n.buffer = append(n.buffer[:left], pcm...)
	n.consumed = 0
	if !final && target != 0 && n.meter != nil && n.meter.hops < 4 {
		return nil
	}
	desired := 1.0
	if target != 0 && !math.IsInf(n.level, -1) {
		// Cap the boost at 12 dB. Allow it gradually over the first two
		// seconds of audible material while the first estimate settles.
		boost := 12.0
		if n.meter != nil {
			boost = min(boost, 0.6*float64(n.meter.total.count-1))
		}
		desired = math.Pow(10, min(boost, float64(target)-n.level)/20)
	}
	// A linked 5 ms lookahead limiter anticipates peaks in either channel.
	// Only the common gain changes, keeping the stereo image intact.
	frameBytes := n.channels * n.width
	step := n.rate / 200 * frameBytes
	ceiling := n.scale * 0.8912509381337456 // -1 dBFS sample peak
	if target == 0 {
		ceiling = n.scale
	}
	b := n.buffer
	current := peak(b[:min(step, len(b))], n.width)
	for len(b) >= 2*step || (final || target == 0) && len(b) > 0 {
		block := b[:min(step, len(b))]
		b = b[len(block):]
		next := peak(b[:min(step, len(b))], n.width)
		if n.gain == 0 {
			n.gain = desired
		}
		// Smooth changes of the integrated estimate and release the limiter
		// gradually. A mode change back to off reaches exact unity quickly.
		tau := 0.35
		if target == 0 {
			tau = 0.015
		} else if desired < n.gain {
			tau = 0.08
		}
		seconds := float64(len(block)/frameBytes) / float64(n.rate)
		end := desired + (n.gain-desired)*math.Exp(-seconds/tau)
		if math.Abs(end-desired) < 1e-5 {
			end = desired
		}
		n.gain = min(n.gain, ceiling/current)
		n.ramp(block, min(end, ceiling/max(current, next)))
		current = next
	}
	n.consumed = len(n.buffer) - len(b)
	return n.buffer[:n.consumed]
}
