// Package stream provides an AES-256-GCM encrypted offline PCM track cache.
package stream

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"
)

var offlineMagic = [4]byte{'J', 'N', 'C', '1'}

var ErrOfflineTooLarge = errors.New("track exceeds offline cache limit")

const (
	offlineVersion   byte = 1
	offlineChunkSize      = 256 * 1024 // 256 KiB raw PCM per authenticated chunk
	offlineKeyBytes       = 32
	offlineNonceSize      = 12
	offlineGCMTag         = 16
)

type OfflineEntry struct {
	TrackID    string       `json:"trackId"`
	Quality    string       `json:"quality"`
	DurationMs int64        `json:"durationMs"`
	Format     codec.Format `json:"format"`
	Bytes      int64        `json:"bytes"`
	SavedAt    int64        `json:"savedAt"`
	Evicted    []string     `json:"evicted,omitempty"`
}

type OfflineStats struct {
	Count      int            `json:"count"`
	TotalBytes int64          `json:"totalBytes"`
	Entries    []OfflineEntry `json:"entries"`
}

type offlineHeader struct {
	TrackID    string       `json:"trackId"`
	Quality    string       `json:"quality"`
	DurationMs int64        `json:"durationMs"`
	Format     codec.Format `json:"format"`
	PCMBytes   int64        `json:"pcmBytes"`
	ChunkSize  int          `json:"chunkSize"`
	SavedAt    int64        `json:"savedAt"`
}

// OfflineStore manages AES-256-GCM encrypted cached tracks inside a profile directory.
type OfflineStore struct {
	dir string
	mu  sync.Mutex
}

func NewOfflineStore(profile string) *OfflineStore {
	if strings.TrimSpace(profile) == "" {
		return nil
	}
	return &OfflineStore{dir: filepath.Join(profile, "offline-cache")}
}

