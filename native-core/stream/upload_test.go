package stream

import (
	"bytes"
	"context"
	"errors"
	"math"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"

	"github.com/InkCitrus/apple-music-native-core/codec"
)

func TestUploadReusesBytesAndRejectsBrokenMedia(t *testing.T) {
	var requests atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		requests.Add(1)
		if r.Header.Get("Authorization") != "" || r.Header.Get("Cookie") != "" {
			t.Error("credentials on media request")
		}
		switch r.URL.Path {
		case "/empty":
			return
		case "/partial":
			w.Header().Set("Content-Length", "200")
		}
		w.Write([]byte("bad"))
	}))
	defer server.Close()
	for _, ext := range []string{"mp3", "m4a"} {
		u, err := PrepareUpload(t.Context(), server.URL, ext, 0)
		if err != nil {
			t.Fatal(err)
		}
		for _, pos := range []float64{0, 3, 0.1} {
			v, err := u.At(pos)
			if err != nil || &u.data[0] != &v.data[0] || v.start != pos {
				t.Fatalf("seek did not reuse download: %v", err)
			}
			if v.Decode(t.Context(), nil, nil, nil) == nil {
				t.Fatal("broken stream accepted")
			}
		}
		for _, pos := range []float64{-1, math.NaN(), math.Inf(1)} {
			if _, err := u.At(pos); err == nil {
				t.Fatal("bad seek accepted")
			}
		}
		ctx, cancel := context.WithCancel(t.Context())
		cancel()
		if !errors.Is(u.Decode(ctx, nil, nil, nil), context.Canceled) {
			t.Fatal("decode did not respect cancellation")
		}
	}
	if requests.Load() != 2 {
		t.Fatal("repeated download")
	}
	for _, path := range []string{"/empty", "/partial"} {
		if _, err := PrepareUpload(t.Context(), server.URL+path, "mp3", 0); err == nil {
			t.Errorf("accepted %s download", path)
		}
	}
}

func TestMP3SeekBeyondEnd(t *testing.T) {
	// Four silent MPEG-1 Layer III frames at 128 kb/s, 44.1 kHz.
	frame := make([]byte, 417)
	copy(frame, []byte{0xff, 0xfb, 0x90, 0x00})
	u := &Upload{data: bytes.Repeat(frame, 4), mp3: true}
	decode := func(v *Upload) error {
		return v.Decode(t.Context(), nil, func(codec.Format) error { return nil }, func([]byte) error { return nil })
	}
	if err := decode(u); err != nil {
		t.Fatal(err)
	}
	for _, pos := range []float64{1, math.MaxFloat64} {
		v, err := u.At(pos)
		if err == nil && decode(v) == nil {
			t.Fatal("out-of-range seek accepted")
		}
	}
}
