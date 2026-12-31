package player

import (
	"github.com/InkCitrus/apple-music-native-core/codec"
	"math"
)

func compatible(x, y codec.Format) bool {
	return x.SampleRate == y.SampleRate && x.Bits == y.Bits && x.Channels == y.Channels
}

// Streaming windowed-sinc converter for shared output. Keep the fractional
// phase and both filter wings between packets. Same-format paths bypass it.
type converter struct {
	src, dst codec.Format
	phase    int64
	buf      []byte
	weights  [256][32]float64
}

func newConverter(src, dst codec.Format) *converter {
	c := &converter{src: src, dst: dst}
	cutoff := min(1., float64(dst.SampleRate)/float64(src.SampleRate))
	for k := range c.weights {
		sum := 0.
		for i := range c.weights[k] {
			t := float64(i-15) - float64(k)/256
			w := cutoff
			if t != 0 {
				w = math.Sin(math.Pi*t*cutoff) / (math.Pi * t)
			}
			w *= .5 + .5*math.Cos(math.Pi*t/16)
			c.weights[k][i] = w
			sum += w
		}
		for i := range c.weights[k] {
			c.weights[k][i] /= sum
		}
	}
	return c
}

func (c *converter) convert(in []byte, final bool) []byte {
	c.buf = append(c.buf, in...)
	fs, fd := frameSize(c.src), frameSize(c.dst)
	n := len(c.buf) / fs
	rate := int64(c.dst.SampleRate)
	limit := n
	if !final {
		limit -= 16
	}
	count := (int64(limit)*rate - c.phase + int64(c.src.SampleRate) - 1) / int64(c.src.SampleRate)
	if count <= 0 {
		return nil
	}
	out := make([]byte, int(count)*fd)
	sw, dw := int(c.src.Bits/8), int(c.dst.Bits/8)
	scale := math.Ldexp(1, int(c.dst.Bits)-1)
	factor := math.Ldexp(1, int(c.dst.Bits)-int(c.src.Bits))
	for k := 0; k < len(out); k += fd {
		pos := int(c.phase / rate)
		coeff := &c.weights[c.phase%rate*256/rate]
		var frame [2]float64
		for i, w := range coeff {
			b := c.buf[max(0, min(n-1, pos+i-15))*fs:]
			frame[0] += w * sample(b, sw)
			if c.src.Channels == 2 {
				frame[1] += w * sample(b[sw:], sw)
			}
		}
		if c.src.Channels == 1 {
			frame[1] = frame[0]
		}
		if c.dst.Channels == 1 {
			frame[0] = (frame[0] + frame[1]) * .5
		}
		for ch := 0; ch < int(c.dst.Channels); ch++ {
			writeSample(out[k+ch*dw:], dw, int32(max(-scale, min(scale-1, math.Round(frame[ch]*factor)))))
		}
		c.phase += int64(c.src.SampleRate)
	}
	drop := max(0, min(n, int(c.phase/rate)-15))
	c.buf = c.buf[:copy(c.buf, c.buf[drop*fs:])]
	c.phase -= int64(drop) * rate
	return out
}
