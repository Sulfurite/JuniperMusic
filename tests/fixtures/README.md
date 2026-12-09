# Response fixtures

Synthetic responses in the shape of the unofficial sources Juniper reads, for the parser tests in
`src/yandex.rs`, `src/spotify.rs` and `src/artist_data.rs`. They hold made-up artists and numbers,
never real account data or copies of real pages.

| File | Source |
|---|---|
| `yandex/search.json` | `api.music.yandex.net/search?type=artist` |
| `yandex/brief-info.json`, `yandex/brief-info-other.json` | `api.music.yandex.net/artists/{id}/brief-info` |
| `yandex/upcoming.json` | `api.music.yandex.net/artists/{id}/blocks/artist-upcoming-release` |
| `musicbrainz/search.json` | `musicbrainz.org/ws/2/artist?query=…&fmt=json` |
| `musicbrainz/url-rels.json` | `musicbrainz.org/ws/2/artist/{mbid}?inc=url-rels&fmt=json` |
| `spotify/artist.html` | `open.spotify.com/artist/{id}`: base64 JSON in `<script id="initialState">` |
| `spotify/artist-changed.html` | The same page with the state moved: must read as a format change |

When a source changes its format, update the fixture to the new shape (from a real response,
with names and numbers replaced) together with the parser, so CI shows the change.
