package stream

import (
	"bytes"
	"context"
	"fmt"
	"io"
	"net/http"
	"testing"
)

func TestFetchRetriesTransientFailuresOnly(t *testing.T) {
	old := mediaClient
	defer func() { mediaClient = old }()
	body := []byte("segment-bytes")
	r := mediaRange{URL: "https://fixture.invalid/segment", Offset: 0, Length: int64(len(body))}
	for _, tc := range []struct {
		name     string
		failures []int // statuses answered before the range; 0 drops the connection
		attempts int
		ok       bool
	}{
		{"a 503 and a dropped connection are retried", []int{503, 0}, 3, true},
		{"a 404 is final", []int{404}, 1, false},
		{"four failures give up", []int{500, 502, 503, 504}, 4, false},
	} {
		attempts := 0
		mediaClient = &http.Client{Transport: roundTrip(func(*http.Request) (*http.Response, error) {
			attempts++
			if attempts <= len(tc.failures) {
				if status := tc.failures[attempts-1]; status != 0 {
					return &http.Response{StatusCode: status, Body: io.NopCloser(bytes.NewReader(nil))}, nil
				}
				return nil, fmt.Errorf("connection reset")
			}
			header := http.Header{"Content-Range": []string{fmt.Sprintf("bytes 0-%d/%d", len(body)-1, len(body))}}
			return &http.Response{StatusCode: 206, Header: header, Body: io.NopCloser(bytes.NewReader(body))}, nil
		})}
		data, err := fetch(context.Background(), r)
		if (err == nil) != tc.ok || attempts != tc.attempts || tc.ok && !bytes.Equal(data, body) {
			t.Fatalf("%s: err %v after %d attempts", tc.name, err, attempts)
		}
	}
	// Cancellation stops the retries at once.
	ctx, cancel := context.WithCancel(context.Background())
	attempts := 0
	mediaClient = &http.Client{Transport: roundTrip(func(*http.Request) (*http.Response, error) {
		attempts++
		cancel()
		return &http.Response{StatusCode: 503, Body: io.NopCloser(bytes.NewReader(nil))}, nil
	})}
	if _, err := fetch(ctx, r); err == nil || attempts != 1 {
		t.Fatalf("canceled fetch: err %v after %d attempts", err, attempts)
	}
}
