package stream

import (
	"bytes"
	"context"
	"errors"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"os"
	"path/filepath"
	"testing"
)

func TestOfflineStoreEncryptDecryptSeekAndTamperDetection(t *testing.T) {
	dir := t.TempDir()
	store := NewOfflineStore(dir)
	format := codec.Format{Codec: "alac", SampleRate: 44100, Bits: 16, Channels: 2}
	// 2 seconds of deterministic stereo 16-bit PCM = 352,800 bytes (spans 2 chunks).
	pcm := make([]byte, 44100*2*2*2)
	for i := range pcm {
		pcm[i] = byte((i*31 + 7) & 0xff)
	}

	entry, err := store.Save(context.Background(), "123456", "lossless", 2000, func(onFmt func(codec.Format) error, onPCM func([]byte) error) error {
		if err := onFmt(format); err != nil {
			return err
		}
		if err := onPCM(pcm[:100_000]); err != nil {
			return err
		}
		return onPCM(pcm[100_000:])
	})
	if err != nil {
		t.Fatalf("Save failed: %v", err)
	}
	if !store.Has("123456") {
		t.Fatalf("expected Has(123456) == true")
	}
	if entry.Bytes <= int64(len(pcm)) {
		t.Fatalf("expected encrypted file larger than raw PCM, got %d", entry.Bytes)
	}

	// Verify on-disk file does not contain plaintext PCM.
	diskBytes, err := os.ReadFile(filepath.Join(dir, "offline-cache", "123456.jnc"))
	if err != nil {
		t.Fatalf("read disk file: %v", err)
	}
	if bytes.Contains(diskBytes, pcm[1024:2048]) {
		t.Fatalf("encrypted cache file contains plaintext PCM!")
	}

	// Full decode round-trip.
	track, dur, err := store.Open("123456", 0)
	if err != nil {
		t.Fatalf("Open failed: %v", err)
	}
	if dur != 2000 {
		t.Fatalf("expected duration 2000, got %d", dur)
	}
	var gotFmt codec.Format
	var decoded bytes.Buffer
	if err := track.Decode(context.Background(), nil, func(f codec.Format) error {
		gotFmt = f
		return nil
	}, func(chunk []byte) error {
		_, _ = decoded.Write(chunk)
		return nil
	}); err != nil {
		t.Fatalf("Decode failed: %v", err)
	}
	if gotFmt != format {
		t.Fatalf("format mismatch: got %+v, want %+v", gotFmt, format)
	}
	if !bytes.Equal(decoded.Bytes(), pcm) {
		t.Fatalf("decoded PCM mismatch: got %d bytes, want %d bytes", decoded.Len(), len(pcm))
	}

	// Seek to 1.0s (halfway).
	seekTrack, _, err := store.Open("123456", 1.0)
	if err != nil {
		t.Fatalf("Open seek failed: %v", err)
	}
	var seekBuf bytes.Buffer
	if err := seekTrack.Decode(context.Background(), nil, func(codec.Format) error { return nil }, func(chunk []byte) error {
		_, _ = seekBuf.Write(chunk)
		return nil
	}); err != nil {
		t.Fatalf("Seek decode failed: %v", err)
	}
	wantHalf := pcm[44100*4:]
	if !bytes.Equal(seekBuf.Bytes(), wantHalf) {
		t.Fatalf("seek PCM mismatch: got %d bytes, want %d", seekBuf.Len(), len(wantHalf))
	}

	// Tampering with ciphertext must fail GCM authentication.
	diskBytes[len(diskBytes)-10] ^= 0xFF
	if err := os.WriteFile(filepath.Join(dir, "offline-cache", "123456.jnc"), diskBytes, 0o600); err != nil {
		t.Fatalf("tamper write: %v", err)
	}
	tampered, _, err := store.Open("123456", 0)
	if err == nil {
		err = tampered.Decode(context.Background(), nil, func(codec.Format) error { return nil }, func([]byte) error { return nil })
	}
	if err == nil {
		t.Fatalf("expected authentication error on tampered file")
	}

	// Delete & Clear.
	if err := store.Delete("123456"); err != nil {
		t.Fatalf("Delete failed: %v", err)
	}
	if store.Has("123456") {
		t.Fatalf("expected Has(123456) == false after Delete")
	}
}

