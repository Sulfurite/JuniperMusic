//! Apple Music lyrics documents and the catalogue versions of a library song.

use super::*;

impl Catalog {
    pub(crate) async fn lyric_document(&self, track: &Track, syllable_timing: bool) -> Option<LyricDocuments> {
        #[derive(Deserialize)]
        struct LyricResource { attributes: LyricDocuments }
        #[derive(Deserialize)]
        struct LyricEnvelope { data: Vec<LyricResource> }

        if !track.in_catalog() { return None; }
        let store = if valid_store(&track.store) { &track.store } else { &self.store };
        let relationship = if syllable_timing { "syllable-lyrics" } else { "lyrics" };
        let mut url = endpoint(&["catalog", store, "songs", &track.id, relationship]).ok()?;
        url.set_host(Some(MEDIA_CATALOG_HOST)).ok()?;
        let mut query = vec![("extend", "ttmlLocalizations")];
        if store == &self.store
            && let Some(language) = self.languages.iter().find(|code| code.split('-').next() == Some("ru"))
        {
            query.push(("l", language));
        }
        let response = self.request(Method::GET, url, &query).await.ok()?;
        let data: LyricEnvelope = decode(response).await.ok()?;
        data.data.into_iter().map(|resource| resource.attributes)
            .find(|documents| documents.ttml.is_some() || documents.ttml_localizations.is_some())
    }

    pub(crate) async fn lyric_aliases(&self, track: &Track) -> Vec<Track> {
        if !track.in_catalog() {
            return Vec::new();
        }
        let store = if valid_store(&track.store) { track.store.as_str() } else { &self.store };
        let lookup = if store == self.store {
            None
        } else {
            self.get::<Envelope>(&["storefronts", store], &[]).await.ok()
                .and_then(|response| response.data.into_iter().next())
        };
        let (default, languages) = if let Some(storefront) = lookup.as_ref() {
            (&storefront.attributes.default_language_tag, &storefront.attributes.supported_language_tags)
        } else {
            (&self.language, &self.languages)
        };
        let mut languages = languages.iter().filter(|language| Some(*language) != default.as_ref()).collect::<Vec<_>>();
        let has_cyrillic = track.title.chars().chain(track.artist.chars()).any(|ch| ('\u{0400}'..='\u{04ff}').contains(&ch));
        languages.sort_by_key(|tag| {
            let primary = tag.split('-').next().unwrap_or("");
            match primary {
                "ru" | "uk" if has_cyrillic => 0,
                "en" => 1,
                _ => 2,
            }
        });
        let fetch = async |locale: Option<&&String>| {
            let locale = locale?;
            let response: Envelope = self.get(&["catalog", store, "songs", &track.id], &[("l", locale)]).await.ok()?;
            let alias = response.data.iter().find(|item| item.id == track.id)?.track(store)?;
            (!alias.title.is_empty() && !alias.artist.is_empty()
                && (alias.title != track.title || alias.artist != track.artist || alias.album != track.album)).then_some(alias)
        };
        let (first, second) = tokio::join!(fetch(languages.first()), fetch(languages.get(1)));
        first.into_iter().chain(second).collect()
    }
}
