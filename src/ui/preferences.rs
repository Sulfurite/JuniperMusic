use super::*;
use crate::model::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Category {
    General,
    Appearance,
    Audio,
    Lyrics,
    Connections,
    Advanced,
}

impl Category {
    const ALL: [Self; 6] = [
        Self::General,
        Self::Appearance,
        Self::Audio,
        Self::Lyrics,
        Self::Connections,
        Self::Advanced,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::General => "Общие",
            Self::Appearance => "Внешний вид",
            Self::Audio => "Аудио",
            Self::Lyrics => "Текст песен",
            Self::Connections => "Подключения",
            Self::Advanced => "Дополнительно",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::General => Icon::Settings,
            Self::Appearance => Icon::Panel,
            Self::Audio => Icon::Volume,
            Self::Lyrics => Icon::Lyrics,
            Self::Connections => Icon::Library,
            Self::Advanced => Icon::More,
        }
    }

    fn matches(self, query: &str) -> bool {
        let keywords = match self {
            Self::General => "запуск стартовая страница очередь выход подтверждение",
            Self::Appearance => {
                "тема светлая тёмная акцент цвет плотность анимации боковое меню прозрачные панели"
            }
            Self::Audio => "звук громкость качество lossless hi-res aac предзагрузка буферизация",
            Self::Lyrics => "тексты лирика синхронизация автопрокрутка размер смещение",
            Self::Connections => "apple music аккаунт вход каталог discord presence регион",
            Self::Advanced => "мини-плеер поверх окон native core путь папка клавиши сочетания",
        };
        let label = self.label().to_lowercase();
        query
            .split_whitespace()
            .all(|word| label.contains(word) || keywords.contains(word))
    }
}

