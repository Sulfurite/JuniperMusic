# YouTube music videos

The track context menu and Apple catalogue video page resolve music clips through YouTube. When a catalogue entry already carries an HTTPS YouTube watch link, Juniper can use it directly. With no key or verified link, the app opens a YouTube search in the browser. The feature does not need an Apple account or a YouTube account.

## Search and settings

- **Settings → Connections → YouTube** enables lookup and manages the user’s YouTube Data API v3 key. The key can be verified without making a search request. Windows Credential Manager stores it under the current user, and the system dialog masks it during entry. On Windows, loading an older settings file migrates an existing key and writes the settings file again after a successful transfer.
- A search asks for up to 12 items, then fetches their duration, publication date, availability, and embedding status in one metadata request. The key is sent to Google in a sensitive HTTP header. Searches occur from the context menu and on the dedicated video page.
- Title and artist matching, artist or VEVO channel names, release context, duration, and disqualifying markers influence the order. The app allows selection when the metadata leaves similar candidates. Channel-name matching is a heuristic. There is no catalogue mapping of MusicBrainz or ISRC to verified YouTube channel IDs.
- The in-process cache holds up to 96 entries. Searches with candidates expire after six hours and empty searches after 15 minutes. Key changes clear the cache and prevent older in-flight results from repopulating it.

## Playback

The optional `youtube-video` feature builds Wry and WebView2 support for a separate process of the same executable. Juniper starts that process on demand and owns its lifetime. The Windows HTML wrapper uses a local HTTPS origin matching the Win32 assembly identity `Sulfurite.JuniperMusic` with a strict-origin referrer policy. The wrapper uses the YouTube IFrame Player API to host the standard controls. Playback quality, HDR, and Picture-in-Picture depend on YouTube and the system WebView. The full-screen handler uses the video window's current monitor.

Opening a clip waits for Native Core playback to pause. Closing the embedded player restores a previously playing track if the same playback generation is still paused and the user has left the transport untouched. Seeking disables automatic resume. Starting music ends the embedded session. When playback continues in an external browser, resumption is manual because Juniper does not own that tab.

The player offers a retry and an external YouTube link after an embed error. The minimum video window size is 480 × 270 logical pixels. The desktop account key is never passed into the video process. A portable build has a Win32 assembly identity, and a future storefront or installer package should align the YouTube referrer host with its registered identity.

## Verification

Automatic fixtures cover ranking, exclusion rules, candidate ties, URL validation, metadata expiry, headers and API error mapping. The WebView wrapper test checks the official script, origin, and referrer settings. The live key test and actual player behavior require user credentials and Graphical QA. The default `blitz-ui` build should be checked independently for browser-free dependencies.

- [YouTube Data API search](https://developers.google.com/youtube/v3/docs/search/list)
- [YouTube API quota calculator](https://developers.google.com/youtube/data/determine_quota_cost)
- [YouTube IFrame Player API](https://developers.google.com/youtube/iframe_api_reference)
- [Required Minimum Functionality](https://developers.google.com/youtube/terms/required-minimum-functionality)
- [YouTube API Services Developer Policies](https://developers.google.com/youtube/terms/developer-policies)
