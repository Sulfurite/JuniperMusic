package player

import (
	"bytes"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"math"
	"testing"
)

func TestNightStereoSlewBassAndBypass(t *testing.T) {
	var n nightCompressor
	var prev, variation, slew float64
	minGain, maxGain := 2.0, 0.0
	for i := 0; i < 144000; i++ {
		sample := .8 * math.Sin(float64(i)*2*math.Pi*45/48000)
		frame := []float64{sample, sample * .375}
		n.process(frame, 2, 48000, i < 132000)
		if math.Abs(frame[0]*.375-frame[1]) > 1e-10 {
			t.Fatal("unlinked")
		}
		if math.Abs(sample) > .001 {
			g := frame[0] / sample
			if prev != 0 {
				slew = max(slew, math.Abs(g-prev))
			}
			prev = g
			if i >= 96000 && i < 132000 {
				minGain = min(minGain, g)
				maxGain = max(maxGain, g)
			}
		}
	}
	variation = maxGain - minGain
	t.Logf("45 Hz gain ripple %.6f, worst slew %.6f", variation, slew)
	if variation > .012 || slew > .003 || maxGain > .8 || n.mix != 0 {
		t.Fatal(variation, slew, maxGain, n.mix)
	}
	pcm := bytes.Repeat([]byte{0x12, 0x33, 0x04, 0x29}, 8192)
	copyPCM := bytes.Clone(pcm)
	f := codec.Format{SampleRate: 48000, Bits: 16, Channels: 2}
	a := newAudioPipeline(f, "", "", "", true, false)
	if data := a.process(nil, pcm, 0, &EQConfig{}, false); !bytes.Equal(data, copyPCM) {
		t.Fatal("bypass")
	}
	if data := a.process(nil, pcm, 0, &EQConfig{Night: true}, true); bytes.Equal(data, copyPCM) || len(data) != len(pcm) {
		t.Fatal("night")
	}
	d := newAudioPipeline(f, "", "", "", true, true)
	if !bytes.Equal(d.process(nil, pcm, 0, &EQConfig{Night: true}, true), copyPCM) {
		t.Fatal("deck applied compression twice")
	}
}
