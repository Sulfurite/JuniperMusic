package service

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/InkCitrus/apple-music-native-core/catalog"
	"github.com/InkCitrus/apple-music-native-core/native"
	"github.com/InkCitrus/apple-music-native-core/player"
)

type stalledDownload struct {
	started chan struct{}
}

func (d *stalledDownload) Resolve(ctx context.Context, id, quality string) (catalog.Plan, error) {
	if id == "123" {
		close(d.started)
	}
	<-ctx.Done()
	return catalog.Plan{}, ctx.Err()
}

func TestDownloadAllowsPlaybackAndCancelsBeforeClear(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	resolver := &stalledDownload{started: make(chan struct{})}
	cfg := native.Config{Profile: t.TempDir()}
	s := New(Config{Native: cfg})
	s.player.Close()
	s.player = player.New(player.Config{Native: cfg, Resolver: resolver})
	defer s.player.Close()
	finished := make(chan error, 1)
	go func() {
		_, err := s.Call(ctx, Request{Method: "downloadTrack", Params: []byte(`{"trackId":"123"}`)})
		finished <- err
	}()
	select {
	case <-resolver.started:
	case <-ctx.Done():
		t.Fatal("download did not start")
	}
	play := make(chan error, 1)
	go func() {
		_, err := s.Call(ctx, Request{Method: "play", Params: []byte(`{"trackId":"456"}`)})
		play <- err
	}()
	select {
	case err := <-play:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(time.Second):
		cancel()
		<-play
		t.Fatal("play blocked by a pending download")
	}
	if _, err := s.Call(ctx, Request{Method: "downloadTrack", Params: []byte(`{"trackId":"789"}`)}); err == nil || err.Error() != "busy" {
		t.Fatalf("parallel save: %v", err)
	}
	if _, err := s.Call(ctx, Request{Method: "clearOfflineCache"}); err != nil {
		t.Fatal(err)
	}
	if err := <-finished; !errors.Is(err, context.Canceled) {
		t.Fatalf("expected download cancellation: %v", err)
	}
	if state := s.player.State(); state.TrackID != "456" || state.Status != "buffering" {
		t.Fatalf("playback was interrupted: %+v", state)
	}
}
