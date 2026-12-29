package stream

import (
	"context"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"sync"
)

// Each profile has a single authorized SDK session. Serialize one segment
// at a time, keeping network waits outside the queue. Foreground audio
// gets the next turn if both streams are ready.
type DecoderQueue struct {
	mu      sync.Mutex
	active  bool
	changed chan struct{}
	waiting int
	last    uint64
	next    uint64
}

type decoderTurn struct {
	queue      *DecoderQueue
	id         uint64
	background bool
}

func (q *DecoderQueue) Schedule(p *Prepared, background bool) {
	q.mu.Lock()
	defer q.mu.Unlock()
	q.next++
	p.turn = decoderTurn{queue: q, id: q.next, background: background}
}

func (q *DecoderQueue) notify() {
	if q.changed != nil {
		close(q.changed)
		q.changed = nil
	}
}

func (t decoderTurn) acquire(ctx context.Context) (bool, error) {
	q := t.queue
	q.mu.Lock()
	defer q.mu.Unlock()
	if !t.background {
		q.waiting++
		defer func() { q.waiting--; q.notify() }()
	}
	for q.active || t.background && q.waiting > 0 {
		if ctx.Err() != nil {
			return false, ctx.Err()
		}
		if q.changed == nil {
			q.changed = make(chan struct{})
		}
		done := q.changed
		q.mu.Unlock()
		select {
		case <-ctx.Done():
		case <-done:
		}
		q.mu.Lock()
	}
	if ctx.Err() != nil {
		return false, ctx.Err()
	}
	q.active = true
	switched := q.last != t.id
	q.last = t.id
	return switched, nil
}

func (t decoderTurn) release() {
	q := t.queue
	q.mu.Lock()
	q.active = false
	q.notify()
	q.mu.Unlock()
}

// Dispatch the first PCM packet immediately. A bounded channel keeps the
// decoder independent of the output clock without buffering a whole song.
// Backpressure on unusually large segments must not turn into a track error.
func (t decoderTurn) run(ctx context.Context, format codec.Format, emit func([]byte) error, decode func(bool, func([]byte) error) error) error {
	if t.queue == nil {
		return decode(false, emit)
	}
	switched, err := t.acquire(ctx)
	if err != nil {
		return err
	}
	if t.background {
		defer t.release()
		return decode(switched, emit)
	}
	const maxBufferedPCM = 32 << 20
	packetBytes := int(format.FramesPerPacket) * int(format.Channels) * int(format.Bits/8)
	capacity := min(4096, max(1, maxBufferedPCM/max(1, packetBytes)))
	packets := make(chan []byte, capacity)
	finished := make(chan error, 1)
	stop := make(chan struct{})
	go func() {
		result := decode(switched, func(pcm []byte) error {
			select {
			case <-ctx.Done():
				return ctx.Err()
			case <-stop:
				return context.Canceled
			case packets <- pcm:
				return nil
			}
		})
		t.release()
		close(packets)
		finished <- result
	}()
	for pcm := range packets {
		err = ctx.Err()
		if err == nil {
			err = emit(pcm)
		}
		if err != nil {
			close(stop)
			<-finished
			return err
		}
	}
	return <-finished
}
