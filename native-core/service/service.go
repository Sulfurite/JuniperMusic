// Package service exposes a versioned JSON Lines interface over private stdio.
package service

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"github.com/InkCitrus/apple-music-native-core/audio"
	"github.com/InkCitrus/apple-music-native-core/auth"
	"github.com/InkCitrus/apple-music-native-core/automix"
	"github.com/InkCitrus/apple-music-native-core/catalog"
	"github.com/InkCitrus/apple-music-native-core/codec"
	"github.com/InkCitrus/apple-music-native-core/native"
	"github.com/InkCitrus/apple-music-native-core/player"
	"io"
	"os"
	"path/filepath"
	"sync"
	"time"
)

const ProtocolVersion = 1
const Version = "0.2.0"

type Config struct {
	Native native.Config
	Setup  func(context.Context) error
	Prompt auth.Prompt
}
type Request struct {
	ID     int64           `json:"id"`
	Method string          `json:"method"`
	Params json.RawMessage `json:"params"`
}
type response struct {
	ID     int64  `json:"id"`
	OK     bool   `json:"ok"`
	Result any    `json:"result,omitempty"`
	Error  *fault `json:"error,omitempty"`
}
type fault struct {
	Code    string `json:"code"`
	Message string `json:"message"`
}
type Server struct {
	config         Config
	player         *player.Player
	writer         io.Writer
	writeMu        sync.Mutex
	authMu         sync.Mutex
	authenticating bool
	download       *downloadJob // protected by authMu
	embedded       *embeddedPrompt
	quality        string
	mu             sync.Mutex
}

type downloadJob struct {
	cancel context.CancelFunc
	done   chan struct{}
}

// Hold authMu only while admitting the job. The exclusive profile operations
// below cancel and join it before modifying the profile. Playback need not wait.
func (s *Server) startDownload(ctx context.Context) (context.Context, func(), error) {
	s.authMu.Lock()
	defer s.authMu.Unlock()
	if s.authenticating {
		return nil, nil, errors.New("busy")
	}
	if s.download != nil {
		select {
		case <-s.download.done:
		default:
			return nil, nil, errors.New("busy")
		}
	}
	ctx, cancel := context.WithTimeout(ctx, 5*time.Minute)
	job := &downloadJob{cancel: cancel, done: make(chan struct{})}
	s.download = job
	return ctx, func() {
		cancel()
		close(job.done)
	}, nil
}

func (s *Server) cancelDownloadLocked() {
	if job := s.download; job != nil {
		job.cancel()
		<-job.done
		s.download = nil
	}
}

func New(c Config) *Server {
	if c.Prompt == nil {
		c.Prompt = auth.SystemPrompt{}
	}
	return &Server{config: c, player: player.New(player.Config{Native: c.Native}), quality: "hires"}
}
func (s *Server) emit(r response) {
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	json.NewEncoder(s.writer).Encode(r)
}

