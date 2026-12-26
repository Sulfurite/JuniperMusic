package player

import (
	"context"
	"errors"
	"fmt"
	"github.com/InkCitrus/apple-music-native-core/catalog"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"strings"
	"sync"
	"testing"
	"time"
)

type blockedResolver struct {
	started chan struct{}
	once    sync.Once
}

type delayedOutput struct {
	Output
	closing chan struct{}
	release chan struct{}
}

func (o *delayedOutput) Abort() {}
func (o *delayedOutput) Close() float64 {
	close(o.closing)
	<-o.release
	return 0
}

func TestDeviceSwitchDoesNotLockState(t *testing.T) {
	opening, releaseOpen := make(chan struct{}), make(chan struct{})
	out := &delayedOutput{closing: make(chan struct{}), release: make(chan struct{})}
	p := New(Config{OpenOutput: func(codec.Format, float32) (Output, error) {
		close(opening)
		<-releaseOpen
		return out, nil
	}})
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	j := &job{ctx: ctx, cancel: cancel, done: make(chan struct{})}
	p.job = j
	go func() {
		defer close(j.done)
		p.finishJob(j, p.openOutput(j, codec.Format{}))
	}()
	<-opening
	stopped := make(chan struct{})
	go func() { p.Stop(); close(stopped) }()
	select {
	case <-ctx.Done():
	case <-time.After(time.Second):
		t.Error("device open blocked cancellation")
		cancel()
	}
	close(releaseOpen)
	<-out.closing
	read := make(chan struct{})
	go func() { p.State(); close(read) }()
	select {
	case <-read:
	case <-time.After(time.Second):
		t.Error("device close blocked state")
	}
	close(out.release)
	<-stopped
	if j.sink != nil || p.State().Status != "idle" {
		t.Fatal("stale device")
	}
}

func TestRapidSelectionKeepsLatest(t *testing.T) {
	p := New(Config{Resolver: &blockedResolver{started: make(chan struct{})}})
	defer p.Close()
	for i := 1; i <= 250; i++ {
		if err := p.Play(context.Background(), fmt.Sprint(i), 0, "hires"); err != nil {
			t.Fatal(err)
		}
	}
	if s := p.State(); s.TrackID != "250" || s.Status != "buffering" {
		t.Fatal(s)
	}
}

func (r *blockedResolver) Resolve(ctx context.Context, id, q string) (catalog.Plan, error) {
	r.once.Do(func() { close(r.started) })
	<-ctx.Done()
	return catalog.Plan{}, ctx.Err()
}
func TestSwitchCancelAndPauseDuringBuffering(t *testing.T) {
	r := &blockedResolver{started: make(chan struct{})}
	p := New(Config{Resolver: r})
	defer p.Close()
	ctx := context.Background()
	if e := p.Play(ctx, "123", 0, "hires"); e != nil {
		t.Fatal(e)
	}
	<-r.started
	if e := p.Pause(true); e != nil {
		t.Fatal(e)
	}
	if s := p.State(); s.Status != "paused" {
		t.Fatal(s)
	}
	if e := p.Volume(0); e != nil {
		t.Fatal(e)
	}
	if e := p.Seek(ctx, 90000, "hires"); e != nil {
		t.Fatal(e)
	}
	if s := p.State(); s.Position != 90000 || s.Status != "paused" || s.Volume != 0 {
		t.Fatal(s)
	}
	done := make(chan struct{})
	go func() { p.Stop(); close(done) }()
	select {
	case <-done:
	case <-time.After(time.Second):
		t.Fatal("stop blocked")
	}
	if p.State().Status != "idle" {
		t.Fatal(p.State())
	}
	p.Release()
	if e := p.Play(ctx, "456", 0, "lossless"); e != nil {
		t.Fatal("release prevents reuse", e)
	}
	p.Close()
	if e := p.Play(ctx, "789", 0, "hires"); e == nil {
		t.Fatal("closed player accepted work")
	}
}
func TestRejectNonfiniteVolume(t *testing.T) {
	p := New(Config{})
	defer p.Close()
	for _, v := range []float64{-1, 101} {
		if p.Volume(v) == nil {
			t.Fatal("invalid volume accepted")
		}
	}
}

type countingResolver struct {
	mu    sync.Mutex
	calls int
}

func (r *countingResolver) Resolve(ctx context.Context, id, q string) (catalog.Plan, error) {
	r.mu.Lock()
	r.calls++
	r.mu.Unlock()
	return catalog.Plan{TrackID: id, DurationMs: 180000, MediaURL: "https://example.invalid/" + id}, nil
}

