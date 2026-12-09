package player

import (
	"context"
	"path/filepath"
	"testing"

	"github.com/InkCitrus/apple-music-native-core/native"
)

func TestFailedNativeStartupKeepsPlayerUsable(t *testing.T) {
	p := New(Config{
		Native: native.Config{Helper: filepath.Join(t.TempDir(), "missing-native-helper.exe")},
	})
	defer p.Close()
	for attempt := 0; attempt < 2; attempt++ {
		keys, err := p.openKeys(context.Background())
		if keys != nil || err == nil {
			t.Fatalf("startup attempt %d returned keys=%v, err=%v", attempt+1, keys != nil, err)
		}
	}
	if state := p.State(); state.Status != "idle" {
		t.Fatalf("failed SDK startup changed idle state to %q", state.Status)
	}
}

