package service

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"github.com/InkCitrus/apple-music-native-core/native"
	"strings"
	"testing"
)

type cancelledPrompt struct{}

func TestBoundedRequestsAndCloseDuringStalledSetup(t *testing.T) {
	// Setup serializes on authMu. Nothing can complete until close cancels
	// the context, so admission is deterministic regardless of scheduling.
	const requests = 512
	s := New(Config{Setup: func(ctx context.Context) error {
		<-ctx.Done()
		return ctx.Err()
	}})
	var input, output bytes.Buffer
	for i := 1; i <= requests; i++ {
		fmt.Fprintf(&input, "{\"id\":%d,\"method\":\"setup\"}\n", i)
	}
	fmt.Fprintf(&input, "{\"id\":%d,\"method\":\"state\"}\n", requests+1)
	fmt.Fprintf(&input, "{\"id\":%d,\"method\":\"close\"}\n", requests+2)
	if err := s.Serve(context.Background(), &input, &output); err != nil {
		t.Fatal(err)
	}
	seen := map[int64]bool{}
	accepted := 0
	for _, line := range bytes.Split(bytes.TrimSpace(output.Bytes()), []byte{'\n'}) {
		var r response
		if err := json.Unmarshal(line, &r); err != nil || r.ID < 1 || r.ID > requests+2 || seen[r.ID] {
			t.Fatalf("invalid or duplicate response %q", line)
		}
		seen[r.ID] = true
		if r.ID > requests {
			if !r.OK {
				t.Fatal("state or close rejected under load")
			}
		} else if r.Error == nil || r.Error.Code != "busy" {
			accepted++
		}
	}
	if len(seen) != requests+2 || accepted != 64 {
		t.Fatalf("responses=%d, outstanding setup jobs=%d, want 64", len(seen), accepted)
	}
}

func (cancelledPrompt) Credentials(context.Context) (string, string, error) {
	return "", "", errors.New("SENSITIVE_ERROR_MUST_NOT_LEAVE_PROMPT")
}
func (cancelledPrompt) Code(context.Context) (string, error) { panic("unexpected code prompt") }
func TestJSONLContractAndSanitizedFailure(t *testing.T) {
	s := New(Config{Native: native.Config{Profile: t.TempDir()}, Prompt: cancelledPrompt{}})
	input := `{"id":1,"method":"hello"}
{"id":2,"method":"volume","params":{"percent":0}}
{"id":3,"method":"state"}
{"id":4,"method":"auth"}
{"id":5,"method":"no-such-method"}
`
	var out bytes.Buffer
	if e := s.Serve(context.Background(), strings.NewReader(input), &out); e != nil {
		t.Fatal(e)
	}
	if strings.Contains(out.String(), "SENSITIVE") {
		t.Fatal("prompt error leaked")
	}
	seen := map[int64]response{}
	for _, line := range strings.Split(strings.TrimSpace(out.String()), "\n") {
		var r response
		if e := json.Unmarshal([]byte(line), &r); e != nil {
			t.Fatal(e)
		}
		seen[r.ID] = r
	}
	if len(seen) != 5 || !seen[1].OK || !seen[2].OK || seen[4].Error.Code != "signIn" || seen[5].Error.Code != "unsupported" {
		t.Fatal(out.String())
	}
}
func TestLogoutRefusesRoot(t *testing.T) {
	s := New(Config{Native: native.Config{Profile: "/"}})
	defer s.player.Close()
	if _, e := s.Call(context.Background(), Request{Method: "logout"}); e == nil {
		t.Fatal("root profile accepted")
	}
}

func TestSongNormalizationProtocol(t *testing.T) {
	s := New(Config{})
	defer s.player.Close()
	ctx := context.Background()
	hello, err := s.Call(ctx, Request{Method: "hello"})
	if err != nil || hello.(map[string]any)["normalization"] != true {
		t.Fatal("normalization capability not advertised")
	}
	if err := s.player.Volume(37); err != nil {
		t.Fatal(err)
	}
	for _, mode := range []string{"normal", "loud", "quiet", "off"} {
		req := Request{Method: "normalization", Params: json.RawMessage(`{"mode":"` + mode + `"}`)}
		if ok, err := s.Call(ctx, req); err != nil || ok != true || s.player.State().Volume != 37 {
			t.Fatalf("mode=%q ok=%v err=%v state=%+v", mode, ok, err, s.player.State())
		}
	}
	for _, params := range []string{`{}`, `{"mode":"max"}`, `{"mode":-14}`} {
		_, err := s.Call(ctx, Request{Method: "normalization", Params: json.RawMessage(params)})
		if err == nil || err.Error() != "invalid" {
			t.Fatalf("params=%s err=%v", params, err)
		}
	}
}

