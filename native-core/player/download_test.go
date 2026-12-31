package player

import (
	"bytes"
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/InkCitrus/apple-music-native-core/catalog"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
)

func TestDownloadFailureCodes(t *testing.T) {
	for err, want := range map[error]string{
		&os.PathError{Path: "private", Err: os.ErrPermission}: "offlineStorage",
		&os.LinkError{Old: "private", Err: os.ErrPermission}:  "offlineStorage",
		errors.New("ALAC decode failed: -2"):                  "decode",
		errors.New("media range status 429"):                  "rateLimited",
		errors.New("signed URL, private"):                     "offlineSource",
		errors.New("requested ALAC quality unavailable"):      "unsupported",
	} {
		if got := DownloadErrorCode(err); got != want {
			t.Fatalf("got %q, want %q", got, want)
		}
	}
}

type localUploadResolver struct {
	countingResolver
	url string
}

func (r *localUploadResolver) Upload(context.Context, string) (catalog.Upload, error) {
	return catalog.Upload{URL: r.url, Extension: "mp3", DurationMs: 836}, nil
}

type downloadSink struct {
	stubInfoSink
	started chan struct{}
	once    sync.Once
	drained atomic.Bool
}

func (s *downloadSink) Start() error {
	s.once.Do(func() { close(s.started) })
	return nil
}

func (s *downloadSink) Position() float64 {
	if s.drained.Load() {
		return 1
	}
	return 0
}

func TestCachedTrackWithCatalogNextWithoutResolver(t *testing.T) {
	for _, tc := range []struct{ id, codec string }{{"i.saved", "mp3"}, {"123", "alac"}} {
		t.Run(tc.codec, func(t *testing.T) {
			sink := &downloadSink{started: make(chan struct{})}
			sink.drained.Store(true)
			p := New(Config{
				Native:     native.Config{Profile: t.TempDir()},
				OpenOutput: func(codec.Format, float32) (Output, error) { return sink, nil },
			})
			defer p.Close()
			ctx, cancel := context.WithTimeout(t.Context(), 3*time.Second)
			defer cancel()
			_, err := p.offlineStore().Save(ctx, tc.id, "lossless", 1000, func(format func(codec.Format) error, pcm func([]byte) error) error {
				if err := format(codec.Format{Codec: tc.codec, SampleRate: 44100, Bits: 16, Channels: 2}); err != nil {
					return err
				}
				return pcm(make([]byte, 44100*4))
			})
			if err != nil {
				t.Fatal(err)
			}
			// A cache hit skips catalog initialization. Output must cross the
			// half-second lookahead threshold without starting a network job.
			j := &job{ctx: ctx, cancel: cancel, done: make(chan struct{}), nextID: "456", quality: "lossless"}
			p.job = j
			p.state = State{Status: "buffering", TrackID: tc.id}
			p.run(j, nil, tc.id, j.quality, nil)
			if p.ahead != nil {
				<-p.ahead.ready
				t.Fatal("started catalog prefetch without a resolver")
			}
			if state := p.State(); state.Status != "ended" || j.frames != 44100 {
				t.Fatalf("cached playback interrupted: %+v, frames %d", state, j.frames)
			}
		})
	}
}

func TestDownloadCompletesDuringPlayback(t *testing.T) {
	// Synthetic MPEG silence and a controllable output clock, no audio device.
	frame := make([]byte, 417)
	copy(frame, []byte{0xff, 0xfb, 0x90, 0})
	data := bytes.Repeat(frame, 32)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write(data)
	}))
	defer server.Close()
	sink := &downloadSink{started: make(chan struct{})}
	p := New(Config{
		Native:     native.Config{Profile: t.TempDir()},
		Resolver:   &localUploadResolver{url: server.URL},
		OpenOutput: func(codec.Format, float32) (Output, error) { return sink, nil },
	})
	defer p.Close()
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	if err := p.Play(ctx, "i.playing", 0, "lossless"); err != nil {
		t.Fatal(err)
	}
	select {
	case <-sink.started:
	case <-ctx.Done():
		t.Fatalf("output did not start: %+v", p.State())
	}
	entry, err := p.DownloadTrack(ctx, "i.saved", "lossless", 0)
	if err != nil {
		t.Fatal(err)
	}
	if entry.Bytes <= 0 || !p.offlineStore().Has("i.saved") {
		t.Fatalf("missing cache entry: %+v", entry)
	}
	if state := p.State(); state.Status != "playing" || state.TrackID != "i.playing" {
		t.Fatalf("playback was interrupted: %+v", state)
	}
	server.Close()
	sink.drained.Store(true)
	for _, id := range []string{"i.playing", "i.saved"} {
		if id == "i.saved" {
			if err := p.Play(ctx, id, 0, "lossless"); err != nil {
				t.Fatal(err)
			}
		}
		for {
			state := p.State()
			if state.Status == "ended" && state.TrackID == id {
				break
			}
			if ctx.Err() != nil || state.Status == "error" {
				t.Fatalf("could not finish %s: %+v", id, state)
			}
			time.Sleep(time.Millisecond)
		}
	}
}