// Serve closes all owned processes when stdin closes. It listens on no sockets.
func (s *Server) Serve(ctx context.Context, in io.Reader, out io.Writer) error {
	s.writer = out
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	defer s.player.Close()
	scanner := bufio.NewScanner(in)
	scanner.Buffer(make([]byte, 4096), 65536)
	var jobs sync.WaitGroup
	// A stalled helper must not retain an unbounded number of requests.
	// Keep a separate allowance for transport and prompt cancellation.
	regular := make(chan struct{}, 64)
	controls := make(chan struct{}, 8)
	for scanner.Scan() {
		var r Request
		decodeErr := json.Unmarshal(scanner.Bytes(), &r)
		clear(scanner.Bytes())
		if decodeErr != nil || r.ID <= 0 {
			clear(r.Params)
			s.emit(response{ID: r.ID, OK: false, Error: &fault{"invalid", "Invalid request"}})
			continue
		}
		if r.Method == "close" {
			clear(r.Params)
			cancel()
			s.emit(response{ID: r.ID, OK: true, Result: true})
			break
		}
		var reserve chan struct{}
		switch r.Method {
		case "stop", "state", "pause", "resume", "authCancel", "authStatus", "authSubmit":
			reserve = controls
		}
		slots := regular
		select {
		case regular <- struct{}{}:
		case reserve <- struct{}{}:
			slots = reserve
		default:
			clear(r.Params)
			s.emit(response{ID: r.ID, Error: &fault{"busy", "Too many pending requests"}})
			continue
		}
		jobs.Add(1)
		go func(r Request) {
			defer jobs.Done()
			defer func() { <-slots }()
			defer clear(r.Params)
			v, e := s.Call(ctx, r)
			reply := response{ID: r.ID, OK: e == nil, Result: v}
			if e != nil {
				code := "unavailable"
				switch e.Error() {
				case "signIn", "unsupported", "setup", "busy", "invalid":
					code = e.Error()
				default:
					if r.Method == "downloadTrack" {
						code = player.DownloadErrorCode(e)
					}
				}
				reply.Result = nil
				reply.Error = &fault{code, message(code)}
			}
			s.emit(reply)
		}(r)
	}
	cancel()
	jobs.Wait()
	return scanner.Err()
}
func message(code string) string {
	switch code {
	case "signIn":
		return "Sign in using the native account window"
	case "setup":
		return "Install or repair the native runtime"
	case "unsupported":
		return "This track, quality or platform is not supported"
	case "busy":
		return "Native authorization is already in progress"
	case "invalid":
		return "Invalid request"
	}
	return "Native operation failed"
}
func (s *Server) Call(ctx context.Context, r Request) (any, error) {
	switch r.Method {
	case "authStatus", "authSubmit", "authCancel":
		s.authMu.Lock()
		defer s.authMu.Unlock()
		prompt := s.embedded
		if r.Method == "authStatus" {
			stage := "idle"
			if prompt != nil {
				stage = prompt.status()
			}
			return map[string]string{"stage": stage}, nil
		}
		if prompt == nil {
			if r.Method == "authCancel" {
				return true, nil
			}
			return nil, errors.New("invalid")
		}
		if r.Method == "authCancel" {
			prompt.cancel()
			return true, nil
		}
		return true, prompt.submit(r.Params)
	}
	var p struct {
		player.Entries
		Attempt     uint64
		Side        int
		Timing      automix.Timing
		TrackID     string   `json:"trackId"`
		NextTrackID string   `json:"nextTrackId"`
		StationID   string   `json:"stationId"`
		Position    int64    `json:"position"`
		Percent     *float64 `json:"percent"`
		Mode        string   `json:"mode"`
		Seconds     int      `json:"seconds"`
		Quality     string   `json:"quality"`
		MaxBytes    int64    `json:"maxBytes"`
		DeviceID    string   `json:"deviceId"`
		Current     bool     `json:"current"`
		Exclusive   bool     `json:"exclusive"`
		Enabled     bool     `json:"enabled"`
		Night       bool     `json:"night"`
		PreampDB    float64  `json:"preampDb"`
		Bands       []struct {
			Enabled *bool   `json:"enabled"`
			Type    string  `json:"type"`
			Freq    float64 `json:"freq"`
			GainDB  float64 `json:"gainDb"`
			Q       float64 `json:"q"`
		} `json:"bands"`
	}
	if len(r.Params) > 0 && json.Unmarshal(r.Params, &p) != nil {
		return nil, errors.New("invalid")
	}
	switch r.Method {
	case "hello":
		formats := []string{"alac"}
		if codec.HasAAC {
			formats = append(formats, "aac")
		}
		devs := audio.Devices()
		deviceIDs := make([]string, 0, len(devs))
		for _, d := range devs {
			deviceIDs = append(deviceIDs, d.ID)
		}
		return map[string]any{
			"protocol":         ProtocolVersion,
			"version":          Version,
			"formats":          formats,
			"liveRadio":        codec.HasAAC,
			"embeddedAuth":     true,
			"prepareTrack":     true,
			"normalization":    true,
			"deviceSelection":  true,
			"exclusiveMode":    true,
			"equalizer":        true,
			"offlineCache":     true,
			"autoCrossfade":    true,
			"twoDeck":          true,
			"vocalTimings":     true,
			"queueEntries":     true,
			"deviceManagement": true,
			"devices":          deviceIDs,
		}, nil
	case "doctor":
		_, he := os.Stat(s.config.Native.Helper)
		_, te := catalog.LoadTokens(s.config.Native.Profile)
		return map[string]any{"helperPresent": he == nil, "sessionPresent": te == nil}, nil
	case "state":
		return s.player.State(), nil
	case "devices":
		return audio.Devices(), nil
	case "outputConfig", "setOutput":
		return true, s.player.SetOutputConfig(ctx, audio.OutputConfig{
			DeviceID:  p.DeviceID,
			Exclusive: p.Exclusive,
		})
	case "prepareRadio":
		return true, s.player.PrepareRadio(ctx, p.StationID)
	case "playRadio":
		err := s.player.PlayRadio(ctx, p.StationID)
		return s.player.State(), err
	case "prepareTrack":
		s.authMu.Lock()
		defer s.authMu.Unlock()
		if s.authenticating {
			return nil, errors.New("busy")
		}
		return true, s.player.Prepare(ctx, p.TrackID, p.Quality)
	case "play", "seek":
		s.authMu.Lock()
		defer s.authMu.Unlock()
		if s.authenticating {
			return nil, errors.New("busy")
		}
		s.mu.Lock()
		q := s.quality
		s.mu.Unlock()
		if p.Quality != "" {
			q = p.Quality
		}
		var e error
		if r.Method == "play" {
			e = s.player.PlayEntries(ctx, p.TrackID, p.Position, q, p.NextTrackID, p.Entries)
		} else {
			e = s.player.Seek(ctx, p.Position, q)
		}
		return s.player.State(), e
	case "vocalTiming":
		return s.player.VocalTiming(p.Attempt, p.Side, p.Timing), nil
	case "setNext":
		return true, s.player.SetNextEntry(p.TrackID, p.NextTrackID, p.Entries)
	case "pause":
		return true, s.player.Pause(true)
	case "resume":
		return true, s.player.Pause(false)
	case "volume":
		if p.Percent == nil {
			return nil, errors.New("invalid")
		}
		return true, s.player.Volume(*p.Percent)
	case "normalization":
		return true, s.player.Normalization(p.Mode)
	case "crossfade":
		return true, s.player.SetCrossfade(player.CrossfadeConfig{
			Mode:    p.Mode,
			Seconds: p.Seconds,
		})
	case "currentDevice":
		return auth.CurrentMachine(s.config.Native.Profile), nil
	case "deauthorizeDevice":
		s.authMu.Lock()
		defer s.authMu.Unlock()
		if s.authenticating {
			return nil, errors.New("busy")
		}
		if p.Current {
			s.cancelDownloadLocked()
			s.player.Release()
			return true, auth.DeauthorizeCurrent(s.config.Native.Profile)
		}
		return true, nil
	case "equalizer":
		bands := make([]player.EQBand, len(p.Bands))
		for i, b := range p.Bands {
			enabled := true
			if b.Enabled != nil {
				enabled = *b.Enabled
			}
			bands[i] = player.EQBand{
				Enabled: enabled,
				Type:    player.EQFilterType(b.Type),
				Freq:    b.Freq,
				GainDB:  b.GainDB,
				Q:       b.Q,
			}
		}
		return true, s.player.SetEqualizer(player.EQConfig{
			Night:    p.Night,
			Enabled:  p.Enabled,
			PreampDB: p.PreampDB,
			Bands:    bands,
		})
	case "stop":
		s.player.Stop()
		return true, nil
	case "downloadTrack":
		ctx, finish, err := s.startDownload(ctx)
		if err != nil {
			return nil, err
		}
		defer finish()
		s.mu.Lock()
		q := s.quality
		s.mu.Unlock()
		if p.Quality != "" {
			q = p.Quality
		}
		return s.player.DownloadTrack(ctx, p.TrackID, q, p.MaxBytes)
	case "deleteOfflineTrack":
		return true, s.player.DeleteOfflineTrack(p.TrackID)
	case "cancelDownload":
		s.authMu.Lock()
		defer s.authMu.Unlock()
		s.cancelDownloadLocked()
		return true, nil
	case "clearOfflineCache":
		s.authMu.Lock()
		defer s.authMu.Unlock()
		if s.authenticating {
			return nil, errors.New("busy")
		}
		s.cancelDownloadLocked()
		return true, s.player.ClearOfflineCache()
	case "offlineStats":
		return s.player.OfflineStats(), nil
	case "quality":
		if !player.SupportsQuality(p.Quality) {
			return nil, errors.New("unsupported")
		}
		s.mu.Lock()
		s.quality = p.Quality
		s.mu.Unlock()
		return true, nil
	case "setup":
		s.authMu.Lock()
		defer s.authMu.Unlock()
		if s.authenticating {
			return nil, errors.New("busy")
		}
		if s.config.Setup == nil {
			return nil, errors.New("setup")
		}
		s.cancelDownloadLocked()
		return true, s.config.Setup(ctx)
	case "auth", "authEmbedded":
		s.authMu.Lock()
		if s.authenticating {
			s.authMu.Unlock()
			return nil, errors.New("busy")
		}
		s.cancelDownloadLocked()
		s.authenticating = true
		prompt := s.config.Prompt
		if r.Method == "authEmbedded" {
			var cancel context.CancelFunc
			ctx, cancel = context.WithCancel(ctx)
			defer cancel()
			s.embedded = &embeddedPrompt{stage: "working", cancel: cancel}
			prompt = s.embedded
		}
		s.authMu.Unlock()
		defer func() {
			s.authMu.Lock()
			s.authenticating = false
			s.embedded = nil
			s.authMu.Unlock()
		}()
		s.player.Release()
		if r.Method == "auth" && s.config.Setup != nil {
			if e := s.config.Setup(ctx); e != nil {
				return nil, errors.New("setup")
			}
		}
		if e := auth.SignIn(ctx, s.config.Native, prompt); e != nil {
			return nil, errors.New("signIn")
		}
		return true, nil
	case "session":
		return catalog.LoadTokens(s.config.Native.Profile)
	case "logout":
		s.authMu.Lock()
		defer s.authMu.Unlock()
		if s.authenticating {
			return nil, errors.New("busy")
		}
		s.cancelDownloadLocked()
		s.player.Release()
		// Profile is a dedicated directory selected by the embedding application.
		if s.config.Native.Profile == "" || filepath.Clean(s.config.Native.Profile) == "." || filepath.Dir(filepath.Clean(s.config.Native.Profile)) == filepath.Clean(s.config.Native.Profile) {
			return nil, errors.New("invalid")
		}
		return true, os.RemoveAll(s.config.Native.Profile)
	default:
		return nil, errors.New("unsupported")
	}
}