func TestDevicesAndOutputConfigProtocol(t *testing.T) {
	s := New(Config{})
	defer s.player.Close()
	ctx := context.Background()

	hello, err := s.Call(ctx, Request{Method: "hello"})
	if err != nil {
		t.Fatal(err)
	}
	h := hello.(map[string]any)
	if h["deviceSelection"] != true || h["exclusiveMode"] != true {
		t.Fatalf("expected deviceSelection/exclusiveMode capabilities in hello: %+v", h)
	}

	rawDevices, err := s.Call(ctx, Request{Method: "devices"})
	if err != nil {
		t.Fatal(err)
	}
	b, err := json.Marshal(rawDevices)
	if err != nil {
		t.Fatal(err)
	}
	var devs []struct {
		ID      string `json:"id"`
		Name    string `json:"name"`
		Default bool   `json:"default"`
		Active  bool   `json:"active"`
	}
	if err := json.Unmarshal(b, &devs); err != nil {
		t.Fatal(err)
	}
	if len(devs) == 0 || devs[0].ID != "default" || !devs[0].Active {
		t.Fatalf("expected default playback device first, got %+v", devs)
	}

	ok, err := s.Call(ctx, Request{
		Method: "outputConfig",
		Params: json.RawMessage(`{"deviceId":"default","exclusive":true}`),
	})
	if err != nil || ok != true {
		t.Fatalf("outputConfig failed: ok=%v err=%v", ok, err)
	}
	if cfg := s.player.OutputConfig(); cfg.DeviceID != "default" || !cfg.Exclusive {
		t.Fatalf("unexpected player output config: %+v", cfg)
	}
	if _, err := s.Call(ctx, Request{
		Method: "setOutput",
		Params: json.RawMessage(`{"deviceId":"","exclusive":false}`),
	}); err != nil {
		t.Fatalf("setOutput alias failed: %v", err)
	}
	if cfg := s.player.OutputConfig(); cfg.DeviceID != "default" || cfg.Exclusive {
		t.Fatalf("expected reset config: %+v", cfg)
	}
}

func TestEqualizerProtocol(t *testing.T) {
	s := New(Config{})
	defer s.player.Close()
	ctx := context.Background()

	hello, err := s.Call(ctx, Request{Method: "hello"})
	if err != nil || hello.(map[string]any)["equalizer"] != true {
		t.Fatalf("equalizer capability not advertised: %+v %v", hello, err)
	}

	req := Request{
		Method: "equalizer",
		Params: json.RawMessage(`{"enabled":true,"preampDb":-4.5,"bands":[{"type":"lowshelf","freq":105,"gainDb":4.5,"q":0.7},{"enabled":false,"type":"peaking","freq":1000,"gainDb":-2.0,"q":1.41}]}`),
	}
	if ok, err := s.Call(ctx, req); err != nil || ok != true {
		t.Fatalf("equalizer call failed: ok=%v err=%v", ok, err)
	}
	got := s.player.Equalizer()
	if !got.Enabled || got.PreampDB != -4.5 || len(got.Bands) != 2 || !got.Bands[0].Enabled || got.Bands[1].Enabled {
		t.Fatalf("unexpected equalizer state: %+v", got)
	}

	// Invalid filter type and out-of-range preamp must return "invalid".
	for _, bad := range []string{
		`{"enabled":true,"preampDb":25,"bands":[]}`,
		`{"enabled":true,"preampDb":0,"bands":[{"type":"notch","freq":1000,"gainDb":2,"q":1}]}`,
		`{"enabled":true,"preampDb":0,"bands":[{"type":"peaking","freq":5,"gainDb":2,"q":1}]}`,
	} {
		if _, err := s.Call(ctx, Request{Method: "equalizer", Params: json.RawMessage(bad)}); err == nil || err.Error() != "invalid" {
			t.Fatalf("bad=%s expected invalid, got %v", bad, err)
		}
	}
}
