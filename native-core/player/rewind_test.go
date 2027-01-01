package player

import (
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
	"slices"
	"sync"
	"testing"
	"time"
)

type rewindProbe struct {
	memoryOutput
	release chan struct{}
	gate    chan struct{}
	once    sync.Once
	writes  int
	stopAt  int
	first   int
}

func (s *rewindProbe) Abort() { s.once.Do(func() { close(s.release) }) }
func (s *rewindProbe) Write(data []byte) error {
	s.writes++
	if s.writes == 1 {
		s.first = int(sample(data, 2))
	}
	if s.writes == s.stopAt {
		close(s.gate)
		<-s.release
	}
	return s.memoryOutput.Write(data)
}

var seekClock = func() time.Duration { return time.Duration(time.Now().UnixNano()) }

func seekProbe(t testing.TB, fast bool) (time.Duration, int) {
	probes := make(chan *rewindProbe, 2)
	open := 0
	p := New(Config{Native: native.Config{Profile: t.TempDir()}, OpenOutput: func(codec.Format, float32) (Output, error) {
		open++
		s := &rewindProbe{release: make(chan struct{}), gate: make(chan struct{}), stopAt: 1}
		if open == 1 {
			s.stopAt = 5
		}
		probes <- s
		return s, nil
	}})
	defer p.Close()
	f := codec.Format{Codec: "alac", SampleRate: 8000, Bits: 16, Channels: 2}
	pcm := make([]byte, 8000*12*4)
	for i := 0; i < len(pcm)/4; i++ {
		writeSample(pcm[4*i:], 2, int32(i%30000))
	}
	_, err := p.offlineStore().Save(t.Context(), "99", "lossless", 12000, func(format func(codec.Format) error, send func([]byte) error) error {
		if e := format(f); e != nil {
			return e
		}
		return send(pcm)
	})
	if err != nil {
		t.Fatal(err)
	}
	if err = p.Play(t.Context(), "99", 0, "lossless"); err != nil {
		t.Fatal(err)
	}
	wait := func() *rewindProbe {
		timeout := time.After(5 * time.Second)
		select {
		case s := <-probes:
			select {
			case <-s.gate:
				return s
			case <-timeout:
			}
		case <-timeout:
		}
		t.Fatal("output stalled")
		return nil
	}
	wait()
	p.mu.Lock()
	d := p.job.recent.deck
	if !fast {
		p.job.recent = recentPCM{}
	}
	p.mu.Unlock()
	start := seekClock()
	if err = p.Seek(t.Context(), 1000, "lossless"); err != nil {
		t.Fatal(err)
	}
	s := wait()
	elapsed := seekClock() - start
	p.mu.Lock()
	w := p.job.recent
	p.mu.Unlock()
	if s.first != 8000 || (w.deck == d) != fast {
		t.Fatalf("first %d reused %v", s.first, w.deck == d)
	}
	return elapsed, len(w.data)
}
func TestRewindProbe(t *testing.T) { seekProbe(t, true); seekProbe(t, false) }
func BenchmarkWindowSeek(b *testing.B) {
	for _, fast := range []bool{false, true} {
		b.Run(map[bool]string{true: "reuse", false: "reopen"}[fast], func(b *testing.B) {
			var times []int64
			for i := 0; i < b.N; i++ {
				d, n := seekProbe(b, fast)
				times = append(times, d.Microseconds())
				b.ReportMetric(float64(n), "history-B")
			}
			slices.Sort(times)
			b.ReportMetric(float64(times[len(times)/2]), "us-p50")
			b.ReportMetric(float64(times[(len(times)-1)*95/100]), "us-p95")
		})
	}
}