func validOfflineTrackID(id string) bool {
	if id == "" || len(id) > 128 || id == "." || id == ".." {
		return false
	}
	for i := 0; i < len(id); i++ {
		c := id[i]
		ok := (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
			(c >= '0' && c <= '9') || c == '.' || c == '-' || c == '_'
		if !ok {
			return false
		}
	}
	return true
}

func (s *OfflineStore) trackPath(trackID string) (string, error) {
	if s == nil || !validOfflineTrackID(trackID) {
		return "", errors.New("invalid")
	}
	return filepath.Join(s.dir, trackID+".jnc"), nil
}

func (s *OfflineStore) loadOrCreateKey() ([]byte, error) {
	if err := os.MkdirAll(s.dir, 0o700); err != nil {
		return nil, err
	}
	keyPath := filepath.Join(s.dir, "key.bin")
	if data, err := os.ReadFile(keyPath); err == nil && len(data) == offlineKeyBytes {
		return data, nil
	}
	key := make([]byte, offlineKeyBytes)
	if _, err := rand.Read(key); err != nil {
		return nil, err
	}
	tmp := keyPath + ".tmp"
	if err := os.WriteFile(tmp, key, 0o600); err != nil {
		return nil, err
	}
	if err := os.Rename(tmp, keyPath); err != nil {
		_ = os.Remove(tmp)
		return nil, err
	}
	return key, nil
}

func deriveChunkNonce(base []byte, chunkIndex uint32) []byte {
	out := make([]byte, offlineNonceSize)
	copy(out, base)
	v := binary.BigEndian.Uint32(out[8:12]) ^ chunkIndex
	binary.BigEndian.PutUint32(out[8:12], v)
	return out
}

func chunkAAD(trackID string, chunkIndex uint32) []byte {
	aad := make([]byte, len(trackID)+4)
	copy(aad, trackID)
	binary.BigEndian.PutUint32(aad[len(trackID):], chunkIndex)
	return aad
}

func (s *OfflineStore) Has(trackID string) bool {
	path, err := s.trackPath(trackID)
	if err != nil {
		return false
	}
	info, err := os.Stat(path)
	return err == nil && info.Mode().IsRegular()
}

// Save decodes PCM via decodeFn and writes an AES-256-GCM encrypted track file atomically.
func (s *OfflineStore) Save(
	ctx context.Context,
	trackID, quality string,
	durationMs int64,
	decodeFn func(onFormat func(codec.Format) error, onPCM func([]byte) error) error,
) (OfflineEntry, error) {
	return s.SaveWithLimit(ctx, trackID, quality, durationMs, 0, decodeFn)
}

// SaveWithLimit rejects an oversized track before replacing a previous copy
// or evicting any of the user's other downloads.
func (s *OfflineStore) SaveWithLimit(
	ctx context.Context,
	trackID, quality string,
	durationMs, maxBytes int64,
	decodeFn func(onFormat func(codec.Format) error, onPCM func([]byte) error) error,
) (OfflineEntry, error) {
	path, err := s.trackPath(trackID)
	if err != nil {
		return OfflineEntry{}, err
	}
	s.mu.Lock()
	key, err := s.loadOrCreateKey()
	s.mu.Unlock()
	if err != nil {
		return OfflineEntry{}, err
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return OfflineEntry{}, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return OfflineEntry{}, err
	}

	baseNonce := make([]byte, offlineNonceSize)
	if _, err := rand.Read(baseNonce); err != nil {
		return OfflineEntry{}, err
	}

	var gotFormat bool
	var format codec.Format
	var pcmBuf bytes.Buffer
	var encryptedChunks [][]byte
	var pcmBytes int64
	var chunkIndex uint32

	flushChunk := func(final bool) error {
		for pcmBuf.Len() >= offlineChunkSize || (final && pcmBuf.Len() > 0) {
			n := offlineChunkSize
			if pcmBuf.Len() < n {
				n = pcmBuf.Len()
			}
			plain := pcmBuf.Next(n)
			nonce := deriveChunkNonce(baseNonce, chunkIndex+1)
			aad := chunkAAD(trackID, chunkIndex+1)
			ct := gcm.Seal(nil, nonce, plain, aad)
			encryptedChunks = append(encryptedChunks, ct)
			pcmBytes += int64(n)
			chunkIndex++
		}
		return nil
	}

	err = decodeFn(func(f codec.Format) error {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		format = f
		gotFormat = true
		return nil
	}, func(pcm []byte) error {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		if len(pcm) == 0 {
			return nil
		}
		if maxBytes > 0 && pcmBytes+int64(pcmBuf.Len())+int64(len(pcm)) > maxBytes {
			return ErrOfflineTooLarge
		}
		_, _ = pcmBuf.Write(pcm)
		return flushChunk(false)
	})
	if err != nil {
		return OfflineEntry{}, err
	}
	if !gotFormat {
		return OfflineEntry{}, errors.New("no audio decoded")
	}
	if err := flushChunk(true); err != nil {
		return OfflineEntry{}, err
	}

	now := time.Now().Unix()
	hdr := offlineHeader{
		TrackID:    trackID,
		Quality:    quality,
		DurationMs: durationMs,
		Format:     format,
		PCMBytes:   pcmBytes,
		ChunkSize:  offlineChunkSize,
		SavedAt:    now,
	}
	hdrJSON, err := json.Marshal(hdr)
	if err != nil {
		return OfflineEntry{}, err
	}
	hdrCipher := gcm.Seal(nil, baseNonce, hdrJSON, chunkAAD(trackID, 0))
	var prefix [4 + 1 + offlineNonceSize + 4]byte
	size := int64(len(prefix)+len(hdrCipher)) + pcmBytes + int64(chunkIndex)*(4+offlineGCMTag)
	if maxBytes > 0 && size > maxBytes {
		return OfflineEntry{}, ErrOfflineTooLarge
	}

	tmp := fmt.Sprintf("%s.%d.tmp", path, time.Now().UnixNano())
	f, err := os.OpenFile(tmp, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o600)
	if err != nil {
		return OfflineEntry{}, err
	}
	cleanup := func() {
		_ = f.Close()
		_ = os.Remove(tmp)
	}

	copy(prefix[0:4], offlineMagic[:])
	prefix[4] = offlineVersion
	copy(prefix[5:5+offlineNonceSize], baseNonce)
	binary.BigEndian.PutUint32(prefix[5+offlineNonceSize:], uint32(len(hdrCipher)))
	if _, err := f.Write(prefix[:]); err != nil {
		cleanup()
		return OfflineEntry{}, err
	}
	if _, err := f.Write(hdrCipher); err != nil {
		cleanup()
		return OfflineEntry{}, err
	}
	var lenBuf [4]byte
	for _, ct := range encryptedChunks {
		binary.BigEndian.PutUint32(lenBuf[:], uint32(len(ct)))
		if _, err := f.Write(lenBuf[:]); err != nil {
			cleanup()
			return OfflineEntry{}, err
		}
		if _, err := f.Write(ct); err != nil {
			cleanup()
			return OfflineEntry{}, err
		}
	}
	if err := f.Sync(); err != nil {
		cleanup()
		return OfflineEntry{}, err
	}
	info, err := f.Stat()
	if err != nil {
		cleanup()
		return OfflineEntry{}, err
	}
	if info.Size() != size {
		cleanup()
		return OfflineEntry{}, io.ErrShortWrite
	}
	if err := f.Close(); err != nil {
		_ = os.Remove(tmp)
		return OfflineEntry{}, err
	}
	if err := ctx.Err(); err != nil {
		_ = os.Remove(tmp)
		return OfflineEntry{}, err
	}
	if err := os.Rename(tmp, path); err != nil {
		_ = os.Remove(tmp)
		return OfflineEntry{}, err
	}

	return OfflineEntry{
		TrackID:    trackID,
		Quality:    quality,
		DurationMs: durationMs,
		Format:     format,
		Bytes:      size,
		SavedAt:    now,
		Evicted:    s.enforceLimit(maxBytes, trackID),
	}, nil
}

// OfflineTrack implements playback decoding directly from an AES-256-GCM encrypted file.
type OfflineTrack struct {
	path      string
	trackID   string
	gcm       cipher.AEAD
	baseNonce []byte
	header    offlineHeader
	dataStart int64
	startSec  float64
}

func (s *OfflineStore) readHeader(path, trackID string) (*OfflineTrack, error) {
	s.mu.Lock()
	key, err := s.loadOrCreateKey()
	s.mu.Unlock()
	if err != nil {
		return nil, err
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()

	var prefix [4 + 1 + offlineNonceSize + 4]byte
	if _, err := io.ReadFull(f, prefix[:]); err != nil {
		return nil, err
	}
	if !bytes.Equal(prefix[0:4], offlineMagic[:]) || prefix[4] != offlineVersion {
		return nil, errors.New("corrupt offline track")
	}
	baseNonce := make([]byte, offlineNonceSize)
	copy(baseNonce, prefix[5:5+offlineNonceSize])
	hdrLen := binary.BigEndian.Uint32(prefix[5+offlineNonceSize:])
	if hdrLen == 0 || hdrLen > 64*1024 {
		return nil, errors.New("corrupt offline header")
	}
	hdrCipher := make([]byte, hdrLen)
	if _, err := io.ReadFull(f, hdrCipher); err != nil {
		return nil, err
	}
	hdrJSON, err := gcm.Open(nil, baseNonce, hdrCipher, chunkAAD(trackID, 0))
	if err != nil {
		return nil, errors.New("offline track authentication failed")
	}
	var hdr offlineHeader
	if err := json.Unmarshal(hdrJSON, &hdr); err != nil || hdr.TrackID != trackID {
		return nil, errors.New("invalid offline header")
	}
	dataStart := int64(len(prefix)) + int64(hdrLen)
	return &OfflineTrack{
		path:      path,
		trackID:   trackID,
		gcm:       gcm,
		baseNonce: baseNonce,
		header:    hdr,
		dataStart: dataStart,
	}, nil
}

// Open returns an OfflineTrack ready to stream from startSec seconds without network access.
func (s *OfflineStore) Open(trackID string, startSec float64) (*OfflineTrack, int64, error) {
	path, err := s.trackPath(trackID)
	if err != nil {
		return nil, 0, err
	}
	track, err := s.readHeader(path, trackID)
	if err != nil {
		return nil, 0, err
	}
	if startSec < 0 {
		startSec = 0
	}
	track.startSec = startSec
	return track, track.header.DurationMs, nil
}

func (t *OfflineTrack) Decode(
	ctx context.Context,
	_ Keys,
	onFormat func(codec.Format) error,
	onPCM func([]byte) error,
) error {
	if err := onFormat(t.header.Format); err != nil {
		return err
	}
	f, err := os.Open(t.path)
	if err != nil {
		return err
	}
	defer f.Close()
	if _, err := f.Seek(t.dataStart, io.SeekStart); err != nil {
		return err
	}
	frameBytes := int64(t.header.Format.Channels) * int64(max(t.header.Format.Bits/8, 1))
	if frameBytes <= 0 {
		return errors.New("invalid offline audio format")
	}
	skipBytes := int64(t.startSec*float64(t.header.Format.SampleRate)) * frameBytes
	// A 256 KiB block can end in the middle of a 24-bit stereo frame.
	// Carry the tail across blocks, including when reading older files.
	var tail []byte

	var lenBuf [4]byte
	var chunkIndex uint32
	var ciphertext []byte
	var seenBytes int64
	chunkSize := int64(max(t.header.ChunkSize, 1))

	for {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		_, err := io.ReadFull(f, lenBuf[:])
		if errors.Is(err, io.EOF) {
			if len(tail) != 0 || seenBytes != t.header.PCMBytes {
				return io.ErrUnexpectedEOF
			}
			return nil
		}
		if err != nil {
			return err
		}
		ctLen := binary.BigEndian.Uint32(lenBuf[:])
		if ctLen < offlineGCMTag || ctLen > uint32(chunkSize+offlineGCMTag+1024) {
			return errors.New("corrupt offline chunk")
		}
		plainLen := int64(ctLen) - offlineGCMTag
		chunkIndex++

		// Skip whole chunks before the seek target without decrypting them.
		if seenBytes+plainLen <= skipBytes {
			if _, err := f.Seek(int64(ctLen), io.SeekCurrent); err != nil {
				return err
			}
			seenBytes += plainLen
			continue
		}

		// Only ciphertext is reused. Each authenticated PCM slice still
		// belongs to the decoder callback.
		if cap(ciphertext) < int(ctLen) {
			ciphertext = make([]byte, ctLen)
		}
		ct := ciphertext[:ctLen]
		if _, err := io.ReadFull(f, ct); err != nil {
			return err
		}
		plain, err := t.gcm.Open(nil, deriveChunkNonce(t.baseNonce, chunkIndex), ct, chunkAAD(t.trackID, chunkIndex))
		if err != nil {
			return errors.New("offline chunk authentication failed")
		}
		if skipBytes > seenBytes {
			trim := skipBytes - seenBytes
			if trim < int64(len(plain)) {
				plain = plain[trim:]
			} else {
				plain = nil
			}
		}
		seenBytes += plainLen
		if len(tail) > 0 {
			n := min(int(frameBytes)-len(tail), len(plain))
			tail = append(tail, plain[:n]...)
			plain = plain[n:]
			if len(tail) < int(frameBytes) {
				continue
			}
			if err := onPCM(tail); err != nil {
				return err
			}
			tail = nil
		}
		if n := len(plain) % int(frameBytes); n != 0 {
			tail = append([]byte(nil), plain[len(plain)-n:]...)
			plain = plain[:len(plain)-n]
		}
		if len(plain) > 0 {
			if err := onPCM(plain); err != nil {
				return err
			}
		}
	}
}

func (s *OfflineStore) Delete(trackID string) error {
	path, err := s.trackPath(trackID)
	if err != nil {
		return err
	}
	err = os.Remove(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	return err
}

func (s *OfflineStore) Clear() error {
	if s == nil {
		return nil
	}
	entries, err := os.ReadDir(s.dir)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	var firstErr error
	for _, entry := range entries {
		if strings.HasSuffix(entry.Name(), ".jnc") || strings.HasSuffix(entry.Name(), ".tmp") {
			err := os.Remove(filepath.Join(s.dir, entry.Name()))
			if err != nil && !errors.Is(err, os.ErrNotExist) && firstErr == nil {
				firstErr = err
			}
		}
	}
	return firstErr
}

func (s *OfflineStore) Stats() OfflineStats {
	stats := OfflineStats{Entries: []OfflineEntry{}}
	if s == nil {
		return stats
	}
	dirEntries, err := os.ReadDir(s.dir)
	if err != nil {
		return stats
	}
	for _, de := range dirEntries {
		if de.IsDir() || !strings.HasSuffix(de.Name(), ".jnc") {
			continue
		}
		trackID := strings.TrimSuffix(de.Name(), ".jnc")
		info, err := de.Info()
		if err != nil {
			continue
		}
		path := filepath.Join(s.dir, de.Name())
		entry := OfflineEntry{
			TrackID: trackID,
			Bytes:   info.Size(),
			SavedAt: info.ModTime().Unix(),
		}
		if track, err := s.readHeader(path, trackID); err == nil {
			entry.Quality = track.header.Quality
			entry.DurationMs = track.header.DurationMs
			entry.Format = track.header.Format
			if track.header.SavedAt > 0 {
				entry.SavedAt = track.header.SavedAt
			}
		}
		stats.Entries = append(stats.Entries, entry)
		stats.TotalBytes += entry.Bytes
	}
	sort.Slice(stats.Entries, func(i, j int) bool {
		return stats.Entries[i].SavedAt > stats.Entries[j].SavedAt
	})
	stats.Count = len(stats.Entries)
	return stats
}

// EnforceLimit evicts the oldest cached tracks until total bytes <= maxBytes.
// A limit <= 0 means unlimited.
func (s *OfflineStore) EnforceLimit(maxBytes int64) []string {
	return s.enforceLimit(maxBytes, "")
}

func (s *OfflineStore) enforceLimit(maxBytes int64, keep string) []string {
	if s == nil || maxBytes <= 0 {
		return nil
	}
	stats := s.Stats()
	if stats.TotalBytes <= maxBytes {
		return nil
	}
	// Entries are sorted newest-first; evict from the tail (oldest first).
	var evicted []string
	total := stats.TotalBytes
	for i := len(stats.Entries) - 1; i >= 0 && total > maxBytes; i-- {
		entry := stats.Entries[i]
		// SavedAt has one-second resolution, so the last file can sort anywhere.
		if entry.TrackID == keep {
			continue
		}
		if err := s.Delete(entry.TrackID); err == nil {
			total -= entry.Bytes
			evicted = append(evicted, entry.TrackID)
		}
	}
	return evicted
}
