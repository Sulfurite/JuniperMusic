package player

import (
	"context"
	"fmt"
	"math"
	"runtime"
	"sync"
	"testing"
	"time"

	"github.com/InkCitrus/apple-music-native-core/codec"
)

func TestResumeWaitsForFirstPCM(t *testing.T) {
	ctx := context.Background()
	r := &blockedResolver{started: make(chan struct{})}
	p := New(Config{Resolver: r})
	defer p.Close()
	if err := p.Play(ctx, "1", 0, "hires"); err != nil {
		t.Fatal(err)
	}
	<-r.started
	for _, paused := range []bool{false, true, false} {
		if err := p.Pause(paused); err != nil {
			t.Fatal(err)
		}
		want := "buffering"
		if paused {
			want = "paused"
		}
		if got := p.State().Status; got != want {
			t.Fatalf("before first PCM got %s, want %s", got, want)
		}
	}
}

// Stop has already cancelled this job, but the output thread is still closing.
// No ordering of overlapping Stop and Seek can leave an active song afterwards.
func TestSeekDuringStopCannotRestartPlayback(t *testing.T) {
	p := New(Config{Resolver: &blockedResolver{started: make(chan struct{})}})
	defer p.Close()
	for i := 0; i < 32; i++ {
		ctx, cancel := context.WithCancel(context.Background())
		j := &job{ctx: ctx, cancel: cancel, done: make(chan struct{})}
		p.mu.Lock()
		p.job = j
		p.state = State{Status: "paused", TrackID: "1"}
		p.mu.Unlock()
		stopped := make(chan struct{})
		go func() { p.Stop(); close(stopped) }()
		<-ctx.Done()
		start := make(chan struct{})
		go func() {
			<-start
			// Vary the schedule while the old job is draining.
			for k := 0; k < i; k++ {
				runtime.Gosched()
			}
			close(j.done)
		}()
		close(start)
		if err := p.Seek(context.Background(), 42, "hires"); err != nil {
			t.Fatal(err)
		}
		<-stopped
		if s := p.State(); s.Status != "idle" || s.TrackID != "" {
			t.Fatalf("round %d: stop lost: %+v", i, s)
		}
	}
}

func TestTransportMixedCommands(t *testing.T) {
	ctx := context.Background()
	p := New(Config{Resolver: &blockedResolver{started: make(chan struct{})}})
	defer p.Close()
	before := runtime.NumGoroutine()
	start := time.Now()
	for round := 0; round < 250; round++ {
		ready := make(chan struct{})
		var wg sync.WaitGroup
		for worker := 0; worker < 4; worker++ {
			wg.Go(func() {
				<-ready
				for k := 0; k < 10; k++ {
					var err error
					switch (k + round + worker) % 7 {
					case 0:
						err = p.Play(ctx, fmt.Sprint(worker+1), 0, "hires")
					case 1:
						err = p.Seek(ctx, int64(100*k), "hires")
					case 2:
						err = p.Pause(k%2 == 0)
					case 3:
						err = p.Volume(float64(k * 10))
					case 4:
						err = p.SetCrossfade(CrossfadeConfig{Mode: CrossfadeModeManual, Seconds: 2 + round%11})
					case 5:
						p.Stop()
					case 6:
						_ = p.State()
					}
					if err != nil {
						t.Errorf("round=%d worker=%d: %v", round, worker, err)
						return
					}
				}
			})
		}
		close(ready)
		wg.Wait()
		p.Stop()
		if s := p.State(); s.Status != "idle" || s.TrackID != "" || s.Position != 0 || s.Volume < 0 || s.Volume > 100 {
			t.Fatal(s)
		}
		if err := p.Play(ctx, "77", 0, "hires"); err != nil {
			t.Fatal(err)
		}
		if s := p.State(); s.TrackID != "77" || s.Status != "buffering" {
			t.Fatal(s)
		}
		p.Stop()
	}
	t.Logf("commands=10000 barriers=250 goroutines=%d/%d elapsed=%v", before, runtime.NumGoroutine(), time.Since(start))
}

func TestPcmDurationAndPeaksAcrossRates(t *testing.T) {
	for _, rate := range []uint32{44100, 48000, 96000} {
		for _, bits := range []uint8{16, 24} {
			f := codec.Format{Codec: "alac", SampleRate: rate, Channels: 2, Bits: bits}
			raw := tone(f, 1, 440, 0.65)
			pipe := newAudioPipeline(f, "", "1", "lossless", true, true)
			out := runPipelinePackets(t, pipe, nil, raw, 0, &EQConfig{Enabled: true, PreampDB: 6, version: 1})
			high := float64(peak(out, int(bits/8))) / math.Ldexp(1, int(bits)-1)
			if len(out) != len(raw) || !(high >= 0.88 && high <= 0.893) {
				t.Fatalf("%v: bytes %d/%d peak %f", f, len(out), len(raw), high)
			}
			t.Logf("%d Hz %d bit frames=%d peak=%.6f", rate, bits, len(out)/(int(bits)/4), high)
		}
	}
}
