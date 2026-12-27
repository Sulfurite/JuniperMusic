package catalog

// Songs the subscriber uploaded to their cloud library have no catalog entry. The web
// player's webPlayback answers for them with a plain, unencrypted audio file.

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/url"
	"regexp"
	"strings"
)

const webPlayback = "https://play.itunes.apple.com/WebObjects/MZPlay.woa/wa/webPlayback"

var libraryID = regexp.MustCompile(`^i\.[A-Za-z0-9]{1,40}$`)

// IsLibraryID reports whether id names a song of the subscriber's library.
func IsLibraryID(id string) bool { return libraryID.MatchString(id) }

// Upload is the file of an uploaded song. URL is signed and short-lived.
type Upload struct {
	URL        string
	Extension  string
	DurationMs int64
}

// Upload asks where the file of an uploaded library song is.
func (c *Client) Upload(ctx context.Context, id string) (Upload, error) {
	var none Upload
	if !IsLibraryID(id) {
		return none, errors.New("unsupported")
	}
	body, _ := json.Marshal(map[string]string{"universalLibraryId": id})
	request, err := http.NewRequestWithContext(ctx, "POST", webPlayback, bytes.NewReader(body))
	if err != nil {
		return none, errors.New("invalid request")
	}
	request.Header.Set("Authorization", "Bearer "+c.Tokens.Developer)
	request.Header.Set("X-Apple-Music-User-Token", c.Tokens.User)
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("Origin", "https://music.apple.com")
	client := *c.HTTP
	// The tokens stay with the host they were meant for.
	client.CheckRedirect = func(*http.Request, []*http.Request) error { return errors.New("redirect refused") }
	response, err := client.Do(request)
	if err != nil {
		return none, errors.New("network unavailable")
	}
	defer response.Body.Close()
	if response.StatusCode == 401 || response.StatusCode == 403 {
		return none, errors.New("signIn")
	}
	if response.StatusCode != 200 {
		return none, errors.New("upload request refused: HTTP " + response.Status)
	}
	data, err := io.ReadAll(io.LimitReader(response.Body, 1<<20))
	if err != nil {
		return none, errors.New("upload answer unreadable")
	}
	return parseUpload(data)
}

func parseUpload(data []byte) (Upload, error) {
	var v struct {
		Songs []struct {
			Assets []struct {
				URL      string `json:"URL"`
				Metadata struct {
					Duration  int64  `json:"duration"`
					Extension string `json:"fileExtension"`
				} `json:"metadata"`
			} `json:"assets"`
		} `json:"songList"`
		Failure string `json:"failureType"`
	}
	if json.Unmarshal(data, &v) != nil {
		return Upload{}, errors.New("upload answer unreadable")
	}
	if len(v.Songs) == 0 || len(v.Songs[0].Assets) == 0 {
		return Upload{}, errors.New("no file for this upload " + v.Failure)
	}
	asset := v.Songs[0].Assets[0]
	u, err := url.Parse(asset.URL)
	if err != nil || u.Scheme != "https" || u.Hostname() == "" || u.User != nil {
		return Upload{}, errors.New("invalid upload address")
	}
	return Upload{asset.URL, strings.ToLower(asset.Metadata.Extension), asset.Metadata.Duration}, nil
}