impl Juniper {
    pub(super) fn settings_ui(&mut self, ui: &mut Ui, p: Palette) {
        ui.horizontal(|ui| {
            ui.label(skin::heading("Настройки", 29.));
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(
                    ui,
                    p,
                    Icon::Close,
                    "Закрыть настройки",
                    vec2(32., 32.),
                    false,
                )
                .clicked()
                {
                    self.go_back();
                }
            });
        });
        ui.add_space(14.);

        if ui.available_width() >= 620. {
            let height = ui.available_height().max(0.);
            let sidebar = 192.;
            let gap = 16.;
            let details = ui.available_width() - sidebar - gap;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(
                    vec2(sidebar, height),
                    Layout::top_down(egui::Align::Min),
                    |ui| {
                        Frame::new()
                            .fill(p.rail)
                            .corner_radius(12)
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_min_size(vec2(sidebar - 24., (height - 24.).max(0.)));
                                self.preference_search(ui, p);
                                ui.add_space(12.);
                                self.preference_categories(ui, p);
                            });
                    },
                );
                ui.allocate_ui_with_layout(
                    vec2(details, height),
                    Layout::top_down(egui::Align::Min),
                    |ui| self.preference_details(ui, p),
                );
            });
        } else {
            self.preference_search(ui, p);
            ui.add_space(8.);
            let previous = self.preferences;
            egui::ComboBox::from_id_salt("settings-category")
                .selected_text(self.preferences.label())
                .show_ui(ui, |ui| {
                    for category in Category::ALL {
                        ui.selectable_value(&mut self.preferences, category, category.label());
                    }
                });
            if previous != self.preferences {
                self.settings_query.clear();
            }
            ui.add_space(12.);
            self.preference_details(ui, p);
        }
    }

    fn preference_search(&mut self, ui: &mut Ui, p: Palette) {
        skin::field(
            ui,
            p,
            egui::TextEdit::singleline(&mut self.settings_query)
                .hint_text(RichText::new("Найти настройку").color(p.dim))
                .char_limit(120),
            ui.available_width().min(370.),
            true,
        );
    }

    fn preference_categories(&mut self, ui: &mut Ui, p: Palette) {
        let searching = !self.settings_query.trim().is_empty();
        let query = self.settings_query.trim().to_lowercase();
        for category in Category::ALL {
            if searching && !category.matches(&query) {
                continue;
            }
            let selected = !searching && self.preferences == category;
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 35.), egui::Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    true,
                    selected,
                    category.label(),
                )
            });
            if selected || response.hovered() {
                ui.painter()
                    .rect_filled(rect, 7, if selected { p.selected() } else { p.tile });
            }
            if response.has_focus() {
                ui.painter().rect_stroke(
                    rect,
                    7,
                    egui::Stroke::new(1_f32, p.accent),
                    egui::StrokeKind::Inside,
                );
            }
            category.icon().paint(
                ui,
                rect.left_center() + vec2(16., 0.),
                16.,
                if selected { p.accent } else { p.dim },
            );
            ui.painter().text(
                rect.left_center() + vec2(33., 0.),
                egui::Align2::LEFT_CENTER,
                category.label(),
                egui::FontId::proportional(13.),
                p.text,
            );
            if response.clicked() {
                self.preferences = category;
                self.settings_query.clear();
            }
        }
    }

    fn preference_details(&mut self, ui: &mut Ui, p: Palette) {
        let query = self.settings_query.trim().to_lowercase();
        let searching = !query.is_empty();
        egui::ScrollArea::vertical()
            .id_salt(("settings-details", self.preferences as u8, &query))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !searching {
                    self.preference_group(ui, p, self.preferences);
                    return;
                }
                let mut found = false;
                for category in Category::ALL
                    .into_iter()
                    .filter(|category| category.matches(&query))
                {
                    found = true;
                    self.preference_group(ui, p, category);
                    ui.add_space(16.);
                }
                if !found {
                    self.empty(ui, p, "По этому запросу настроек нет.");
                }
            });
    }

    fn preference_group(&mut self, ui: &mut Ui, p: Palette, category: Category) {
        ui.push_id(category as u8, |ui| {
            ui.label(skin::heading(category.label(), 22.));
            ui.add_space(9.);
            let width = ui.available_width().min(820.);
            Frame::new()
                .fill(p.rail)
                .corner_radius(12)
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width((width - 28.).max(0.));
                    match category {
                        Category::General => self.general_settings(ui, p),
                        Category::Appearance => self.appearance_settings(ui, p),
                        Category::Audio => self.audio_settings(ui, p),
                        Category::Lyrics => self.lyrics_settings(ui, p),
                        Category::Connections => self.connection_settings(ui, p),
                        Category::Advanced => self.advanced_settings(ui, p),
                    }
                });
        });
    }

    fn general_settings(&mut self, ui: &mut Ui, p: Palette) {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Страница при запуске");
            for (page, label) in [
                (StartPage::Home, "Главная"),
                (StartPage::Browse, "Обзор"),
                (StartPage::Library, "Медиатека"),
            ] {
                changed |= ui
                    .selectable_value(&mut self.settings.start_page, page, label)
                    .changed();
            }
        });
        ui.add_space(6.);
        ui.separator();
        ui.add_space(3.);
        changed |= setting_switch(
            ui,
            p,
            &mut self.settings.confirm_queue,
            "Подтверждать удаление или замену очереди",
        );
        changed |= setting_switch(
            ui,
            p,
            &mut self.settings.confirm_exit,
            "Подтверждать выход во время воспроизведения",
        );
        if changed {
            self.changed();
        }
    }

    fn lyrics_settings(&mut self, ui: &mut Ui, p: Palette) {
        let mut changed = setting_switch(
            ui,
            p,
            &mut self.settings.lyrics_follow,
            "Прокручивать к текущей строке",
        );
        changed |= ui
            .add(
                egui::Slider::new(&mut self.settings.lyrics_size, 16.0..=36.0)
                    .step_by(1.0)
                    .suffix(" пт")
                    .text("Размер текста"),
            )
            .changed();
        changed |= ui
            .add(
                egui::Slider::new(&mut self.settings.lyrics_offset_ms, -5000..=5000)
                    .step_by(100.0)
                    .suffix(" мс")
                    .text("Опережение текста"),
            )
            .changed();
        if changed {
            self.lyric_focus = None;
            self.changed();
        }
    }

    fn connection_settings(&mut self, ui: &mut Ui, p: Palette) {
        ui.label(skin::heading("Apple Music", 16.));
        ui.label(RichText::new(self.connection_message()).color(p.dim));
        if let Connection::Ready {
            store: Some(store), ..
        } = &self.connection
        {
            let name = self
                .stores
                .iter()
                .find(|entry| &entry.id == store)
                .map_or(store.as_str(), |s| &s.name);
            ui.label(format!("Регион аккаунта · {name}"));
        }
        let connecting = matches!(self.connection, Connection::Connecting(_));
        let embedded_auth = match self.connection {
            Connection::Ready { embedded_auth, .. } | Connection::SignedOut { embedded_auth } => {
                embedded_auth
            }
            _ => false,
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!connecting, egui::Button::new("Переподключить ядро"))
                .clicked()
            {
                self.reconnect();
            }
            if ui
                .add_enabled(embedded_auth, egui::Button::new("Войти в Apple Music"))
                .clicked()
            {
                self.login.start();
                self.state = State::default();
                self.send(Command::Authenticate);
            }
        });
        if !embedded_auth
            && matches!(
                self.connection,
                Connection::Ready { .. } | Connection::SignedOut { .. }
            )
        {
            ui.label(
                RichText::new(
                    "Для входа внутри Juniper соберите amcore-juniper.exe из папки core-auth.",
                )
                .color(p.dim),
            );
        }

        ui.horizontal_wrapped(|ui| {
            ui.label("Регион обзора");
            self.storefront_picker(ui);
        });
        ui.add_space(10.);
        ui.separator();
        ui.add_space(7.);
        ui.label(skin::heading("Discord Rich Presence", 16.));
        let mut changed = setting_switch(
            ui,
            p,
            &mut self.settings.discord_enabled,
            "Показывать трек, обложку и прогресс в Discord",
        );
        if self.settings.discord_enabled {
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.settings.discord_id)
                        .hint_text("Discord Application ID")
                        .char_limit(20),
                )
                .changed();
            if !valid_application_id(self.settings.discord_id.trim()) {
                ui.label(
                    RichText::new("Укажите Application ID своего Discord-приложения.").color(p.dim),
                );
            }
        }
        if changed {
            self.changed();
            self.update_presence();
        }
    }

    fn advanced_settings(&mut self, ui: &mut Ui, p: Palette) {
        let connecting = matches!(self.connection, Connection::Connecting(_));
        let mut changed = setting_switch(
            ui,
            p,
            &mut self.settings.mini,
            "Открыть отдельный мини-плеер",
        );
        changed |= setting_switch(
            ui,
            p,
            &mut self.settings.mini_on_top,
            "Держать мини-плеер поверх остальных окон",
        );
        if changed {
            self.changed();
        }
        ui.add_space(10.0);
        ui.collapsing("Пути Native Core", |ui| {
            let paths = &mut self.settings.core;
            let mut changed = false;
            for (name, value) in [
                ("amcore.exe", &mut paths.exe), ("Папка данных", &mut paths.data),
                ("Папка runtime", &mut paths.runtime), ("Папка сессии", &mut paths.session),
            ] {
                ui.label(name);
                changed |= ui.add_sized([ui.available_width().min(580.0), 29.0],
                    egui::TextEdit::singleline(value).hint_text("Автоматически")).changed();
            }
            ui.label(RichText::new("Относительные пути считаются от папки Juniper. Новая папка сессии шифруется автоматически.").color(p.dim));
            if changed { self.changed(); }
            if ui.add_enabled(!connecting, egui::Button::new("Применить пути")).clicked() {
                self.reconnect();
            }
        });

        ui.add_space(10.);
        ui.collapsing("Сочетания клавиш", |ui| {
            self.shortcut_help(ui)
        });
    }

    fn audio_settings(&mut self, ui: &mut Ui, p: Palette) {
        ui.horizontal(|ui| {
            ui.label("Громкость");
            self.volume(ui, p, 140.);
        });
        let supports_aac = !matches!(self.connection, Connection::Ready { aac: false, .. });
        let last = self.settings.quality;
        ui.horizontal_wrapped(|ui| {
            ui.label("Качество");
            for quality in Quality::ALL {
                ui.add_enabled_ui(quality != Quality::Aac || supports_aac, |ui| {
                    ui.selectable_value(&mut self.settings.quality, quality, quality.label());
                });
            }
        });
        if self.settings.quality != last {
            self.changed();
        }
        ui.label(
            RichText::new(
                "Выбранное качество применяется при следующем запуске трека или перемотке.",
            )
            .color(p.dim),
        );
        if ui
            .add_enabled(
                matches!(self.state.status, Playback::Playing | Playback::Paused),
                egui::Button::new("Применить к текущему треку"),
            )
            .clicked()
        {
            self.send(Command::Seek {
                position: self.position(),
                quality: self.settings.quality,
            });
        }

        ui.add_space(6.);
        ui.separator();
        ui.add_space(3.);
        if setting_switch(
            ui,
            p,
            &mut self.settings.prewarm,
            "Подготавливать воспроизведение в фоне",
        ) {
            self.send(Command::Prewarm(self.settings.prewarm));
            self.changed();
        }
    }

    fn appearance_settings(&mut self, ui: &mut Ui, p: Palette) {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Тема");
            for (theme, name) in [
                (Theme::System, "Системная"),
                (Theme::Light, "Светлая"),
                (Theme::Dark, "Тёмная"),
            ] {
                changed |= ui
                    .selectable_value(&mut self.settings.appearance, theme, name)
                    .changed();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Акцент");
            changed |= ui
                .color_edit_button_srgb(&mut self.settings.accent)
                .changed();
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Плотность");
            changed |= ui
                .selectable_value(&mut self.settings.compact, false, "Обычная")
                .changed();
            changed |= ui
                .selectable_value(&mut self.settings.compact, true, "Компактная")
                .changed();
        });
        ui.add_space(6.);
        ui.separator();
        ui.add_space(3.);
        changed |= setting_switch(
            ui,
            p,
            &mut self.settings.cover_accent,
            "Акцент из обложки текущего трека",
        );
        changed |= setting_switch(ui, p, &mut self.settings.collapsed, "Свернуть боковое меню");
        changed |= setting_switch(ui, p, &mut self.settings.animations, "Анимации интерфейса");
        changed |= setting_switch(ui, p, &mut self.settings.glass, "Полупрозрачные панели");
        if changed {
            self.changed();
            ui.ctx().set_theme(skin::theme(self.settings.appearance));
        }
    }
}

fn setting_switch(ui: &mut Ui, p: Palette, value: &mut bool, label: &str) -> bool {
    let width = ui.available_width();
    let label_width = (width - 61.).max(20.);
    let galley = ui.painter().layout(
        label.into(),
        egui::FontId::proportional(14.),
        p.text,
        label_width,
    );
    let height = 36_f32.max(galley.size().y + 12.);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
    let clicked = response.clicked();
    if clicked {
        *value = !*value;
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *value, label)
    });
    if response.hovered() {
        ui.painter().rect_filled(rect, 7, p.tile);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            7,
            egui::Stroke::new(1_f32, p.accent),
            egui::StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        egui::pos2(rect.left() + 4., rect.center().y - galley.size().y * 0.5),
        galley,
        p.text,
    );
    let track = egui::Rect::from_center_size(rect.right_center() - vec2(23., 0.), vec2(38., 21.));
    ui.painter()
        .rect_filled(track, 11, if *value { p.accent } else { p.line });
    let knob_x = if *value {
        track.right() - 10.5
    } else {
        track.left() + 10.5
    };
    ui.painter().circle_filled(
        egui::pos2(knob_x, track.center().y),
        7.5,
        if *value { p.on_accent } else { p.dim },
    );
    clicked
}
