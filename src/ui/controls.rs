use super::*;

pub(super) enum Confirmation {
    ClearQueue,
    ReplaceQueue { tracks: Vec<Track>, shuffle: bool },
    Exit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PlayerAction {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    Shuffle,
    Repeat,
    Now,
    Louder,
    Quieter,
    Mini,
    Fullscreen,
    Settings,
    Search,
}

impl PlayerAction {
    const GROUPS: [&[Self]; 4] = [
        &[
            Self::Play,
            Self::Pause,
            Self::Stop,
            Self::Next,
            Self::Previous,
            Self::Shuffle,
            Self::Repeat,
            Self::Now,
        ],
        &[Self::Louder, Self::Quieter],
        &[Self::Mini, Self::Fullscreen],
        &[Self::Settings, Self::Search],
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Play => "Воспроизвести",
            Self::Pause => "Приостановить",
            Self::Stop => "Остановить",
            Self::Next => "Следующий трек",
            Self::Previous => "Предыдущий трек",
            Self::Shuffle => "Перемешать",
            Self::Repeat => "Повтор",
            Self::Now => "Перейти к текущему треку",
            Self::Louder => "Увеличить громкость",
            Self::Quieter => "Уменьшить громкость",
            Self::Mini => "Мини-плеер",
            Self::Fullscreen => "Полноэкранный режим",
            Self::Settings => "Настройки",
            Self::Search => "Поиск",
        }
    }

    fn shortcut(self) -> Option<egui::KeyboardShortcut> {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let ctrl_shift = Modifiers::CTRL.plus(Modifiers::SHIFT);
        let (modifiers, key) = match self {
            Self::Play | Self::Pause => (Modifiers::NONE, Key::Space),
            Self::Stop => (Modifiers::CTRL, Key::Period),
            Self::Next => (Modifiers::CTRL, Key::ArrowRight),
            Self::Previous => (Modifiers::CTRL, Key::ArrowLeft),
            Self::Now => (Modifiers::CTRL, Key::L),
            Self::Louder => (Modifiers::CTRL, Key::ArrowUp),
            Self::Quieter => (Modifiers::CTRL, Key::ArrowDown),
            Self::Mini => (ctrl_shift, Key::M),
            Self::Fullscreen => (ctrl_shift, Key::F),
            Self::Settings => (Modifiers::CTRL, Key::Comma),
            Self::Search => (Modifiers::CTRL, Key::F),
            Self::Shuffle | Self::Repeat => return None,
        };
        Some(KeyboardShortcut::new(modifiers, key))
    }
}

impl Juniper {
    fn playback_running(&self) -> bool {
        matches!(self.state.status, Playback::Playing | Playback::Buffering)
    }

    fn can_run(&self, action: PlayerAction) -> bool {
        use PlayerAction::*;
        match action {
            Play => {
                self.playable()
                    && !self.playback_running()
                    && (self.settings.queue.current.is_some()
                        || !self.settings.queue.upcoming.is_empty())
            }
            Pause => self.playable() && self.playback_running(),
            Stop => {
                self.playable()
                    && (self.playback_running() || self.state.status == Playback::Paused)
            }
            Next => {
                self.playable()
                    && (!self.settings.queue.upcoming.is_empty()
                        || (self.settings.repeat == crate::model::Repeat::All
                            && self.settings.queue.current.is_some()))
            }
            Previous => self.playable() && self.settings.queue.current.is_some(),
            Now => {
                self.has_catalog()
                    && self
                        .settings
                        .queue
                        .current
                        .as_ref()
                        .is_some_and(|track| track.playable() && !track.album.is_empty())
            }
            _ => true,
        }
    }

    pub(super) fn perform(&mut self, action: PlayerAction, ctx: &Context) {
        use PlayerAction::*;
        if !self.can_run(action) {
            return;
        }
        match action {
            Play | Pause => self.toggle(),
            Stop => self.send(Command::Stop(self.generation)),
            Next => self.next(false),
            Previous => self.previous(),
            Shuffle => {
                self.settings.shuffle = !self.settings.shuffle;
                if self.settings.shuffle {
                    self.settings.queue.shuffle();
                }
                self.changed();
            }
            Repeat => {
                self.settings.repeat = self.settings.repeat.toggle();
                self.changed();
            }
            Now => self.open_current_album(),
            Louder | Quieter => {
                let delta = if action == Louder { 5.0 } else { -5.0 };
                let volume = (self.effective_volume() + delta).clamp(0.0, 100.0);
                self.set_volume(volume);
            }
            Mini => {
                self.settings.mini = !self.settings.mini;
                self.changed();
            }
            Fullscreen => {
                self.fullscreen = !self.fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            }
            Settings => self.navigate(View::Settings),
            Search => {
                self.navigate(View::Search);
                self.focus_search = true;
            }
        }
    }

