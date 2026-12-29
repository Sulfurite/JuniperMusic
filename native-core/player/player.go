// Package player provides a reusable, headless Apple Music player.
package player

import (
	"context"
	"errors"
	"fmt"
	"github.com/InkCitrus/apple-music-native-core/audio"
	"github.com/InkCitrus/apple-music-native-core/catalog"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
	"github.com/InkCitrus/apple-music-native-core/stream"
	"math"
	"os"
	"regexp"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

type State struct {
	Status      string        `json:"status"`
	TrackID     string        `json:"trackId,omitempty"`
	Live        bool          `json:"live,omitempty"`
	Position    int64         `json:"position"` // milliseconds
	Duration    int64         `json:"duration"`
	Volume      float64       `json:"volume"`           // 0..100
	Format      *codec.Format `json:"format,omitempty"` // source, not a DAC claim
	OutputRate  float64       `json:"outputRate,omitempty"`
	Error       string        `json:"error,omitempty"`
	OutputStats *audio.Stats  `json:"outputStats,omitempty"`
	SignalPath  *SignalPath   `json:"signalPath,omitempty"`
	AutoFadeMs  int64         `json:"autoFadeMs,omitempty"`
}
type Output interface {
	Write([]byte) error
	Pause(bool) error
	Volume(float32) error
	Position() float64
	Abort()
	Close() float64
}
type Keys interface {
	stream.Keys
	Close()
	Abort()
}
type Resolver interface {
	Resolve(context.Context, string, string) (catalog.Plan, error)
}
type Config struct {
	Native               native.Config
	Resolver             Resolver                                    // nil uses the profile's native session
	OpenKeys             func() (Keys, error)                        // nil starts the SDK helper
	OpenOutput           func(codec.Format, float32) (Output, error) // nil uses the system output
	OpenOutputWithConfig func(codec.Format, float32, audio.OutputConfig) (Output, error)
}
type job struct {
	ctx        context.Context
	cancel     context.CancelFunc
	done       chan struct{}
	sink       Output
	outputInfo *audio.OutputInfo
	offset     int64
	frames     int64
	nextID     string
	quality    string
	reopenable bool
	// keysSuspect is set when decoding failed on its own (not the output, the catalog or
	// the download): only then is the native helper restarted after the error.
	keysSuspect bool
}
type preparedTrack struct {
	id, quality string
	account     string
	until       time.Time
	cancel      context.CancelFunc
	ready       chan struct{}
	duration    int64
	input       *stream.Prepared
}
type keyStartup struct {
	done   chan struct{}
	cancel context.CancelFunc
	keys   Keys
	err    error
}

type Player struct {
	decoder        stream.DecoderQueue
	op             sync.Mutex
	playRequest    uint64 // protected by op
	mu             sync.Mutex
	config         Config
	state          State
	outputCfg      audio.OutputConfig
	lastOutputInfo *audio.OutputInfo
	job            *job
	ahead          *preparedTrack
	radio          *stream.PreparedRadio
	keys           Keys
	keyStartup     *keyStartup
	closed         bool
	plans          map[string]cachedPlan
	targetLUFS     atomic.Int32
	eqConfig       atomic.Pointer[EQConfig]
	eqVersion      atomic.Uint64
	crossfade      atomic.Pointer[CrossfadeConfig]
	loudness       loudnessCache // accessed only by the single active song decoder
	upload         *downloadedUpload
}

// The file of the uploaded song playing now, kept so that a seek or a replay does not
// download it again.
type downloadedUpload struct {
	id, account string
	duration    int64
	file        *stream.Upload
}

// uploader is a resolver that can also find the files of uploaded library songs.
type uploader interface {
	Upload(context.Context, string) (catalog.Upload, error)
}

// decoding is a track whose audio is ready: a catalog stream or an uploaded file.
type decoding interface {
	Decode(context.Context, stream.Keys, func(codec.Format) error, func([]byte) error) error
}

// A resolved track: Resolve costs four round trips (storefront, song, master and media
// playlists), and every seek and every replay of a track asked for them again.
type cachedPlan struct {
	plan  catalog.Plan
	until time.Time
}

const (
	planTTL  = 5 * time.Minute
	maxPlans = 32
	// How long a track prepared ahead stays usable: the rest of the playing track and
	// some, so one prepared at the start of a long track still serves when it ends.
	minAhead = 45 * time.Second
	maxAhead = 6 * time.Minute
	// How long a stop waits for the decoder before it aborts the native helper.
	stopGrace = 3 * time.Second
)

func planKey(account, id, quality string) string { return account + "\x00" + id + "\x00" + quality }

// resolve answers from the plan cache, or asks the resolver and remembers its answer.
func (p *Player) resolve(ctx context.Context, resolver Resolver, id, quality string) (catalog.Plan, error) {
	if resolver == nil {
		return catalog.Plan{}, errors.New("catalog unavailable")
	}
	key := planKey(accountOf(resolver), id, quality)
	now := time.Now()
	p.mu.Lock()
	if cached, ok := p.plans[key]; ok && now.Before(cached.until) {
		p.mu.Unlock()
		return cached.plan, nil
	}
	p.mu.Unlock()
	plan, err := resolver.Resolve(ctx, id, quality)
	if err != nil {
		return plan, err
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.plans == nil {
		p.plans = map[string]cachedPlan{}
	}
	if len(p.plans) >= maxPlans {
		oldest, first := "", time.Time{}
		for k, cached := range p.plans {
			if now.After(cached.until) {
				delete(p.plans, k)
			} else if oldest == "" || cached.until.Before(first) {
				oldest, first = k, cached.until
			}
		}
		if len(p.plans) >= maxPlans {
			delete(p.plans, oldest)
		}
	}
	p.plans[key] = cachedPlan{plan, now.Add(planTTL)}
	return plan, nil
}

// forgetPlan drops a plan whose download or decoding failed: its addresses may be stale.
func (p *Player) forgetPlan(resolver Resolver, id, quality string) {
	p.mu.Lock()
	delete(p.plans, planKey(accountOf(resolver), id, quality))
	p.mu.Unlock()
}

func aheadFor(remaining time.Duration) time.Duration {
	return min(max(remaining+30*time.Second, minAhead), maxAhead)
}

var catalogID = regexp.MustCompile(`^[0-9]{1,24}$`)

func SupportsQuality(quality string) bool {
	return quality == "hires" || quality == "lossless" || quality == "aac" && codec.HasAAC
}

func accountOf(resolver Resolver) string {
	if client, ok := resolver.(*catalog.Client); ok {
		return client.Tokens.User
	}
	return ""
}

func New(c Config) *Player {
	return &Player{
		config:    c,
		state:     State{Status: "idle", Volume: 100},
		outputCfg: audio.OutputConfig{DeviceID: "default"},
	}
}

func (p *Player) OutputConfig() audio.OutputConfig {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.outputCfg
}

// SetOutputConfig updates the target audio device and WASAPI Exclusive preference.
// When playback is currently active, it reopens output at the current position.
func (p *Player) SetOutputConfig(ctx context.Context, cfg audio.OutputConfig) error {
	cfg = cfg.Normalize()
	if len(cfg.DeviceID) > 255 || strings.ContainsAny(cfg.DeviceID, "\x00\r\n") {
		return errors.New("invalid")
	}
	// Snapshot and restart the same job. A stale device change must not seek
	// the song selected by a concurrent Play, or undo a Stop.
	p.op.Lock()
	p.mu.Lock()
	if p.closed {
		p.mu.Unlock()
		p.op.Unlock()
		return errors.New("closed")
	}
	if p.outputCfg == cfg {
		p.mu.Unlock()
		p.op.Unlock()
		return nil
	}
	p.outputCfg = cfg
	reopen := false
	live := p.state.Live
	trackID := p.state.TrackID
	quality := ""
	paused := p.state.Status == "paused"
	pos := p.state.Position
	if p.job != nil && p.job.reopenable &&
		(p.state.Status == "playing" || p.state.Status == "paused" || p.state.Status == "buffering") {
		reopen = true
		quality = p.job.quality
		if p.job.sink != nil {
			pos = p.job.offset + int64(math.Max(0, p.job.sink.Position())*1000)
			if p.state.Duration > 0 && pos >= p.state.Duration {
				pos = max(int64(0), p.state.Duration-1000)
			}
		}
	}
	p.mu.Unlock()
	if !reopen || trackID == "" {
		p.op.Unlock()
		return nil
	}
	if live {
		p.playRequest++
		request := p.playRequest
		p.op.Unlock()
		return p.startRadio(ctx, trackID, request, paused)
	}
	defer p.op.Unlock()
	if quality == "" {
		return nil
	}
	return p.seekLocked(ctx, pos, quality)
}

// SetEqualizer updates the live parametric EQ configuration without restarting playback.
func (p *Player) SetEqualizer(cfg EQConfig) error {
	clean, err := ValidateEQConfig(cfg)
	if err != nil {
		return err
	}
	clean.version = p.eqVersion.Add(1)
	p.eqConfig.Store(&clean)
	return nil
}

// Equalizer returns a copy of the currently active EQ configuration.
func (p *Player) Equalizer() EQConfig {
	cfg := p.eqConfig.Load()
	if cfg == nil {
		return EQConfig{}
	}
	out := *cfg
	if len(cfg.Bands) > 0 {
		out.Bands = append([]EQBand(nil), cfg.Bands...)
	}
	return out
}

// SetCrossfade updates the crossfade mode (off / auto / manual) without interrupting playback.
func (p *Player) SetCrossfade(cfg CrossfadeConfig) error {
	clean, err := ValidateCrossfadeConfig(cfg)
	if err != nil {
		return err
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.Crossfade() != clean {
		p.state.AutoFadeMs = 0
		p.crossfade.Store(&clean)
	}
	return nil
}

func (p *Player) Crossfade() CrossfadeConfig {
	if cfg := p.crossfade.Load(); cfg != nil {
		return *cfg
	}
	return CrossfadeConfig{Mode: CrossfadeModeOff}
}

func (p *Player) State() State {
	p.mu.Lock()
	defer p.mu.Unlock()
	s := p.state
	outInfo := p.lastOutputInfo
	if p.job != nil {
		if p.job.outputInfo != nil {
			outInfo = p.job.outputInfo
		}
		if p.job.sink != nil {
			if output, ok := p.job.sink.(interface{ Stats() audio.Stats }); ok {
				stats := output.Stats()
				s.OutputStats = &stats
			}
			s.Position = p.job.offset + int64(math.Max(0, p.job.sink.Position())*1000)
			if s.Duration > 0 && s.Position > s.Duration {
				s.Position = s.Duration
			}
		}
	}
	if s.Format != nil {
		var extra []DSPStage
		if stage, ok := p.eqConfig.Load().DSPStage(); ok {
			extra = append(extra, stage)
		}
		s.SignalPath = BuildSignalPath(s.Format, outInfo, s.OutputRate, s.Live, p.targetLUFS.Load(), extra...)
	}
	return s
}

// stopLocked is called with op held; it cancels I/O, discards queued PCM, and
// waits for the old decoder before a new track can use the native key context.
func (p *Player) stopLocked() {
	p.mu.Lock()
	j := p.job
	if j != nil {
		j.cancel()
		if j.sink != nil {
			j.sink.Abort()
		}
	}
	p.mu.Unlock()
	if j != nil {
		select {
		case <-j.done:
		case <-time.After(stopGrace):
			p.mu.Lock()
			keys := p.keys
			p.keys = nil
			p.mu.Unlock()
			if keys != nil {
				keys.Abort()
			}
			<-j.done
		}
	}
	p.mu.Lock()
	if p.job == j {
		p.job = nil
	}
	p.mu.Unlock()
}
func (p *Player) Play(ctx context.Context, id string, position int64, quality string) error {
	return p.PlayWithNext(ctx, id, position, quality, "")
}

func (p *Player) PlayWithNext(ctx context.Context, id string, position int64, quality, nextID string) error {
	p.op.Lock()
	defer p.op.Unlock()
	return p.playLocked(ctx, id, position, quality, nextID, false)
}

func (p *Player) playLocked(ctx context.Context, id string, position int64, quality, nextID string, paused bool) error {
	if !catalogID.MatchString(id) && !catalog.IsLibraryID(id) {
		return errors.New("unsupported")
	}
	if position < 0 {
		return errors.New("invalid position")
	}
	if !SupportsQuality(quality) {
		return errors.New("unsupported quality")
	}
	if nextID == id || !catalogID.MatchString(nextID) {
		nextID = ""
	}
	p.mu.Lock()
	closed := p.closed
	p.mu.Unlock()
	if closed {
		return errors.New("closed")
	}
	resolver := p.config.Resolver
	if resolver == nil {
		if _, e := catalog.LoadTokens(p.config.Native.Profile); e != nil {
			return e
		}
	}
	p.playRequest++
	p.stopLocked()
	child, cancel := context.WithCancel(ctx)
	j := &job{ctx: child, cancel: cancel, done: make(chan struct{}), offset: position, nextID: nextID, quality: quality, reopenable: true}
	p.mu.Lock()
	var ahead *preparedTrack
	if a := p.ahead; a != nil {
		if a.quality != quality || time.Now().After(a.until) {
			p.clearAheadLocked()
		} else if a.id == id && position == 0 {
			ahead, p.ahead = a, nil
		} else if a.id != nextID {
			p.clearAheadLocked()
		}
	}
	p.job = j
	p.lastOutputInfo = nil
	if p.upload != nil && p.upload.id != id {
		p.upload = nil // another song: the file's memory goes back
	}
	p.state = State{Status: "buffering", TrackID: id, Position: position, Volume: p.state.Volume}
	if paused {
		p.state.Status = "paused"
	}
	p.mu.Unlock()
	go p.run(j, resolver, id, quality, ahead)
	return nil
}

func (p *Player) clearAheadLocked() {
	if p.ahead != nil {
		p.ahead.cancel()
		p.ahead = nil
	}
}

func (p *Player) prepareNext(j *job, resolver Resolver, quality string, nearEnd bool, remaining time.Duration) {
	// A cache hit needs no catalog client. Leave the next track to the
	// normal Play path instead of starting a resolver-less prefetch.
	if resolver == nil {
		return
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if j.nextID == "" || p.job != j || j.ctx.Err() != nil {
		return
	}
	account := accountOf(resolver)
	if a := p.ahead; a != nil && a.account == account && time.Until(a.until) > 15*time.Second {
		select {
		case <-a.ready:
			if a.input != nil || !nearEnd {
				return
			}
		default:
			return
		}
	}
	p.prepareLocked(context.WithoutCancel(j.ctx), resolver, j.nextID, quality, aheadFor(remaining))
}

// Prepare buffers one idle track in memory without opening an output device.
func (p *Player) Prepare(ctx context.Context, id, quality string) error {
	if id != "" && (!catalogID.MatchString(id) || !SupportsQuality(quality)) {
		return errors.New("unsupported")
	}
	resolver := p.config.Resolver
	if resolver == nil {
		tokens, err := catalog.LoadTokens(p.config.Native.Profile)
		if err != nil {
			return err
		}
		resolver = catalog.New(tokens)
	}
	p.op.Lock()
	defer p.op.Unlock()
	p.mu.Lock()
	defer p.mu.Unlock()
	// After an error the player is idle too: the next track may be prepared.
	if p.closed || p.state.Status != "idle" && p.state.Status != "ended" && p.state.Status != "error" {
		return nil
	}
	if p.keys == nil && p.keyStartup == nil {
		p.beginKeysLocked()
	}
	if id == "" {
		return nil
	}
	if a := p.ahead; a != nil && a.id == id && a.quality == quality &&
		a.account == accountOf(resolver) && time.Until(a.until) > 15*time.Second {
		return nil
	}
	p.prepareLocked(ctx, resolver, id, quality, 2*time.Minute)
	return nil
}

func (p *Player) prepareLocked(parent context.Context, resolver Resolver, id, quality string, keep time.Duration) {
	p.clearAheadLocked()
	ctx, cancel := context.WithTimeout(parent, 10*time.Second)
	a := &preparedTrack{id: id, quality: quality, account: accountOf(resolver), until: time.Now().Add(keep), cancel: cancel, ready: make(chan struct{})}
	p.ahead = a
	go func() {
		defer close(a.ready)
		defer cancel()
		plan, err := p.resolve(ctx, resolver, a.id, a.quality)
		if err == nil && ctx.Err() == nil {
			a.duration = plan.DurationMs
			if a.input, err = stream.Prepare(ctx, plan, 0, 8<<20); err != nil && ctx.Err() == nil {
				p.forgetPlan(resolver, a.id, a.quality)
			}
		}
	}()
}

// uploadedSong is the file of an uploaded song from start seconds, downloaded once.
func (p *Player) uploadedSong(ctx context.Context, resolver Resolver, id string, start float64) (*stream.Upload, int64, error) {
	account := accountOf(resolver)
	p.mu.Lock()
	kept := p.upload
	if kept != nil && (kept.id != id || kept.account != account) {
		kept, p.upload = nil, nil
	}
	p.mu.Unlock()
	if kept != nil {
		file, err := kept.file.At(start)
		return file, kept.duration, err
	}
	files, ok := resolver.(uploader)
	if !ok {
		return nil, 0, errors.New("uploaded songs are not supported")
	}
	where, err := files.Upload(ctx, id)
	if err != nil {
		return nil, 0, err
	}
	file, err := stream.PrepareUpload(ctx, where.URL, where.Extension, start)
	if err != nil {
		return nil, 0, err
	}
	p.mu.Lock()
	// A download that a newer song has replaced must not take that song's place.
	if ctx.Err() == nil {
		p.upload = &downloadedUpload{id, account, where.DurationMs, file}
	}
	p.mu.Unlock()
	return file, where.DurationMs, nil
}

func (p *Player) offlineStore() *stream.OfflineStore {
	return stream.NewOfflineStore(p.config.Native.Profile)
}

// Keep upload buffers private, but do not start a second SDK on the same
// profile. The two streams share the session one segment at a time.
func (p *Player) DownloadTrack(ctx context.Context, id, quality string, maxBytes int64) (stream.OfflineEntry, error) {
	worker := New(p.config)
	defer worker.Close()
	return worker.downloadTrack(ctx, p, id, quality, maxBytes)
}

// DownloadErrorCode returns only protocol constants, never paths, URLs or SDK messages.
func DownloadErrorCode(err error) string {
	var pathErr *os.PathError
	var linkErr *os.LinkError
	switch {
	case errors.As(err, &pathErr), errors.As(err, &linkErr):
		return "offlineStorage"
	case err != nil && err.Error() == "invalid":
		return "invalid"
	}
	code := classify(err)
	if code == "unavailable" {
		return "offlineSource"
	}
	return code
}

func (p *Player) downloadTrack(ctx context.Context, owner *Player, id, quality string, maxBytes int64) (result stream.OfflineEntry, failure error) {
	stage := "validate"
	start := time.Now()
	defer func() {
		if failure != nil && !errors.Is(failure, context.Canceled) {
			fmt.Fprintf(os.Stderr, "offline stage=%s code=%s elapsed_ms=%d\n", stage, DownloadErrorCode(failure), time.Since(start).Milliseconds())
		}
	}()
	if !catalogID.MatchString(id) && !catalog.IsLibraryID(id) {
		return stream.OfflineEntry{}, errors.New("invalid")
	}
	if quality == "" {
		quality = "lossless"
	}
	if !SupportsQuality(quality) {
		return stream.OfflineEntry{}, errors.New("unsupported")
	}
	store := p.offlineStore()
	if store == nil {
		return stream.OfflineEntry{}, errors.New("unavailable")
	}
	var keys Keys
	var err error
	resolver := p.config.Resolver
	if resolver == nil {
		stage = "session"
		if !catalog.IsLibraryID(id) {
			keys, err = owner.openKeys(ctx)
			if err != nil {
				return stream.OfflineEntry{}, err
			}
		}
		tokens, err := catalog.LoadTokens(p.config.Native.Profile)
		if err != nil {
			return stream.OfflineEntry{}, err
		}
		resolver = catalog.New(tokens)
	}
	var input decoding
	var duration int64
	stage = "resolve"
	if catalog.IsLibraryID(id) {
		ready, dur, err := p.uploadedSong(ctx, resolver, id, 0)
		if err != nil {
			return stream.OfflineEntry{}, err
		}
		input, duration = ready, dur
	} else {
		plan, err := p.resolve(ctx, resolver, id, quality)
		if err != nil {
			return stream.OfflineEntry{}, err
		}
		duration = plan.DurationMs
		stage = "prepare"
		ready, err := stream.Prepare(ctx, plan, 0, 0)
		if err != nil {
			return stream.OfflineEntry{}, err
		}
		owner.decoder.Schedule(ready, true)
		input = ready
		if keys == nil {
			stage = "session"
			keys, err = owner.openKeys(ctx)
			if err != nil {
				return stream.OfflineEntry{}, err
			}
		}
	}
	stage = "cache"
	entry, err := store.Save(ctx, id, quality, duration, func(onFmt func(codec.Format) error, onPCM func([]byte) error) error {
		stage = "decode"
		if err := input.Decode(ctx, keys, onFmt, onPCM); err != nil {
			return err
		}
		stage = "save"
		return nil
	})
	if err != nil {
		return stream.OfflineEntry{}, err
	}
	if maxBytes > 0 {
		store.EnforceLimit(maxBytes)
	}
	return entry, nil
}

func (p *Player) DeleteOfflineTrack(id string) error {
	store := p.offlineStore()
	if store == nil {
		return nil
	}
	return store.Delete(id)
}

func (p *Player) ClearOfflineCache() error {
	store := p.offlineStore()
	if store == nil {
		return nil
	}
	return store.Clear()
}

func (p *Player) OfflineStats() stream.OfflineStats {
	store := p.offlineStore()
	if store == nil {
		return stream.OfflineStats{Entries: []stream.OfflineEntry{}}
	}
	return store.Stats()
}

func (p *Player) run(j *job, resolver Resolver, id, quality string, ahead *preparedTrack) {
	defer close(j.done)
	var keys Keys
	var err error
	var input decoding
	var duration int64
	offline := false
	// Play directly from the encrypted offline cache when available (works with no network).
	if store := p.offlineStore(); store != nil && store.Has(id) {
		if cached, dur, openErr := store.Open(id, float64(j.offset)/1000); openErr == nil {
			input, duration, offline = cached, dur, true
			if ahead != nil {
				ahead.cancel()
			}
		}
	}
	uploaded := catalog.IsLibraryID(id)
	// Resuming the native SDK refreshes cached API tokens before catalog access.
	if !offline && p.config.Resolver == nil {
		keys, err = p.openKeys(j.ctx)
		if err == nil {
			var tokens catalog.Tokens
			tokens, err = catalog.LoadTokens(p.config.Native.Profile)
			if err == nil {
				resolver = catalog.New(tokens)
			}
		}
	}
	if !offline && err == nil && ahead != nil && ahead.account == accountOf(resolver) {
		// A preparation still under way is the same work a fresh start would do again;
		// it ends within its own timeout, so wait for it rather than download twice.
		select {
		case <-ahead.ready:
			if time.Now().Before(ahead.until) {
				if ahead.input != nil {
					input, duration = ahead.input, ahead.duration
				}
			}
		case <-j.ctx.Done():
		}
	}
	if !offline && ahead != nil {
		ahead.cancel()
	}
	if !offline && err == nil && uploaded && j.ctx.Err() == nil {
		var ready *stream.Upload
		if ready, duration, err = p.uploadedSong(j.ctx, resolver, id, float64(j.offset)/1000); err == nil {
			input = ready
		}
	}
	if !offline && err == nil && input == nil && j.ctx.Err() == nil {
		var plan catalog.Plan
		plan, err = p.resolve(j.ctx, resolver, id, quality)
		if err == nil {
			duration = plan.DurationMs
			var ready *stream.Prepared
			if ready, err = stream.Prepare(j.ctx, plan, float64(j.offset)/1000, 0); err == nil {
				input = ready
			}
			if err != nil && j.ctx.Err() == nil {
				p.forgetPlan(resolver, id, quality)
			}
		}
	}
	if !offline && err == nil && !uploaded && keys == nil && j.ctx.Err() == nil {
		keys, err = p.openKeys(j.ctx)
	}
	if prepared, ok := input.(*stream.Prepared); ok && prepared != nil {
		p.decoder.Schedule(prepared, false)
	}
	var format codec.Format
	if err == nil && j.ctx.Err() == nil {
		p.mu.Lock()
		p.state.Duration = duration
		p.mu.Unlock()
		startedAhead, checkedEnd := false, false
		var callbackErr error
		var pipeline *audioPipeline
		var fadeAnalyzer *AutoCrossfadeAnalyzer
		var analyzed *CrossfadeConfig
		err = input.Decode(j.ctx, keys, func(f codec.Format) error {
			if !offline && !uploaded && (quality == "aac") != (f.Codec == "aac") {
				callbackErr = errors.New("selected quality does not match the audio codec")
				return callbackErr
			}
			format = f
			pipeline = newAudioPipeline(f, p.config.Native.Profile, id, quality, j.offset == 0, true)
			scale := math.Pow(2, float64(max(f.Bits, 16)-1))
			fadeAnalyzer = newAutoCrossfadeAnalyzer(int(f.SampleRate), int(max(f.Bits/8, 2)), int(max(f.Channels, 1)), scale)
			callbackErr = p.openOutput(j, f)
			return callbackErr
		}, func(pcm []byte) error {
			cfg := p.crossfade.Load()
			if fadeAnalyzer != nil && cfg != nil && cfg.Mode == CrossfadeModeAuto {
				if cfg != analyzed {
					fadeAnalyzer.Reset()
					analyzed = cfg
				}
				fadeAnalyzer.Measure(pcm)
				rec := fadeAnalyzer.RecommendedFadeMs(duration, 0)
				p.mu.Lock()
				if p.job == j && p.crossfade.Load() == cfg && p.state.Status != "paused" {
					p.state.AutoFadeMs = rec
				}
				p.mu.Unlock()
			}
			if pipeline != nil {
				pcm = pipeline.process(&p.loudness, pcm, p.targetLUFS.Load(), p.eqConfig.Load(), false)
				if len(pcm) == 0 {
					return nil
				}
			}
			if callbackErr = p.writeOutput(j, format, pcm); callbackErr != nil {
				return callbackErr
			}
			if j.nextID != "" && j.frames >= int64(format.SampleRate)/2 {
				played := j.offset + j.frames*1000/int64(format.SampleRate)
				nearEnd := duration > 0 && played >= duration-10000
				if !startedAhead || nearEnd && !checkedEnd {
					p.prepareNext(j, resolver, quality, nearEnd, time.Duration(max(duration-played, 0))*time.Millisecond)
					startedAhead = true
					checkedEnd = nearEnd
				}
			}
			return nil
		})
		if pipeline != nil && err == nil && j.ctx.Err() == nil {
			if tail := pipeline.process(&p.loudness, nil, p.targetLUFS.Load(), p.eqConfig.Load(), true); len(tail) != 0 {
				callbackErr = p.writeOutput(j, format, tail)
				err = callbackErr
			}
			if err == nil && j.ctx.Err() == nil && pipeline.level != nil {
				p.loudness.remember(p.config.Native.Profile, pipeline.level)
			}
		}
		if err != nil && j.ctx.Err() == nil && (callbackErr == nil || !errors.Is(err, callbackErr)) {
			// The download or the decryption failed: the plan may be stale, and the helper
			// may be what failed.
			p.forgetPlan(resolver, id, quality)
			j.keysSuspect = true
		}
	}
	if err == nil && j.sink != nil {
		if starter, ok := j.sink.(interface{ Start() error }); ok {
			err = starter.Start()
		}
	}
	if err == nil && j.sink != nil {
		// Drain under normal playback controls; Pause/Seek/Stop remain responsive. A device
		// that stops consuming (unplugged, driver stall) would otherwise leave the track
		// "playing" at a frozen position forever.
		last, moved := j.sink.Position(), time.Now()
		for j.ctx.Err() == nil && j.sink.Position()+0.002 < float64(j.frames)/float64(format.SampleRate) {
			select {
			case <-j.ctx.Done():
			case <-time.After(10 * time.Millisecond):
			}
			if position := j.sink.Position(); position != last || p.paused() {
				last, moved = position, time.Now()
			} else if time.Since(moved) > 5*time.Second {
				err = errors.New("audio output stalled")
				break
			}
		}
	}
	p.finishJob(j, err)
}

func (p *Player) openOutput(j *job, f codec.Format) error {
	if err := j.ctx.Err(); err != nil {
		return err
	}
	// Opening a Windows device may block. State, Stop and volume changes
	// must still reach the player while the driver is working.
	p.mu.Lock()
	volume := p.state.Volume
	outputCfg := p.outputCfg
	p.mu.Unlock()
	var sink Output
	var err error
	if p.config.OpenOutputWithConfig != nil {
		sink, err = p.config.OpenOutputWithConfig(f, float32(volume/100), outputCfg)
	} else if p.config.OpenOutput != nil {
		sink, err = p.config.OpenOutput(f, float32(volume/100))
	} else {
		// A failed device returns a nil *audio.Sink; stored in the interface it would not
		// compare equal to nil, and Stats/Position on it would crash the core.
		var device *audio.Sink
		if device, err = audio.NewWithConfig(f.SampleRate, f.Channels, f.Bits, float32(volume/100), outputCfg); err == nil && device != nil {
			sink = device
		}
	}
	if err != nil {
		return err
	}
	if sink == nil {
		return errors.New("audio output unavailable")
	}
	rate := audio.HardwareRate()
	var outInfo audio.OutputInfo
	if provider, ok := sink.(interface{ Info() audio.OutputInfo }); ok {
		outInfo = provider.Info()
		if outInfo.SampleRate > 0 {
			rate = float64(outInfo.SampleRate)
		}
	} else {
		mode := "shared"
		if outputCfg.Exclusive {
			mode = "exclusive"
		}
		outInfo = audio.OutputInfo{
			DeviceID:   outputCfg.Normalize().DeviceID,
			DeviceName: "System Audio Output",
			Mode:       mode,
			SampleRate: uint32(math.Round(max(0, rate))),
			Bits:       f.Bits,
			Channels:   f.Channels,
		}
	}
	p.mu.Lock()
	if j.ctx.Err() != nil || p.job != j {
		p.mu.Unlock()
		sink.Abort()
		sink.Close()
		return context.Canceled
	}
	defer p.mu.Unlock()
	j.sink = sink
	infoCopy := outInfo
	j.outputInfo = &infoCopy
	p.lastOutputInfo = &infoCopy
	p.state.Format = &f
	p.state.OutputRate = rate
	if volume != p.state.Volume {
		if err := sink.Volume(float32(p.state.Volume / 100)); err != nil {
			return err
		}
	}
	if p.state.Status == "paused" {
		return j.sink.Pause(true)
	}
	return nil
}

func (p *Player) writeOutput(j *job, format codec.Format, pcm []byte) error {
	if err := j.ctx.Err(); err != nil {
		return err
	}
	if err := j.sink.Write(pcm); err != nil {
		return err
	}
	p.mu.Lock()
	j.frames += int64(len(pcm)) / (int64(format.Channels) * int64(format.Bits/8))
	if j.frames > 0 && p.state.Status == "buffering" {
		p.state.Status = "playing"
	}
	p.mu.Unlock()
	return nil
}

func (p *Player) finishJob(j *job, err error) {
	p.mu.Lock()
	sink := j.sink
	if sink != nil {
		if output, ok := sink.(interface{ Stats() audio.Stats }); ok {
			stats := output.Stats()
			p.state.OutputStats = &stats
		}
		j.sink = nil
	}
	var discard Keys
	if j.ctx.Err() == nil {
		if err != nil {
			p.clearAheadLocked()
			p.state.Status = "error"
			p.state.Error = classify(err)
			// Only fixed codes may reach stderr. Even a short error can contain credentials.
			fmt.Fprintf(os.Stderr, "playback failed: %s\n", p.state.Error)
			if !p.state.Live && j.keysSuspect && p.keys != nil {
				discard = p.keys
				p.keys = nil
			}
		} else {
			p.state.Status = "ended"
			p.state.Position = p.state.Duration
		}
	}
	p.mu.Unlock()
	// Detached from the state above, still owned by this job until done closes.
	if sink != nil {
		if j.ctx.Err() != nil || err != nil {
			sink.Abort()
		}
		sink.Close()
	}
	if discard != nil {
		discard.Close()
	}
}
func (p *Player) paused() bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.state.Status == "paused"
}

func classify(err error) string {
	if err == nil {
		return ""
	}
	msg := err.Error()
	switch msg {
	case "signIn":
		return "signIn"
	case "sessionRefresh":
		return "sessionRefresh"
	case "media range status 429":
		return "rateLimited"
	case "catalog unavailable":
		return "serverUnavailable"
	case "network unavailable",
		"media network unavailable",
		"media read failed",
		"media range length mismatch",
		"media range offset mismatch",
		"invalid media redirect",
		"invalid redirect",
		"redirect limit",
		"broadcast network unavailable",
		"media range status 408",
		"response too large",
		"invalid catalog response":
		return "network"
	case "audio output unavailable",
		"audio output stalled",
		"audio start failed",
		"native PCM device unavailable",
		"CoreAudio PCM queue unavailable":
		return "audioOutput"
	case "unsupported",
		"unsupported quality",
		"requested ALAC quality unavailable",
		"256 kbps AAC unavailable for this track",
		"requested audio unavailable for this track",
		"selected quality does not match the audio codec",
		"AAC decoder was not included in this build":
		return "unsupported"
	case "native FairPlay key unavailable",
		"unsupported native key format":
		return "drm"
	case "invalid master playlist",
		"empty media playlist",
		"empty broadcast segment",
		"changing audio format unsupported",
		"decoded frames differ from sample duration",
		"audio track metadata missing",
		"one audio track required",
		"audio configuration missing",
		"audio data without metadata",
		"fragment track metadata missing",
		"invalid media byte range",
		"explicit media byte range required",
		"invalid media duration",
		"invalid sample description index",
		"invalid subsample bounds",
		"incomplete subsample table":
		return "decode"
	}
	switch {
	case strings.HasPrefix(msg, "media range status 5"):
		return "serverUnavailable"
	case strings.HasPrefix(msg, "media range status "):
		return "network"
	case strings.HasPrefix(msg, "PCM "):
		return "audioOutput"
	case strings.HasPrefix(msg, "unsupported track"):
		return "unsupported"
	case strings.HasPrefix(msg, "native ") || strings.Contains(msg, "encryption"):
		return "drm"
	case strings.HasPrefix(msg, "ALAC ") ||
		strings.HasPrefix(msg, "AAC ") ||
		strings.HasPrefix(msg, "unsupported AAC") ||
		strings.HasPrefix(msg, "broadcast "):
		return "decode"
	case errors.Is(err, context.DeadlineExceeded):
		return "network"
	default:
		return "unavailable"
	}
}
func (p *Player) Pause(paused bool) error {
	p.op.Lock()
	defer p.op.Unlock()
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.job == nil || p.state.Status == "ended" || p.state.Status == "error" {
		return nil
	}
	if p.job.sink != nil {
		if err := p.job.sink.Pause(paused); err != nil {
			return err
		}
	}
	if paused {
		if cfg := p.crossfade.Load(); cfg != nil && cfg.Mode == CrossfadeModeAuto {
			// Invalidate measurements already in flight on the decoder goroutine.
			next := *cfg
			p.crossfade.Store(&next)
			p.state.AutoFadeMs = 0
		}
		p.state.Status = "paused"
	} else if p.job.frames == 0 {
		p.state.Status = "buffering"
	} else {
		p.state.Status = "playing"
	}
	return nil
}
func (p *Player) Volume(percent float64) error {
	if math.IsNaN(percent) || math.IsInf(percent, 0) || percent < 0 || percent > 100 {
		return errors.New("invalid volume")
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.job != nil && p.job.sink != nil {
		if err := p.job.sink.Volume(float32(percent / 100)); err != nil {
			return err
		}
	}
	p.state.Volume = percent
	return nil
}
func (p *Player) Seek(ctx context.Context, ms int64, quality string) error {
	p.op.Lock()
	defer p.op.Unlock()
	return p.seekLocked(ctx, ms, quality)
}

func (p *Player) seekLocked(ctx context.Context, ms int64, quality string) error {
	s := p.State()
	if s.TrackID == "" {
		return nil
	}
	if s.Live {
		return errors.New("unsupported")
	}
	if s.Duration > 0 && ms >= s.Duration {
		return errors.New("invalid position")
	}
	p.mu.Lock()
	nextID := ""
	if p.job != nil && p.state.TrackID == s.TrackID {
		nextID = p.job.nextID
	}
	p.mu.Unlock()
	return p.playLocked(ctx, s.TrackID, ms, quality, nextID, s.Status == "paused")
}
func (p *Player) Stop() {
	p.op.Lock()
	defer p.op.Unlock()
	p.playRequest++
	p.stopLocked()
	p.mu.Lock()
	p.clearAheadLocked()
	p.radio = nil
	p.upload = nil
	p.lastOutputInfo = nil
	p.state = State{Status: "idle", Volume: p.state.Volume}
	p.mu.Unlock()
}
func (p *Player) Release() { p.release(false) }
func (p *Player) Close()   { p.release(true) }
func (p *Player) release(closed bool) {
	p.op.Lock()
	defer p.op.Unlock()
	p.playRequest++
	p.stopLocked()
	p.mu.Lock()
	p.clearAheadLocked()
	p.radio = nil
	p.closed = closed
	p.loudness = loudnessCache{}
	p.upload = nil
	p.lastOutputInfo = nil
	p.state = State{Status: "idle", Volume: p.state.Volume}
	keys := p.keys
	startup := p.keyStartup
	p.keys = nil
	p.keyStartup = nil
	p.mu.Unlock()
	if startup != nil {
		startup.cancel()
		<-startup.done
	}
	if keys != nil {
		keys.Close()
	}
}

func (p *Player) openKeys(ctx context.Context) (Keys, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	p.mu.Lock()
	if p.closed {
		p.mu.Unlock()
		return nil, errors.New("closed")
	}
	if keys := p.keys; keys != nil {
		p.mu.Unlock()
		return keys, nil
	}
	startup := p.keyStartup
	if startup == nil {
		startup = p.beginKeysLocked()
	}
	p.mu.Unlock()
	select {
	case <-startup.done:
		return startup.keys, startup.err
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func (p *Player) beginKeysLocked() *keyStartup {
	ctx, cancel := context.WithCancel(context.Background())
	startup := &keyStartup{done: make(chan struct{}), cancel: cancel}
	p.keyStartup = startup
	go func() {
		defer close(startup.done)
		var keys Keys
		var err error
		if p.config.OpenKeys != nil {
			keys, err = p.config.OpenKeys()
		} else {
			// The helper's own startup allows 40 s; a cold start under an antivirus scan can
			// take longer than 20 s and would otherwise start over from scratch every time.
			timeout := time.AfterFunc(40*time.Second, cancel)
			session, startupErr := native.StartContext(ctx, p.config.Native)
			timeout.Stop()
			err = startupErr
			if session != nil {
				keys = session
			}
			if err != nil && err.Error() == "native initialization failed: account_tokens/native_tokens_unavailable" {
				err = errors.New("sessionRefresh")
			}
		}
		p.mu.Lock()
		if p.keyStartup == startup && !p.closed {
			p.keyStartup = nil
			if err == nil && ctx.Err() == nil {
				startup.keys = keys
				p.keys = keys
				p.mu.Unlock()
				return
			}
		}
		p.mu.Unlock()
		cancel()
		if keys != nil {
			keys.Close()
		}
		if err == nil {
			err = context.Canceled
		}
		startup.err = err
	}()
	return startup
}
