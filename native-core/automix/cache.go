package automix

import (
	"hash/crc32"
	"sync"
	"unsafe"
)

// Only derived, immutable features live in this process-local FIFO.
// New lyrics are projected onto a copy AFTER lookup; even a matching PCM
// fingerprint cannot resurrect obsolete hints or a rendered transition.
type Cache struct {
	mu    sync.Mutex
	slots []slot
	next  int
}

type slot struct {
	key   featureKey
	value Analysis
}
type featureKey struct {
	version           int
	id, quality, side string
	rate, ch, n       int
	spectral          bool
	fingerprint       uint32
}

var pcmTable = crc32.MakeTable(crc32.Castagnoli)

func (c *Cache) Analyze(id, quality, side string, pcm []float32, rate, ch int, spectral bool) Analysis {
	// Read-only, synchronous view. The slice is not retained by Checksum.
	raw := unsafe.Slice((*byte)(unsafe.Pointer(unsafe.SliceData(pcm))), len(pcm)*4)
	key := featureKey{2, id, quality, side, rate, ch, len(pcm), spectral, crc32.Checksum(raw, pcmTable)}
	c.mu.Lock()
	for i := range c.slots {
		if c.slots[i].key == key {
			a := c.slots[i].value
			c.mu.Unlock()
			return a
		}
	}
	c.mu.Unlock()
	a := Analyze(pcm, rate, ch)
	if spectral {
		a.Profile = Describe(pcm, rate, ch)
	}
	c.mu.Lock()
	if c.slots == nil {
		c.slots = make([]slot, 16)
	}
	slot := &c.slots[c.next]
	slot.key, slot.value = key, a
	c.next = (c.next + 1) % len(c.slots)
	c.mu.Unlock()
	return a
}

func (c *Cache) Clear() {
	c.mu.Lock()
	clear(c.slots[:])
	c.mu.Unlock()
}
