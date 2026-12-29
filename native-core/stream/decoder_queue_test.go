package stream

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"testing"
	"time"

	"github.com/InkCitrus/apple-music-native-core/codec"
)

func TestDownloadCompletesBeforePlaybackResumes(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	var q DecoderQueue
	data, n, want := syntheticMedia(t)
	// Two independent streams, using only the local test fixture.
	prepare := func(id string, background bool) *Prepared {
		p := &Prepared{trackID: id, initial: bytes.Clone(data[:n]), first: bytes.Clone(data[n:]),
			segments: []mediaRange{{Key: "fixture", Offset: int64(n), Duration: 1}}}
		q.Schedule(p, background)
		return p
	}
	fg, bg := prepare("123", false), prepare("456", true)
	oldClient := mediaClient
	mediaClient = &http.Client{Transport: roundTrip(func(*http.Request) (*http.Response, error) {
		return &http.Response{StatusCode: 206, Header: http.Header{"Content-Range": []string{fmt.Sprintf("bytes %d-%d/%d", n, len(data)-1, len(data))}}, Body: io.NopCloser(bytes.NewReader(data[n:]))}, nil
	})}
	defer func() { mediaClient = oldClient }()
	// Resume the first stream after the second has finished. The first
	// segment's output is still pending when the download takes its turn.
	fg.segments = append(fg.segments, mediaRange{Key: "fixture", Offset: int64(n), Length: int64(len(data) - n), Duration: 1, Start: 1, URL: "https://fixture.invalid/second"})
	session := &syntheticKeys{}
	started, resume := make(chan struct{}), make(chan struct{})
	finished := make(chan error, 1)
	var heard bytes.Buffer
	onFormat := func(codec.Format) error { return nil }
	go func() {
		finished <- fg.Decode(ctx, session, onFormat, func(data []byte) error {
			if heard.Len() == 0 {
				close(started)
				select {
				case <-resume:
				case <-ctx.Done():
					return ctx.Err()
				}
			}
			_, err := heard.Write(data)
			return err
		})
	}()
	select {
	case <-started:
	case err := <-finished:
		t.Fatalf("playback ended prematurely: %v", err)
	case <-ctx.Done():
		t.Fatal(ctx.Err())
	}
	cache := NewOfflineStore(t.TempDir())
	_, err := cache.Save(ctx, "456", "hires", 1000, func(format func(codec.Format) error, pcm func([]byte) error) error {
		return bg.Decode(ctx, session, format, pcm)
	})
	if err != nil {
		t.Fatal(err)
	}
	track, _, err := cache.Open("456", 0)
	if err != nil {
		t.Fatal(err)
	}
	var saved bytes.Buffer
	err = track.Decode(ctx, nil, onFormat, func(b []byte) error { _, err := saved.Write(b); return err })
	if err != nil || !bytes.Equal(saved.Bytes(), want) {
		t.Fatalf("download incomplete: %v", err)
	}
	close(resume)
	if err := <-finished; err != nil || !bytes.Equal(heard.Bytes(), bytes.Repeat(want, 2)) || session.opened != 3 {
		t.Fatalf("playback interrupted: %v", err)
	}
}

func TestDecoderQueueOutputFailureReleasesPendingDownload(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
	defer cancel()
	var q DecoderQueue
	var fg, bg Prepared
	q.Schedule(&fg, false)
	q.Schedule(&bg, true)
	failed := errors.New("device disconnected")
	format := codec.Format{Channels: 2, Bits: 24, FramesPerPacket: 4096}
	err := fg.turn.run(ctx, format, func([]byte) error { return failed }, func(_ bool, send func([]byte) error) error {
		for {
			if err := send([]byte{0}); err != nil {
				return err
			}
		}
	})
	if !errors.Is(err, failed) {
		t.Fatal(err)
	}
	if _, err := bg.turn.acquire(ctx); err != nil {
		t.Fatal(err)
	}
	bg.turn.release()
}

func TestDecoderQueuePriorityAndCancellation(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
	defer cancel()
	var q DecoderQueue
	var fg, bg Prepared
	q.Schedule(&fg, false)
	q.Schedule(&bg, true)
	if _, err := bg.turn.acquire(ctx); err != nil {
		t.Fatal(err)
	}
	short, stop := context.WithTimeout(ctx, 5*time.Millisecond)
	defer stop()
	if _, err := fg.turn.acquire(short); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatal(err)
	}
	first := make(chan decoderTurn, 2)
	for _, turn := range []decoderTurn{bg.turn, fg.turn} {
		go func() {
			if _, err := turn.acquire(ctx); err == nil {
				first <- turn
				turn.release()
			}
		}()
	}
	for {
		q.mu.Lock()
		waiting := q.waiting
		q.mu.Unlock()
		if waiting == 1 {
			break
		}
		if ctx.Err() != nil {
			t.Fatal(ctx.Err())
		}
		time.Sleep(time.Millisecond)
	}
	bg.turn.release()
	for _, want := range []decoderTurn{fg.turn, bg.turn} {
		select {
		case got := <-first:
			if got != want {
				t.Fatal("playback did not get priority")
			}
		case <-ctx.Done():
			t.Fatal(ctx.Err())
		}
	}
}
