package automix

import (
	"bytes"
	"encoding/gob"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"syscall"
	"testing"
)

// GetProcessTimes reports kernel and user time in 100 ns units.
func processCPU(b *testing.B) uint64 {
	h, err := syscall.GetCurrentProcess()
	if err != nil {
		b.Fatal(err)
	}
	var start, end, k, u syscall.Filetime
	if err = syscall.GetProcessTimes(h, &start, &end, &k, &u); err != nil {
		b.Fatal(err)
	}
	return ((uint64(k.HighDateTime) << 32) + uint64(k.LowDateTime) +
		(uint64(u.HighDateTime) << 32) + uint64(u.LowDateTime)) * 100
}

func BenchmarkTransitionAnalysis(b *testing.B) {
	const rate = 44100
	stereo := func(bpm int) []float32 {
		x := rhythm(rate, bpm, 24)
		y := make([]float32, 2*len(x))
		for i, s := range x {
			y[2*i], y[2*i+1] = s, s
		}
		return y
	}
	x, y := stereo(120), stereo(124)
	left, right := Analyze(x, rate, 2), Analyze(y, rate, 2)
	plan := func(a, c Analysis) Plan { return PlanTransition(a, c, rate, 0, 50000, 50000) }
	expected := plan(left, right)
	for _, kind := range []string{"cold", "repeat"} {
		b.Run(kind, func(b *testing.B) {
			profile := b.TempDir()
			run := func(key string) (Analysis, Analysis) {
				return AnalyzeWindow(profile, key+"1", "alac", "tail", x, rate, 2), AnalyzeWindow(profile, key+"2", "alac", "head", y, rate, 2)
			}
			run("1")
			a, c := run("1")
			if !reflect.DeepEqual(a, left) || !reflect.DeepEqual(c, right) {
				b.Fatal("changed grid or energy")
			}
			b.ResetTimer()
			cpu := processCPU(b)
			for i := 0; i < b.N; i++ {
				key := "1"
				if kind == "cold" {
					key = fmt.Sprint(i + 2)
				}
				a, c = run(key)
				if plan(a, c) != expected {
					b.Fatal("changed transition")
				}
			}
			b.StopTimer()
			b.ReportMetric(float64(processCPU(b)-cpu)/float64(b.N)/1e6, "cpu-ms/op")
		})
	}
}

var referenceCache Cache

func AnalyzeWindow(profile, id, q, side string, pcm []float32, rate, channels int) Analysis {
	return referenceCache.Analyze(profile+id, q, side, pcm, rate, channels, false)
}

// Temporary, test-only upper bound for a disk cache. No keys, PCM or words.
func BenchmarkFeatureStorage(b *testing.B) {
	const rate = 44100
	x := rhythm(rate, 120, 24)
	dir := b.TempDir()
	file := filepath.Join(dir, "features.bin")
	encode := func() {
		a := Analyze(x, rate, 1)
		a.Profile = Describe(x, rate, 1)
		var buf bytes.Buffer
		if err := gob.NewEncoder(&buf).Encode(a); err != nil {
			b.Fatal(err)
		}
		if err := os.WriteFile(file, buf.Bytes(), 0600); err != nil {
			b.Fatal(err)
		}
	}
	encode()
	for _, mode := range []string{"cold", "repeat", "disk-cold", "disk-repeat"} {
		b.Run(mode, func(b *testing.B) {
			var cache Cache
			cache.Analyze("test", "q", "a", x, rate, 1, true)
			b.ResetTimer()
			for i := 0; i < b.N; i++ {
				switch mode {
				case "cold":
					cache.Clear()
					fallthrough
				case "repeat":
					cache.Analyze("test", "q", "a", x, rate, 1, true)
				case "disk-cold":
					encode()
				case "disk-repeat":
					data, err := os.ReadFile(file)
					if err != nil {
						b.Fatal(err)
					}
					var a Analysis
					if err := gob.NewDecoder(bytes.NewReader(data)).Decode(&a); err != nil {
						b.Fatal(err)
					}
				}
			}
		})
	}
}