func TestDownloadDoesNotStartAnotherSession(t *testing.T) {
	playback := &fakeKeys{}
	var starts atomic.Int32
	p := New(Config{
		Native:   native.Config{Profile: t.TempDir()},
		OpenKeys: func() (Keys, error) { starts.Add(1); return nil, errors.New("sessionRefresh") },
	})
	defer p.Close()
	p.keys = playback
	// The empty profile makes catalog setup fail before any network request.
	// No attempt should be made to open a second SDK on this profile.
	if _, err := p.DownloadTrack(context.Background(), "123", "lossless", 0); err == nil {
		t.Fatal("expected an empty profile to fail")
	}
	if p.keys != playback || playback.closed || playback.aborted || starts.Load() != 0 {
		t.Fatalf("playback=%+v extra startups=%d", playback, starts.Load())
	}
}

func TestDownloadDuringSessionStartupReusesPlayer(t *testing.T) {
	var starts atomic.Int32
	started, ready := make(chan struct{}), make(chan struct{})
	session := &fakeKeys{}
	p := New(Config{Native: native.Config{Profile: t.TempDir()}, OpenKeys: func() (Keys, error) {
		if starts.Add(1) != 1 {
			return nil, errors.New("sessionRefresh")
		}
		close(started)
		<-ready
		return session, nil
	}})
	defer p.Close()
	ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
	defer cancel()
	done := make(chan error, 1)
	go func() { _, err := p.openKeys(ctx); done <- err }()
	<-started
	go func() { _, err := p.DownloadTrack(ctx, "123", "lossless", 0); done <- err }()
	close(ready)
	for range 2 {
		if err := <-done; err != nil && err.Error() != "signIn" {
			t.Fatal(err)
		}
	}
	if starts.Load() != 1 || session.closed || session.aborted {
		t.Fatal("extra SDK startup or interrupted player")
	}
}

func TestDownloadRejectsOversizeWithoutEvictingExistingTracks(t *testing.T) {
	frame := make([]byte, 417)
	copy(frame, []byte{0xff, 0xfb, 0x90, 0})
	data := bytes.Repeat(frame, 32)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write(data) }))
	defer server.Close()
	p := New(Config{Native: native.Config{Profile: t.TempDir()}, Resolver: &localUploadResolver{url: server.URL}})
	defer p.Close()
	ctx, cancel := context.WithTimeout(t.Context(), 4*time.Second)
	defer cancel()
	_, err := p.offlineStore().Save(ctx, "1", "lossless", 500, func(f func(codec.Format) error, on func([]byte) error) error {
		if err := f(codec.Format{Codec: "alac", SampleRate: 44100, Bits: 16, Channels: 2}); err != nil {
			return err
		}
		return on(make([]byte, 88200))
	})
	if err != nil {
		t.Fatal(err)
	}
	entry, err := p.DownloadTrack(ctx, "i.saved", "lossless", 100000)
	if err == nil || DownloadErrorCode(err) != "offlineTooLarge" || !p.offlineStore().Has("1") || p.offlineStore().Has("i.saved") {
		t.Fatalf("limit=100000 bytes, prior=88200 PCM, attempted=%d bytes, err=%v, prior_still_exists=%v, requested_exists=%v", entry.Bytes, err, p.offlineStore().Has("1"), p.offlineStore().Has("i.saved"))
	}
}

func TestCachedTrackTruncationKeepsSession(t *testing.T) {
	dir := t.TempDir()
	keys := &fakeKeys{}
	p := New(Config{Native: native.Config{Profile: dir}, OpenOutput: func(codec.Format, float32) (Output, error) { return &stubInfoSink{}, nil }})
	defer p.Close()
	p.keys = keys
	ctx, cancel := context.WithTimeout(t.Context(), 4*time.Second)
	defer cancel()
	entry, err := p.offlineStore().Save(ctx, "i.local", "lossless", 1000, func(f func(codec.Format) error, on func([]byte) error) error {
		if err := f(codec.Format{Codec: "mp3", SampleRate: 44100, Bits: 16, Channels: 2}); err != nil {
			return err
		}
		return on(make([]byte, 176400))
	})
	if err != nil {
		t.Fatal(err)
	}
	if err = os.Truncate(filepath.Join(dir, "offline-cache", "i.local.jnc"), entry.Bytes-8); err != nil {
		t.Fatal(err)
	}
	j := &job{ctx: ctx, cancel: cancel, done: make(chan struct{}), quality: "lossless"}
	p.job = j
	p.state = State{Status: "buffering", TrackID: "i.local"}
	p.run(j, nil, "i.local", j.quality, nil)
	if s := p.State(); s.Status != "error" || s.Error != "decode" || keys.closed || keys.aborted || p.keys != keys {
		t.Fatalf("status=%s code=%s closed=%t aborted=%t retained=%t", s.Status, s.Error, keys.closed, keys.aborted, p.keys == keys)
	}
}
