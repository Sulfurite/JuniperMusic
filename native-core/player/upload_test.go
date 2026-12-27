package player

import (
	"context"
	"testing"

	"github.com/InkCitrus/apple-music-native-core/catalog"
	"github.com/InkCitrus/apple-music-native-core/stream"
)

type countingUploads struct {
	Resolver
	asked int
}

func (c *countingUploads) Upload(context.Context, string) (catalog.Upload, error) {
	c.asked++
	return catalog.Upload{}, context.Canceled
}

func TestDownloadedUploadIsReusedForTheSameSongOnly(t *testing.T) {
	resolver := &countingUploads{}
	p := &Player{upload: &downloadedUpload{id: "i.a", duration: 1000, file: &stream.Upload{}}}
	for _, start := range []float64{0, 0.5} {
		if _, duration, err := p.uploadedSong(context.Background(), resolver, "i.a", start); err != nil || duration != 1000 {
			t.Fatalf("duration %d, %v", duration, err)
		}
	}
	if resolver.asked != 0 {
		t.Fatal("asked again for a file it already has")
	}
	if _, _, err := p.uploadedSong(context.Background(), resolver, "i.b", 0); err == nil || resolver.asked != 1 {
		t.Fatalf("another song: asked %d, %v", resolver.asked, err)
	}
	if p.upload != nil {
		t.Fatal("kept the file of the previous song")
	}
}
