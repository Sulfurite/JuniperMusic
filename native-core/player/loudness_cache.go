package player

import (
	"encoding/json"
	"io"
	"math"
	"os"
	"path/filepath"

	"github.com/InkCitrus/apple-music-native-core/codec"
)

const (
	loudnessFile = "loudness-v1.json"
	maxLevels    = 4096
)

// Keep only the catalog ID, rendition and integrated LUFS in the private
// profile. A missing, corrupt or read-only cache must never prevent playback.
type loudnessEntry struct {
	Key   string  `json:"key"`
	Level float64 `json:"lufs"`
}

type loudnessCache struct {
	loaded bool
	tracks []loudnessEntry
}

func (c *loudnessCache) load(profile string) {
	c.loaded = true
	if profile == "" {
		return
	}
	f, err := os.Open(filepath.Join(profile, loudnessFile))
	if err != nil {
		return
	}
	defer f.Close()
	var tracks []loudnessEntry
	if json.NewDecoder(io.LimitReader(f, 512<<10)).Decode(&tracks) == nil && len(tracks) <= maxLevels {
		c.tracks = tracks
	}
}

func (c *loudnessCache) start(profile, id, quality string, f codec.Format, fromStart bool) *normalizer {
	if f.Channels < 1 || f.Channels > 2 || f.SampleRate < 8000 || f.Bits != 16 && f.Bits != 24 && f.Bits != 32 {
		return nil
	}
	if !c.loaded {
		c.load(profile)
	}
	n := &normalizer{
		key: id + "/" + quality, rate: int(f.SampleRate), width: int(f.Bits / 8),
		channels: int(f.Channels), scale: math.Ldexp(1, int(f.Bits)-1),
		level: math.Inf(-1), complete: fromStart,
	}
	for i := len(c.tracks) - 1; i >= 0; i-- {
		entry := c.tracks[i]
		if entry.Key == n.key && entry.Level >= -70 && entry.Level < 20 {
			n.level = entry.Level
			return n
		}
	}
	n.meter = newLoudnessMeter(n.rate)
	n.buffer = make([]byte, 0, (n.meter.hop*4+int(f.FramesPerPacket))*n.width*n.channels)
	return n
}

func (c *loudnessCache) remember(profile string, n *normalizer) {
	if !n.complete || n.meter == nil || math.IsInf(n.level, -1) {
		return
	}
	if len(c.tracks) >= maxLevels {
		c.tracks = c.tracks[1:]
	}
	c.tracks = append(c.tracks, loudnessEntry{n.key, n.level})
	if profile == "" {
		return
	}
	c.save(profile)
}
func (p *Player) persistLevels() {
	defer p.decks.Done()
	p.loudnessWrite.Lock()
	defer p.loudnessWrite.Unlock()
	p.loudnessMu.Lock()
	snapshot := loudnessCache{tracks: append([]loudnessEntry(nil), p.loudness.tracks...)}
	p.loudnessMu.Unlock()
	if len(snapshot.tracks) > 0 {
		snapshot.save(p.config.Native.Profile)
	}
}
func (c *loudnessCache) save(profile string) {
	f, err := os.CreateTemp(profile, ".loudness-*")
	if err != nil {
		return
	}
	defer os.Remove(f.Name())
	err = json.NewEncoder(f).Encode(c.tracks)
	if f.Close() == nil && err == nil {
		_ = os.Rename(f.Name(), filepath.Join(profile, loudnessFile))
	}
}
