//! Apple Music playlist operations. A draft belongs to one open dialog and one account.
use super::{
    Modal, Ui,
    controls::{Glyph, Placeholder},
    media::Cover,
    player::{LibraryTab, Player},
};
use crate::{
    catalog::{ApiError, Collection, Page},
    engine::Command,
    i18n::{t, tf, tn},
    model::Track,
};
use dioxus::prelude::*;
use std::time::{Duration, Instant};

mod dialog;
pub(super) mod drag;
#[cfg(test)]
mod tests;
pub(super) use dialog::Dialog;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Step {
    #[default]
    Choose,
    Recover,
    Create,
    Info,
    Remove,
    Duplicates,
    Duplicate,
    Append,
}

#[derive(Default)]
struct Draft {
    step: Step,
    tracks: Vec<Track>,
    // Positions refer to the unmodified snapshot, including repeated songs.
    order: Vec<usize>,
    /// Number of tracks being removed in `Step::Remove` (1 for single track, >1 for bulk).
    remove_count: usize,
    /// Preview report for `Step::Duplicates`.
    duplicates: Option<crate::queue_smart::DuplicateReport>,
    name: String,
    description: String,
    filter: String,
    target: Option<Collection>,
    saving: bool,
    error: Option<ApiError>,
}

impl Draft {
    fn valid(&self) -> bool {
        if self.saving
            || matches!(
                self.error,
                Some(
                    ApiError::PlaylistUnconfirmed
                        | ApiError::PlaylistChanged
                        | ApiError::PlaylistReadOnly
                )
            )
        {
            return false;
        }
        match self.step {
            Step::Choose => false,
            Step::Create => !self.name.trim().is_empty(),
            Step::Info => {
                !self.name.trim().is_empty()
                    && self.target.as_ref().is_some_and(|item| {
                        self.name.trim() != item.name
                            || self.description
                                != item.editorial_summary.as_deref().unwrap_or_default()
                    })
            }
            Step::Remove | Step::Duplicate | Step::Append | Step::Recover => self.target.is_some(),
            Step::Duplicates => {
                self.target.is_some()
                    && self
                        .duplicates
                        .as_ref()
                        .is_some_and(|report| !report.is_empty())
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Playlists {
    remote: Option<Result<Vec<Collection>, ApiError>>,
    // Apple's library can take a moment to return a playlist after a successful creation.
    created: Vec<(Instant, Collection)>,
    request: u64,
    draft: Option<Draft>,
    moving: Option<(u64, std::sync::Arc<Page>)>,
}

impl Playlists {
    pub(super) fn open(&self) -> bool {
        self.draft.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.open() || self.moving.is_some()
    }

    pub(super) fn moving(&self) -> bool {
        self.moving.is_some()
    }

    pub(super) fn dismiss(&mut self) {
        if self.draft.as_ref().is_some_and(|d| !d.saving) {
            self.draft = None;
            self.remote = None;
            self.request += 1;
        }
    }

    pub(super) fn disconnect(&mut self) {
        *self = Self {
            request: self.request + 1,
            ..Default::default()
        };
    }

    fn include_created(&self, items: &mut Vec<Collection>) {
        for (created, item) in &self.created {
            if created.elapsed() < Duration::from_secs(120)
                && !items.iter().any(|existing| existing.id == item.id)
            {
                items.insert(0, item.clone());
            }
        }
    }

    pub(super) fn library(&mut self, page: &mut std::sync::Arc<Page>) {
        if self.created.is_empty() {
            return;
        }
        if let Some(group) = std::sync::Arc::make_mut(page).groups.first_mut() {
            self.created.retain(|(at, item)| {
                at.elapsed() < Duration::from_secs(120)
                    && !group.collections.iter().any(|entry| entry.id == item.id)
            });
            self.include_created(&mut group.collections);
        }
    }

    pub(super) fn forget(&mut self, id: &str) {
        self.created.retain(|(_, item)| item.id != id);
    }

    pub(super) fn receive(&mut self, id: u64, mut result: Result<Vec<Collection>, ApiError>) {
        if id == self.request {
            if let Ok(items) = &mut result {
                if self
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.step == Step::Recover)
                {
                    items.retain(|candidate| {
                        !self.created.iter().any(|(at, item)| {
                            at.elapsed() < Duration::from_secs(120)
                                && item.name.trim().to_lowercase()
                                    == candidate.name.trim().to_lowercase()
                        })
                    });
                } else {
                    self.include_created(items);
                }
            }
            self.remote = Some(result);
        }
    }

    pub(super) fn saved(
        &mut self,
        id: u64,
        result: Result<Option<Box<Collection>>, ApiError>,
    ) -> Option<Collection> {
        if id != self.request {
            return None;
        }
        let draft = self.draft.as_mut().filter(|draft| draft.saving)?;
        draft.saving = false;
        match result {
            Ok(created) => {
                let item = if let Some(item) = created {
                    self.created.push((Instant::now(), (*item).clone()));
                    *item
                } else {
                    let mut item = draft.target.take()?;
                    if draft.step == Step::Info {
                        item.name = draft.name.trim().to_owned();
                        item.editorial_summary = Some(draft.description.clone());
                        if let Some((_, entry)) = self
                            .created
                            .iter_mut()
                            .find(|(_, entry)| entry.id == item.id)
                        {
                            *entry = item.clone();
                        }
                    }
                    item
                };
                self.dismiss();
                Some(item)
            }
            Err(ApiError::PlaylistDuplicate) => {
                draft.step = Step::Duplicate;
                None
            }
            Err(error) => {
                draft.error = Some(error);
                None
            }
        }
    }
}

impl Player {
    pub(super) fn choose_playlist(&mut self, tracks: Vec<Track>) {
        if tracks.is_empty() || self.playlists.busy() || !self.has_catalog() {
            return;
        }
        self.playlists.draft = Some(Draft {
            tracks,
            ..Default::default()
        });
        self.load_destinations();
    }

    pub(super) fn recover_playlists(&mut self) {
        if self.playlists.busy() || !self.has_catalog() {
            return;
        }
        self.select_library_tab(LibraryTab::Playlists);
        self.playlists.draft = Some(Draft {
            step: Step::Recover,
            ..Default::default()
        });
        self.load_destinations();
    }

    fn load_destinations(&mut self) {
        self.playlists.request += 1;
        self.playlists.remote = None;
        self.send(
            if self
                .playlists
                .draft
                .as_ref()
                .is_some_and(|d| d.step == Step::Recover)
            {
                Command::RecoverablePlaylists(self.playlists.request)
            } else {
                Command::Playlists(self.playlists.request)
            },
        );
    }

    pub(super) fn new_playlist(&mut self) {
        if self.playlists.busy() || !self.has_catalog() {
            return;
        }
        self.select_library_tab(LibraryTab::Playlists);
        self.playlists.draft = Some(Draft {
            step: Step::Create,
            ..Default::default()
        });
    }

    pub(super) fn edit_playlist_info(&mut self, item: &Collection) {
        if !item.can_edit || self.playlists.busy() || !self.has_catalog() {
            return;
        }
        self.playlists.draft = Some(Draft {
            step: Step::Info,
            name: item.name.clone(),
            description: item.editorial_summary.clone().unwrap_or_default(),
            target: Some(item.clone()),
            ..Default::default()
        });
    }

    fn editable_playlist(&self) -> Option<(&Collection, &[Track])> {
        if self.playlists.busy() || !self.has_catalog() || self.view != super::View::Collection {
            return None;
        }
        let page = self.page.as_ref()?.as_ref().ok()?;
        let item = page
            .collection
            .as_ref()
            .filter(|item| item.can_edit && item.kind == "library-playlists")?;
        let [group] = page.groups.as_slice() else {
            return None;
        };
        Some((item, &group.tracks))
    }

    pub(super) fn remove_playlist_song(&mut self, index: usize) {
        let Some((item, tracks)) = self.editable_playlist() else {
            return;
        };
        let Some(track) = tracks.get(index) else {
            return;
        };
        self.playlists.draft = Some(Draft {
            step: Step::Remove,
            target: Some(item.clone()),
            name: track.title.clone(),
            remove_count: 1,
            order: (0..tracks.len()).filter(|&i| i != index).collect(),
            tracks: tracks.to_vec(),
            ..Default::default()
        });
    }

    pub(super) fn remove_playlist_songs(&mut self, indices: &[usize]) {
        let Some((item, tracks)) = self.editable_playlist() else {
            return;
        };
        let remove: std::collections::BTreeSet<usize> = indices
            .iter()
            .copied()
            .filter(|&i| i < tracks.len())
            .collect();
        if remove.is_empty() {
            return;
        }
        if remove.len() == 1 {
            let only = *remove.iter().next().unwrap();
            self.remove_playlist_song(only);
            return;
        }
        self.playlists.draft = Some(Draft {
            step: Step::Remove,
            target: Some(item.clone()),
            remove_count: remove.len(),
            order: (0..tracks.len()).filter(|i| !remove.contains(i)).collect(),
            tracks: tracks.to_vec(),
            ..Default::default()
        });
    }

    pub(super) fn find_playlist_duplicates(&mut self) {
        let Some((item, tracks)) = self.editable_playlist() else {
            return;
        };
        let report = crate::queue_smart::find_duplicates(tracks);
        if report.is_empty() {
            self.notice(t("Дубликаты не найдены."));
            return;
        }
        self.playlists.draft = Some(Draft {
            step: Step::Duplicates,
            target: Some(item.clone()),
            order: report.kept_order.clone(),
            tracks: tracks.to_vec(),
            duplicates: Some(report),
            ..Default::default()
        });
    }

    pub(super) fn move_playlist_song(&mut self, from: usize, to: usize) {
        let Some((item, tracks)) = self.editable_playlist() else {
            return;
        };
        if from == to || from >= tracks.len() || to >= tracks.len() {
            return;
        }
        let id = item.id.clone();
        let mut order: Vec<_> = (0..tracks.len()).collect();
        order.remove(from);
        order.insert(to, from);
        let original = tracks.to_vec();
        let Some(Ok(page)) = self.page.as_mut() else {
            return;
        };
        // Keep the list mounted and scrolled to the same place. Discard old background reads.
        self.request += 1;
        self.playlists.request += 1;
        self.playlists.moving = Some((self.request, page.clone()));
        let songs = &mut std::sync::Arc::make_mut(page).groups[0].tracks;
        let moved = songs.remove(from);
        songs.insert(to, moved);
        self.send(Command::EditPlaylistTracks(
            self.playlists.request,
            id,
            original,
            order,
        ));
    }

    pub(super) fn finish_playlist_move(&mut self, id: u64, error: Option<ApiError>) {
        if id != self.playlists.request {
            return;
        }
        let Some((request, previous)) = self.playlists.moving.take() else {
            return;
        };
        if let Some(error) = error {
            if request == self.request {
                self.page = Some(Ok(previous));
                if matches!(
                    error,
                    ApiError::PlaylistChanged | ApiError::PlaylistUnconfirmed
                ) {
                    self.refresh();
                }
            }
            self.notice(error.message());
        } else if request != self.request
            && matches!(self.view, super::View::Collection | super::View::Library)
        {
            self.refresh();
        }
    }

    pub(super) fn add_to_playlist(&mut self, item: Collection, tracks: Vec<Track>) {
        if self.playlists.busy() || !self.has_catalog() || tracks.is_empty() || !item.can_edit {
            return;
        }
        self.playlists.draft = Some(Draft {
            tracks,
            step: Step::Append,
            target: Some(item),
            ..Default::default()
        });
        self.submit_playlist();
    }

    fn submit_playlist(&mut self) {
        if !self.has_catalog() {
            return;
        }
        let lists = &mut self.playlists;
        let Some(draft) = lists.draft.as_mut().filter(|d| d.valid()) else {
            return;
        };
        let request = lists.request + 1;
        let name = draft.name.trim().to_owned();
        let description = draft.description.clone();
        let cmd = if draft.step == Step::Create {
            Command::CreatePlaylist(request, name, description, draft.tracks.clone())
        } else if draft.step == Step::Recover {
            let Some(item) = &draft.target else { return };
            Command::RestorePlaylist(request, Box::new(item.clone()))
        } else {
            let Some(item) = &draft.target else { return };
            if !item.can_edit || item.kind != "library-playlists" {
                return;
            }
            let id = item.id.clone();
            match draft.step {
                Step::Duplicate | Step::Append => Command::AppendPlaylist(
                    request,
                    id,
                    draft.tracks.clone(),
                    draft.step == Step::Duplicate,
                ),
                Step::Info => Command::EditPlaylistInfo(request, id, name, description),
                Step::Remove | Step::Duplicates => Command::EditPlaylistTracks(
                    request,
                    id,
                    draft.tracks.clone(),
                    draft.order.clone(),
                ),
                _ => return,
            }
        };
        draft.saving = true;
        draft.error = None;
        lists.request = request;
        self.send(cmd);
    }
}