// Seeking and replaying a track reuse its resolved plan instead of four catalog round trips;
// a failed plan is forgotten, and plans of other tracks or qualities are not mixed up.
func TestResolvedPlansAreReused(t *testing.T) {
	r := &countingResolver{}
	p := New(Config{Resolver: r})
	ctx := context.Background()
	for i := 0; i < 3; i++ {
		if _, err := p.resolve(ctx, r, "123", "hires"); err != nil {
			t.Fatal(err)
		}
	}
	if r.calls != 1 {
		t.Fatalf("resolved %d times", r.calls)
	}
	p.resolve(ctx, r, "123", "lossless")
	p.resolve(ctx, r, "456", "hires")
	if r.calls != 3 {
		t.Fatalf("other quality or track reused a plan: %d calls", r.calls)
	}
	p.forgetPlan(r, "123", "hires")
	p.resolve(ctx, r, "123", "hires")
	if r.calls != 4 {
		t.Fatalf("a forgotten plan was reused: %d calls", r.calls)
	}
	for i := 0; i < maxPlans*2; i++ {
		p.resolve(ctx, r, fmt.Sprint(1000+i), "hires")
	}
	if len(p.plans) > maxPlans {
		t.Fatalf("%d plans kept", len(p.plans))
	}
}

func TestAheadLastsTheRestOfTheTrack(t *testing.T) {
	if got := aheadFor(0); got != minAhead {
		t.Fatal(got)
	}
	if got := aheadFor(3 * time.Minute); got != 3*time.Minute+30*time.Second {
		t.Fatal(got)
	}
	if got := aheadFor(time.Hour); got != maxAhead {
		t.Fatal(got)
	}
}

type fakeKeys struct{ closed, aborted bool }

func (k *fakeKeys) Close()                       { k.closed = true }
func (k *fakeKeys) Abort()                       { k.aborted = true }
func (k *fakeKeys) OpenKey(string, string) error { return nil }
func (k *fakeKeys) Decrypt([]byte) error         { return nil }

// An error the helper had no part in (the output, the catalog) keeps it running, so the next
// track starts without its 10-40 s startup; a decoding failure still restarts it.
func TestHelperOutlivesErrorsItDidNotCause(t *testing.T) {
	for _, suspect := range []bool{false, true} {
		keys := &fakeKeys{}
		p := New(Config{Resolver: &countingResolver{}})
		p.keys = keys
		ctx, cancel := context.WithCancel(context.Background())
		j := &job{ctx: ctx, cancel: cancel, done: make(chan struct{}), keysSuspect: suspect}
		p.job = j
		p.finishJob(j, errors.New("audio output unavailable"))
		cancel()
		if keys.closed != suspect || (p.keys == nil) != suspect {
			t.Fatalf("suspect=%v: closed=%v", suspect, keys.closed)
		}
		if s := p.State(); s.Status != "error" {
			t.Fatal(s)
		}
		// The next track may be prepared after an error.
		if err := p.Prepare(context.Background(), "", "hires"); err != nil {
			t.Fatal(err)
		}
	}
}

func TestSanitizeErrorStripsSecretsAndQueries(t *testing.T) {
	raw := errors.New("GET https://user:pass@audio.itunes.apple.com/hls/track.m3u8?token=secret123&sig=abc#frag failed: Bearer eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signature\nMusic-User-Token: Ag8kL2pQ9xZr7Tm3Wn5Yb1Hc6Fd4Js0Gv8Ke2Lp7Qa9Rt3Uy5Io1Pe6Sa4Dz8Xc2Vb")
	got := sanitizeError(raw)
	for _, forbidden := range []string{"user:pass", "secret123", "sig=abc", "#frag", "eyJhbGci", "Ag8kL2pQ9xZr", "\n"} {
		if strings.Contains(got, forbidden) {
			t.Fatalf("sanitized error leaked %q: %s", forbidden, got)
		}
	}
	if !strings.Contains(got, "https://audio.itunes.apple.com/hls/track.m3u8") {
		t.Fatalf("sanitized error dropped safe URL path: %s", got)
	}
	plain := sanitizeError(errors.New("media range status 503"))
	if plain != "media range status 503" {
		t.Fatalf("plain message altered: %q", plain)
	}
}

func TestClassifyCoversPlaybackFailureReasons(t *testing.T) {
	cases := []struct {
		err  error
		want string
	}{
		{errors.New("signIn"), "signIn"},
		{errors.New("sessionRefresh"), "sessionRefresh"},
		{errors.New("media network unavailable"), "network"},
		{errors.New("media read failed"), "network"},
		{context.DeadlineExceeded, "network"},
		{errors.New("media range status 429"), "rateLimited"},
		{errors.New("media range status 503"), "serverUnavailable"},
		{errors.New("catalog unavailable"), "serverUnavailable"},
		{errors.New("requested ALAC quality unavailable"), "unsupported"},
		{errors.New("256 kbps AAC unavailable for this track"), "unsupported"},
		{errors.New("audio output unavailable"), "audioOutput"},
		{errors.New("native PCM device unavailable"), "audioOutput"},
		{errors.New("PCM output failed (-1)"), "audioOutput"},
		{errors.New("native sample decryption failed: code 4"), "drm"},
		{errors.New("native FairPlay key unavailable"), "drm"},
		{errors.New("ALAC decode failed: -2"), "decode"},
		{errors.New("empty media playlist"), "decode"},
		{errors.New("something unexpected"), "unavailable"},
	}
	for _, tc := range cases {
		if got := classify(tc.err); got != tc.want {
			t.Fatalf("classify(%q) = %q, want %q", tc.err, got, tc.want)
		}
	}
}
