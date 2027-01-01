package player

import "math"

// A single detector and gain for all channels, after the final EQ and
// before its lookahead limiter. Power smoothing suppresses LF modulation.
type nightCompressor struct {
	power, mix, gainDB float64
}

func (n *nightCompressor) process(interleaved []float64, channels int, rate uint32, on bool) {
	if !on && n.mix == 0 || channels < 1 || rate == 0 {
		return
	}
	hz := float64(rate)
	sense := 1 - math.Exp(-1/(.045*hz))
	attack := 1 - math.Exp(-1/(.024*hz))
	release := 1 - math.Exp(-1/(.45*hz))
	fade := 1 / (.08 * hz)
	for i := 0; i+channels <= len(interleaved); i += channels {
		frame := interleaved[i : i+channels]
		var power float64
		for _, x := range frame {
			power = max(power, x*x)
		}
		n.power += sense * (power - n.power)
		// 2:1 soft knee, threshold -20 dBFS, 4 dB makeup.
		over := 10*math.Log10(max(n.power, 1e-12)) + 20
		reduction := 0.0
		if over >= 4 {
			reduction = .5 * over
		} else if over > -4 {
			reduction = (over + 4) * (over + 4) / 32
		}
		target := 4 - reduction
		coeff := release
		if target < n.gainDB {
			coeff = attack
		}
		n.gainDB += coeff * (target - n.gainDB)
		if on {
			n.mix = min(1, n.mix+fade)
		} else {
			n.mix = max(0, n.mix-fade)
		}
		gain := math.Exp(n.mix * n.gainDB * (math.Ln10 / 20))
		for j := range frame {
			frame[j] *= gain
		}
		if n.mix == 0 {
			*n = nightCompressor{}
			return
		}
	}
}
