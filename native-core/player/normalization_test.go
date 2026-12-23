package player

import (
	"bytes"
	"math"
	"os"
	"path/filepath"
	"testing"

	"github.com/InkCitrus/apple-music-native-core/codec"
)

func TestNormalizationSurvivesTransportAndKeepsMute(t *testing.T) {
	p := New(Config{})
	defer p.Close()
	if err := p.Volume(0); err != nil {
		t.Fatal(err)
	}
	if p.targetLUFS.Load() != 0 {
		t.Fatal("enabled by default")
	}
	for _, tt := range []struct {
		mode   string
		target int32
	}{{"quiet", -19}, {"normal", -14}, {"loud", -11}, {"off", 0}} {
		if err := p.Normalization(tt.mode); err != nil {
			t.Fatal(err)
		}
		if err := p.Normalization("invalid"); err == nil {
			t.Fatal("invalid setting accepted")
		}
		p.Stop()
		if p.targetLUFS.Load() != tt.target || p.State().Volume != 0 {
			t.Fatalf("mode %q target=%d volume=%f", tt.mode, p.targetLUFS.Load(), p.State().Volume)
		}
	}
}

func tone(f codec.Format, seconds int, frequency, amplitude float64) []byte {
	width := int(f.Bits / 8)
	scale := math.Ldexp(1, int(f.Bits)-1)
	var pcm bytes.Buffer
	for i := 0; i < seconds*int(f.SampleRate); i++ {
		x := int32(math.Round(amplitude * scale * math.Sin(2*math.Pi*frequency*float64(i)/float64(f.SampleRate))))
		for ch := 0; ch < int(f.Channels); ch++ {
			for j := 0; j < width; j++ {
				pcm.WriteByte(byte(x >> (8 * j)))
			}
		}
	}
	return pcm.Bytes()
}

func meterReading(f codec.Format, pcm []byte) float64 {
	m := newLoudnessMeter(int(f.SampleRate))
	m.measure(pcm, int(f.Bits/8), int(f.Channels), math.Ldexp(1, int(f.Bits)-1))
	return m.integrated()
}

func checkLevel(t *testing.T, got, want float64) {
	t.Helper()
	if math.IsNaN(got) || math.Abs(got-want) > 0.12 {
		t.Fatalf("got %.3f LUFS, want %.1f", got, want)
	}
}

func TestKWeightingAndGates(t *testing.T) {
	// FFmpeg ebur128 reference for a 3 s, -20 dBFS sine on both channels.
	for _, tt := range []struct {
		rate     uint32
		bits     uint8
		hz, want float64
	}{
		{44100, 16, 100, -21.8},
		{48000, 24, 1000, -20.0},
		{96000, 32, 10000, -16.7},
	} {
		f := codec.Format{SampleRate: tt.rate, Bits: tt.bits, Channels: 2}
		checkLevel(t, meterReading(f, tone(f, 3, tt.hz, 0.1)), tt.want)
	}
	f := codec.Format{SampleRate: 48000, Bits: 24, Channels: 1}
	if !math.IsInf(meterReading(f, tone(f, 1, 1000, 0.0001)), -1) {
		t.Fatal("material below the absolute gate was included")
	}
	quiet := tone(f, 4, 1000, 0.001)
	main := tone(f, 8, 1000, 0.1)
	checkLevel(t, meterReading(f, append(quiet, main...)), -23.1)
}

func normalizePackets(t *testing.T, n *normalizer, pcm []byte, target int32) []byte {
	t.Helper()
	var out bytes.Buffer
	// Deliberately break across loudness windows and limiter boundaries.
	for rest := pcm; len(rest) > 0; {
		count := min(len(rest), 1021*n.width*n.channels)
		out.Write(n.process(rest[:count], target, false))
		rest = rest[count:]
	}
	out.Write(n.process(nil, target, true))
	if out.Len() != len(pcm) {
		t.Fatalf("got %d bytes, fed %d", out.Len(), len(pcm))
	}
	return out.Bytes()
}