func TestOfflineLossless24BitWholeFrames(t *testing.T) {
	store := NewOfflineStore(t.TempDir())
	format := codec.Format{Codec: "alac", SampleRate: 96000, Bits: 24, Channels: 2}
	pcm := make([]byte, 96000*6)
	for i := range pcm {
		pcm[i] = byte(i)
	}
	_, err := store.Save(t.Context(), "123", "hires", 1000, func(onFmt func(codec.Format) error, onPCM func([]byte) error) error {
		if err := onFmt(format); err != nil {
			return err
		}
		return onPCM(pcm)
	})
	if err != nil {
		t.Fatal(err)
	}
	for _, start := range []float64{0, .25, .5} {
		track, _, err := store.Open("123", start)
		if err != nil {
			t.Fatal(err)
		}
		var got bytes.Buffer
		err = track.Decode(t.Context(), nil, func(codec.Format) error { return nil }, func(data []byte) error {
			if len(data)%6 != 0 {
				t.Fatalf("split 24-bit sample frame: %d bytes", len(data))
			}
			_, err := got.Write(data)
			return err
		})
		if err != nil || !bytes.Equal(got.Bytes(), pcm[int(start*96000)*6:]) {
			t.Fatalf("offline audio mismatch at %v: %v", start, err)
		}
	}
}

func TestOfflineLimitIncludesOverheadAndProtectsTheNewTrack(t *testing.T) {
	store := NewOfflineStore(t.TempDir())
	decode := func(format func(codec.Format) error, pcm func([]byte) error) error {
		if err := format(codec.Format{Codec: "alac", SampleRate: 44100, Bits: 16, Channels: 2}); err != nil {
			return err
		}
		return pcm(make([]byte, 44100*4))
	}
	first, err := store.Save(t.Context(), "1", "lossless", 1000, decode)
	if err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{"1", "2"} {
		if _, err := store.SaveWithLimit(t.Context(), id, "lossless", 1000, first.Bytes-1, decode); !errors.Is(err, ErrOfflineTooLarge) {
			t.Fatalf("expected full on-disk size check, got %v", err)
		}
		if !store.Has("1") || store.Has("2") {
			t.Fatal("a rejected write modified the cache")
		}
	}
	second, err := store.SaveWithLimit(t.Context(), "2", "lossless", 1000, first.Bytes, decode)
	if err != nil || len(second.Evicted) != 1 || second.Evicted[0] != "1" || !store.Has("2") || store.Has("1") {
		t.Fatalf("unexpected replacement: %+v, %v", second, err)
	}
}

func TestOfflineStoreEnforceLimitAndPathSafety(t *testing.T) {
	dir := t.TempDir()
	store := NewOfflineStore(dir)
	format := codec.Format{Codec: "aac", SampleRate: 44100, Bits: 16, Channels: 2}
	chunk := make([]byte, 32*1024)

	if _, err := store.Save(context.Background(), "../escape", "aac", 1000, func(func(codec.Format) error, func([]byte) error) error {
		return nil
	}); err == nil {
		t.Fatalf("expected path traversal rejection")
	}

	for _, id := range []string{"1", "2", "3"} {
		if _, err := store.Save(context.Background(), id, "aac", 1000, func(onFmt func(codec.Format) error, onPCM func([]byte) error) error {
			_ = onFmt(format)
			return onPCM(chunk)
		}); err != nil {
			t.Fatalf("save %s: %v", id, err)
		}
	}
	stats := store.Stats()
	if stats.Count != 3 {
		t.Fatalf("expected 3 entries, got %d", stats.Count)
	}
	evicted := store.EnforceLimit(50 * 1024)
	if len(evicted) < 1 {
		t.Fatalf("expected eviction under 50 KiB limit")
	}
	if err := store.Clear(); err != nil {
		t.Fatalf("Clear failed: %v", err)
	}
	if store.Stats().Count != 0 {
		t.Fatalf("expected 0 entries after Clear")
	}
}