    pub(super) fn player_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(253.0);
        for (index, group) in PlayerAction::GROUPS.into_iter().enumerate() {
            if index > 0 {
                ui.separator();
            }
            for action in group {
                let mut label = action.label().to_owned();
                let selected = match action {
                    PlayerAction::Shuffle => self.settings.shuffle,
                    PlayerAction::Repeat => {
                        if self.settings.repeat == Repeat::One {
                            label.push_str(" одного трека");
                        }
                        self.settings.repeat != Repeat::Off
                    }
                    PlayerAction::Mini => self.settings.mini,
                    PlayerAction::Fullscreen => self.fullscreen,
                    _ => false,
                };
                let mut button = egui::Button::new(label)
                    .selected(selected)
                    .min_size(vec2(253., 24.));
                if let Some(key) = action.shortcut() {
                    button = button.shortcut_text(ui.ctx().format_shortcut(&key));
                }
                if ui.add_enabled(self.can_run(*action), button).clicked() {
                    self.perform(*action, ui.ctx());
                    ui.memory_mut(|memory| memory.close_popup());
                }
            }
        }
    }

    pub(super) fn player_shortcuts(&mut self, ctx: &Context) {
        if self.confirmation.is_some() || self.login.is_open() || self.artist_info {
            return;
        }
        if self.fullscreen
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.perform(PlayerAction::Fullscreen, ctx);
            return;
        }
        let wants_text = ctx.wants_keyboard_input();
        for action in PlayerAction::GROUPS.into_iter().flatten().copied() {
            let Some(key) = action.shortcut() else {
                continue;
            };
            let edits_text = matches!(
                action,
                PlayerAction::Play
                    | PlayerAction::Pause
                    | PlayerAction::Next
                    | PlayerAction::Previous
                    | PlayerAction::Louder
                    | PlayerAction::Quieter
            );
            if !self.can_run(action) || (wants_text && edits_text) {
                continue;
            }
            if ctx.input_mut(|i| i.consume_shortcut(&key)) {
                self.perform(action, ctx);
            }
        }
    }

    pub(super) fn shortcut_help(&self, ui: &mut Ui) {
        egui::Grid::new("keyboard-shortcuts")
            .spacing(vec2(20., 8.))
            .show(ui, |ui| {
                for action in PlayerAction::GROUPS.into_iter().flatten().copied() {
                    if action == PlayerAction::Pause {
                        continue;
                    }
                    if let Some(key) = action.shortcut() {
                        let label = if action == PlayerAction::Play {
                            "Воспроизвести / пауза"
                        } else {
                            action.label()
                        };
                        ui.label(label);
                        ui.monospace(ui.ctx().format_shortcut(&key));
                        ui.end_row();
                    }
                }
            });
    }

    pub(super) fn handle_close_request(&mut self, ctx: &Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || std::mem::take(&mut self.allow_close) {
            return;
        }
        if self.settings.confirm_exit && self.playback_running() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirmation = Some(Confirmation::Exit);
        }
    }

    pub(super) fn clear_queue(&mut self) {
        self.settings.queue.upcoming.clear();
        self.changed();
    }

    pub(super) fn show_confirmation(&mut self, ctx: &Context, p: Palette) {
        let Some(action) = &self.confirmation else {
            return;
        };
        let (title, message, button) = match action {
            Confirmation::ClearQueue => (
                "Очистить очередь?",
                "Текущая песня продолжит играть.",
                "Очистить",
            ),
            Confirmation::ReplaceQueue { .. } => (
                "Заменить очередь?",
                "Треки новой подборки заменят песни в очереди.",
                "Заменить",
            ),
            Confirmation::Exit => (
                "Закрыть Juniper?",
                "Музыка остановится. Очередь сохранится.",
                "Закрыть",
            ),
        };
        let response = egui::Modal::new(egui::Id::new("player-confirmation")).show(ctx, |ui| {
            ui.set_width(290.);
            ui.label(skin::heading(title, 21.));
            ui.label(message);
            ui.add_space(12.);
            ui.horizontal(|ui| {
                if ui.button("Отмена").clicked() {
                    Some(false)
                } else if skin::pill(ui, p, button, None, true).clicked() {
                    Some(true)
                } else {
                    None
                }
            })
            .inner
        });
        match response.inner {
            Some(true) => match self.confirmation.take().unwrap() {
                Confirmation::ClearQueue => self.clear_queue(),
                Confirmation::ReplaceQueue { tracks, shuffle } => {
                    self.replace_queue(tracks, shuffle)
                }
                Confirmation::Exit => {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            },
            _ if response.inner == Some(false) || response.should_close() => {
                self.confirmation = None;
            }
            _ => {}
        }
    }

    pub(super) fn update_presence(&self) {
        let Some(engine) = &self.engine else { return };
        let id = self.settings.discord_id.trim();
        let song = (self.settings.discord_enabled
            && valid_application_id(id)
            && self.state.status == Playback::Playing)
            .then_some(self.settings.queue.current.as_ref())
            .flatten();
        let playback_ms = song.and_then(|_| {
            let duration = self.duration();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            let start = (now.as_millis() as u64).saturating_sub(self.position());
            (duration > 0).then_some((start, start.saturating_add(duration)))
        });
        engine
            .presence
            .send_if_modified(|previous| match (previous.as_ref(), song) {
                (None, None) => false,
                (Some(old), Some(track)) if old.matches_playback(id, track, playback_ms) => false,
                _ => {
                    *previous = song.map(|track| Presence {
                        application_id: id.to_owned(),
                        title: track.title.clone(),
                        artist: track.artist.clone(),
                        album: track.album.clone(),
                        track_id: track.id.clone(),
                        artwork: track
                            .art
                            .as_deref()
                            .and_then(|template| crate::catalog::artwork_url(template, 256))
                            .map(|url| url.to_string()),
                        url: track.url.clone(),
                        playback_ms,
                    });
                    true
                }
            });
    }
}