func TestNormalizeFirstPlayAndReplay(t *testing.T) {
	for _, bits := range []uint8{16, 24, 32} {
		f := codec.Format{SampleRate: 44100, Bits: bits, Channels: 2}
		for _, amplitude := range []float64{0.1, 0.8} {
			pcm := tone(f, 4, 1000, amplitude)
			var cache loudnessCache
			n := cache.start("", "123", "lossless", f, true)
			out := normalizePackets(t, n, pcm, -14)
			checkLevel(t, meterReading(f, out[len(out)*3/4:]), -14)
			cache.remember("", n)
			for _, target := range []int32{-19, -14, -11} {
				n = cache.start("", "123", "lossless", f, false)
				if n.meter != nil {
					t.Fatal("seek did not reuse integrated track loudness")
				}
				out = normalizePackets(t, n, pcm, target)
				checkLevel(t, meterReading(f, out), float64(target))
			}
		}
	}
}

func TestLimiterIsLinkedAndCatchesTransient(t *testing.T) {
	f := codec.Format{SampleRate: 48000, Bits: 16, Channels: 2}
	var cache loudnessCache
	n := cache.start("", "123", "lossless", f, true)
	pcm := tone(f, 4, 1000, 0.05)
	at := 3 * 48000 * 4
	copy(pcm[at:], []byte{0, 128, 0, 64}) // -1 left, +0.5 right
	out := normalizePackets(t, n, pcm, -11)
	if high := peak(out, 2) / 32768; high > 0.8913 || high < 0.89 {
		t.Fatalf("peak %f", high)
	}
	if l, r := sample(out[at:], 2), sample(out[at+2:], 2); l >= 0 || math.Abs(l+2*r) > 1 {
		t.Fatalf("stereo image changed: %f, %f", l, r)
	}
}

func TestSilenceShortTrackAndSwitchOff(t *testing.T) {
	f := codec.Format{SampleRate: 48000, Bits: 16, Channels: 2}
	var cache loudnessCache
	for _, pcm := range [][]byte{make([]byte, 192000), tone(f, 1, 1000, 0.4)[:800]} {
		n := cache.start("", "12", "aac", f, true)
		if !bytes.Equal(normalizePackets(t, n, pcm, -14), pcm) {
			t.Fatal("silence or short input modified")
		}
		cache.remember("", n)
	}
	if len(cache.tracks) != 0 {
		t.Fatal("unmeasurable input cached")
	}
	n := cache.start("", "12", "aac", f, true)
	pcm := tone(f, 1, 1000, 0.8)
	start := len(n.process(pcm, -19, false))
	end := n.process(pcm, 0, false)
	if start+len(end) != 2*len(pcm) || !bytes.Equal(end[len(end)-96000:], pcm[96000:]) {
		t.Fatal("disabling normalization lost frames or failed to restore unity")
	}
	cache.remember("", n)
	if len(cache.tracks) != 0 {
		t.Fatal("partially normalized playback populated the cache")
	}
}

func TestLoudnessCacheOnlyAcceptsCompleteTracks(t *testing.T) {
	profile := t.TempDir()
	path := filepath.Join(profile, loudnessFile)
	if err := os.WriteFile(path, []byte("bad json"), 0600); err != nil {
		t.Fatal(err)
	}
	f := codec.Format{SampleRate: 44100, Bits: 16, Channels: 1}
	var cache loudnessCache
	for _, complete := range []bool{false, true} {
		n := cache.start(profile, "123", "aac", f, complete)
		normalizePackets(t, n, tone(f, 1, 1000, 0.1), -14)
		cache.remember(profile, n)
		var reopened loudnessCache
		cached := reopened.start(profile, "123", "aac", f, false)
		if (cached.meter == nil) != complete {
			t.Fatalf("complete=%v, cached level %f", complete, cached.level)
		}
		if reopened.start(profile, "123", "lossless", f, false).meter == nil ||
			reopened.start(profile, "456", "aac", f, false).meter == nil {
			t.Fatal("reused a different rendition")
		}
	}
}
