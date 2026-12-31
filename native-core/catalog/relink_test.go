package catalog

import (
	"errors"
	"io"
	"net/http"
	"strings"
	"testing"
)

type catalogResponse func(*http.Request) (*http.Response, error)

func (f catalogResponse) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func TestOnlyMissingCatalogSongsTriggerRelinking(t *testing.T) {
	for _, tc := range []struct {
		path   string
		status int
		want   string
	}{
		{"song", 404, ErrTrackUnavailable.Error()},
		{"song", 410, ErrTrackUnavailable.Error()},
		{"song", 200, ErrTrackUnavailable.Error()},
		{"song", 401, "signIn"},
		{"song", 429, "catalog rate limited"},
		{"song", 503, "catalog unavailable"},
		{"storefront", 404, errResourceMissing.Error()},
		{"playlist", 404, errResourceMissing.Error()},
	} {
		c := New(Tokens{})
		c.HTTP.Transport = catalogResponse(func(r *http.Request) (*http.Response, error) {
			code, body := 200, `{"data":[] }`
			path := "playlist"
			switch r.URL.Path {
			case "/v1/me/storefront":
				path, body = "storefront", `{"data":[{"id":"tr"}]}`
			case "/v1/catalog/tr/songs/123":
				path, body = "song", `{"data":[{"id":"123","attributes":{"extendedAssetUrls":{"enhancedHls":"https://example.invalid/testing"}}}]}`
			}
			if tc.path == path {
				code, body = tc.status, `{"data":[]}`
			}
			return &http.Response{StatusCode: code, Body: io.NopCloser(strings.NewReader(body)), Header: make(http.Header)}, nil
		})
		_, err := c.Resolve(t.Context(), "123", "lossless")
		if err == nil || err.Error() != tc.want || errors.Is(err, ErrTrackUnavailable) != (tc.want == ErrTrackUnavailable.Error()) {
			t.Fatalf("%s %d: %v", tc.path, tc.status, err)
		}
	}
}
