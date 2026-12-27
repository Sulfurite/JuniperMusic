package catalog

import "testing"

func TestUploadAnswer(t *testing.T) {
	u, err := parseUpload([]byte(`{"songList":[{"assets":[{"URL":"https://store.blobstore.apple.com/a/audio?x=1","metadata":{"duration":1352489,"fileExtension":"mp3"}}],"songId":-1}]}`))
	if err != nil || u.Extension != "mp3" || u.DurationMs != 1352489 {
		t.Fatal(u, err)
	}
	for _, bad := range []string{`{}`, `{"songList":[{"assets":[{"URL":"http://x/y"}]}]}`, `nonsense`} {
		if _, err := parseUpload([]byte(bad)); err == nil {
			t.Fatal(bad)
		}
	}
	if !IsLibraryID("i.vMXddO4CgmLJVDb") || IsLibraryID("123") || IsLibraryID("i.a/b") {
		t.Fatal("library IDs")
	}
}
