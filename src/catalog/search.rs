//! Search in the catalogue and the library.

use super::*;

impl Catalog {
    pub(super) async fn search(&self, term: &str, library: bool) -> Result<Vec<Group>, ApiError> {
        let catalog = ["catalog", self.store.as_str(), "search"];
        let kinds = search_kinds(library).iter().map(|(kind, _)| *kind).collect::<Vec<_>>().join(",");
        let query = [("term", term), ("types", kinds.as_str()), ("limit", "25"), ("with", "topResults")];
        let response: Mapped<Envelope> = if library {
            self.get(&["me", "library", "search"], &query[..3]).await?
        } else {
            self.get(&catalog, &query).await?
        };
        Ok(search_groups(response.results, library, &self.store))
    }
}

pub(super) fn search_kinds(library: bool) -> &'static [(&'static str, &'static str)] {
    const LIBRARY: &[(&str, &str)] = &[
        ("library-songs", n_("Песни")),
        ("library-artists", n_("Артисты")),
        ("library-albums", n_("Альбомы")),
        ("library-playlists", n_("Плейлисты")),
    ];
    const CATALOG: &[(&str, &str)] = &[
        ("songs", n_("Песни")),
        ("artists", n_("Артисты")),
        ("albums", n_("Альбомы")),
        ("playlists", n_("Плейлисты")),
        (crate::radio::KIND, crate::radio::SEARCH_GROUP),
    ];
    if library { LIBRARY } else { CATALOG }
}

pub(super) fn search_groups(mut results: HashMap<String, Envelope>, library: bool, store: &str) -> Vec<Group> {
    let top = results
        .remove("topResults")
        .into_iter()
        .flat_map(|top| top.data)
        .map(|item| Group::resources(TOP_RESULT.into(), vec![item], store))
        .find(|group| !group.tracks.is_empty() || !group.collections.is_empty());
    let kinds = search_kinds(library).iter().filter_map(|(kind, title)| {
        results.remove(*kind).map(|group| Group::resources((*title).into(), group.data, store))
    });
    top.into_iter().chain(kinds).collect()
}
