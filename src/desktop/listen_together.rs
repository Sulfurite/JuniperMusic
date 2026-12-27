//! Listen Together in the window: the service of [`crate::listen_together`] kept by [`Player`],
//! fed the player's state on every tick of the app's loop, its commands carried out on the
//! player, and the page of the `listen-together` package, drawn by the app.

use super::{
    Ui,
    controls::{Placeholder, activation_key},
    player::Player,
    preferences::Switch,
};
use crate::{
    engine::Connection,
    i18n::{t, tf},
    listen_together::{
        Command, Local, Permissions, Role, Service, Song, Status, default_network,
        protocol::{MAX_QUEUE, MAX_TEXT, MAX_TIME, MAX_URL},
    },
    model::{Playback, Track},
};
use dioxus::prelude::*;
use std::time::{SystemTime, UNIX_EPOCH};

/// The name the other side sees.
const NAME: &str = "Juniper";

/// The service, and what it changed in the guest's queue so it can be given back.
pub(super) struct Together {
    pub service: Service,
    /// The guest's own upcoming songs while the host's queue is shared.
    backup: Option<Vec<Track>>,
}

impl Default for Together {
    fn default() -> Self {
        Self::with_service(Service::new(default_network(), NAME))
    }
}

impl Together {
    pub fn with_service(service: Service) -> Self {
        Self { service, backup: None }
    }

    /// Autosave and shutdown must never make the host's queue permanent.
    pub fn restore_personal_queue(&self, upcoming: &mut Vec<Track>) {
        if let Some(own) = &self.backup {
            upcoming.clone_from(own);
        } else {
            upcoming.retain(|track| !track.room_hint);
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}

fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect()
}

/// A song of the player as the protocol carries it; `None` for what cannot be played from the catalogue.
fn song_of(track: &Track) -> Option<Song> {
    if !track.in_catalog() || track.id.len() > crate::listen_together::protocol::MAX_ID {
        return None;
    }
    let store_ok = (1..=8).contains(&track.store.len()) && track.store.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    Some(Song {
        id: track.id.clone(),
        store: if store_ok { track.store.clone() } else { "us".into() },
        title: clean(&track.title),
        artist: clean(&track.artist),
        album: clean(&track.album),
        duration: track.duration.min(MAX_TIME),
        art: track.art.clone().filter(|art| art.starts_with("https://") && art.len() <= MAX_URL && !art.chars().any(|c| c.is_whitespace() || c.is_control())
            && !crate::catalog::artwork_url(art, 128).is_some_and(|url| crate::catalog::private_artwork(&url))),
    })
}

/// A song from the peer as a track of this player, in this account's storefront when it is known.
fn track_of(player: &Player, song: &Song) -> Track {
    let store = match &player.connection {
        Connection::Ready { store: Some(store), .. } => store.clone(),
        _ => song.store.clone(),
    };
    Track {
        id: song.id.clone(),
        store,
        title: song.title.clone(),
        artist: song.artist.clone(),
        album: song.album.clone(),
        duration: song.duration,
        art: song.art.clone(),
        ..Track::default()
    }
}

/// The player as the session sees it.
fn local(player: &Player) -> Local {
    let status = player.state.status;
    let song = if player.radio.is_none() { player.settings.queue.current.as_ref().and_then(song_of) } else { None };
    Local {
        song,
        position: player.position(),
        playing: matches!(status, Playback::Playing | Playback::Buffering),
        buffering: status == Playback::Buffering,
        queue: player.settings.queue.upcoming.iter().filter_map(song_of).take(MAX_QUEUE).collect(),
    }
}

fn remove_hint(player: &mut Player) {
    player.settings.queue.upcoming.retain(|track| !track.room_hint);
}

/// Carries out what the session asks of the player.
pub(super) fn apply(player: &mut Player, command: Command) {
    match command {
        Command::Play { song, position, playing } => {
            if !player.playable() {
                player.notice(t("Подключите Apple Music в настройках."));
                return;
            }
            let track = track_of(player, &song);
            let track = player.settings.queue.start(track);
            player.launch_at(track, position);
            if !playing {
                player.toggle();
            }
        }
        Command::Seek(position) => player.seek_from_lyrics(position),
        Command::SetPlaying(on) => {
            if player.playback_running() != on {
                player.toggle();
            }
        }
        Command::Next => player.next(false),
        Command::Previous => player.previous(),
        Command::ReplaceQueue(songs) => {
            remove_hint(player);
            let tracks = songs.iter().map(|song| track_of(player, song)).collect();
            let own = std::mem::replace(&mut player.settings.queue.upcoming, tracks);
            player.together.backup.get_or_insert(own);
            player.changed();
        }
        Command::Upcoming(next) => {
            remove_hint(player);
            if let Some(song) = next
                && player.settings.queue.upcoming.first().is_none_or(|track| track.id != song.id)
            {
                let mut track = track_of(player, &song);
                track.room_hint = true;
                player.settings.queue.upcoming.insert(0, track);
            }
            player.changed();
        }
        Command::OwnQueue => {
            remove_hint(player);
            if let Some(own) = player.together.backup.take() {
                player.settings.queue.upcoming = own;
            }
            player.changed();
        }
        Command::Notice(text) => player.notice(text),
    }
}

fn apply_all(player: &mut Player, commands: Vec<Command>) {
    for command in commands {
        apply(player, command);
    }
}

/// One tick of the app's loop: (the page changed, playback changed).
pub(super) fn sync(player: &mut Player) -> (bool, bool) {
    if !player.together.service.active() {
        return (false, false);
    }
    if !player.settings.extensions.listen_together {
        // The package was turned off: leave the room.
        let commands = player.together.service.disconnect();
        apply_all(player, commands);
        return (true, true);
    }
    let local = local(player);
    let poll = player.together.service.poll(now(), &local);
    let playback = !poll.commands.is_empty();
    apply_all(player, poll.commands);
    (poll.changed || playback, playback)
}

fn status_text(status: &Status, role: Option<Role>) -> String {
    match status {
        Status::Off => t("Вы ни с кем не слушаете.").into(),
        Status::Opening => t("Открываем комнату…").into(),
        Status::Waiting => t("Комната открыта. Ждём гостя…").into(),
        Status::Joining => t("Подключаемся к комнате…").into(),
        Status::Connected if role == Some(Role::Host) => t("Гость слушает вместе с вами.").into(),
        Status::Connected => t("Вы слушаете вместе с хостом.").into(),
        Status::Reconnecting { attempt } => tf("Связь прервалась. Переподключаемся (попытка {} из 5)…", &[&attempt]),
        Status::Failed(reason) => reason.clone(),
    }
}

fn status_key(status: &Status) -> &'static str {
    match status {
        Status::Off => "off",
        Status::Opening | Status::Joining => "connecting",
        Status::Waiting => "waiting",
        Status::Connected => "connected",
        Status::Reconnecting { .. } => "reconnecting",
        Status::Failed(_) => "failed",
    }
}

fn seconds(ms: i64) -> String {
    let sign = if ms > 0 { "+" } else if ms < 0 { "−" } else { "" };
    let number = format!("{sign}{:.1}", ms.unsigned_abs() as f64 / 1000.0);
    // A decimal comma in Russian, a point in English.
    let number = if crate::i18n::current() == crate::i18n::Language::Russian { number.replace('.', ",") } else { number };
    tf("{} с", &[&number])
}

fn copy_code(ui: Ui, code: String) {
    spawn(async move {
        let copied = tokio::task::spawn_blocking(move || crate::desktop::clipboard().and_then(|mut clipboard| clipboard.set_text(code)))
            .await
            .is_ok_and(|result| result.is_ok());
        ui.update(|player| player.notice(if copied { t("Код комнаты скопирован.") } else { t("Не удалось скопировать код.") }));
    });
}

fn join(ui: Ui, code: String, mut error: Signal<Option<&'static str>>) {
    ui.update(|player| match player.together.service.join(&code) {
        Ok(commands) => {
            error.set(None);
            apply_all(player, commands);
        }
        Err(reason) => error.set(Some(reason)),
    });
}

fn set_permissions(ui: Ui, change: impl FnOnce(&mut Permissions)) {
    ui.update(|player| {
        let mut permissions = player.together.service.permissions();
        change(&mut permissions);
        player.together.service.set_permissions(permissions);
    });
}

/// Opens a room on `player` over an in-process network with a guest in it, for tests and the
/// catalogue's preview. Keep the guest it returns: dropping it says goodbye.
#[cfg(test)]
pub(super) fn host_with_guest(player: &mut Player, permissions: Permissions) -> Service {
    let network = crate::listen_together::MemoryNetwork::default();
    player.settings.extensions.listen_together = true;
    player.settings.extensions.plugins.entry("listen-together".into()).or_default().enabled = true;
    player.together = Together::with_service(Service::new(Box::new(network.clone()), NAME));
    player.together.service.set_permissions(permissions);
    player.together.service.create_room();
    let mut guest = Service::new(Box::new(network), "Гость");
    let code = player.together.service.code().expect("the room has a code").to_owned();
    guest.join(&code).expect("a fresh code is valid");
    for _ in 0..5 {
        let (time, state) = (now(), local(player));
        player.together.service.poll(time, &state);
        guest.poll(time, &Local::default());
    }
    guest
}

/// The package's page: create or join a room, then the session.
#[component]
pub(super) fn Panel() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let mut code = use_signal(String::new);
    let error = use_signal(|| None::<&'static str>);
    let player = ui.player.peek();
    let service = &player.together.service;
    let status = service.status().clone();
    let role = service.role();
    let room = service.code().map(str::to_owned);
    let room_text = room.clone().unwrap_or_default();
    let peer = service.peer().map(str::to_owned);
    let drift = service.drift();
    let rtt = service.rtt();
    let permissions = service.permissions();
    drop(player);
    let active = role.is_some();
    let text = status_text(&status, role);
    let typed = code();
    rsx! {
        div { class: "together", "data-status": status_key(&status), "data-role": match role { Some(Role::Host) => "host", Some(Role::Guest) => "guest", None => "none" },
            p { class: "together-status", role: "status",
                span { class: "together-dot", "aria-hidden": "true" }
                span { class: "together-status-text", "{text}" }
            }
            if !active {
                div { class: "together-card together-create",
                    h2 { {t("Создать комнату")} }
                    p { class: "together-hint", {t("Друг введёт код и будет слышать то же, что и вы, в ту же секунду.")} }
                    div { class: "together-row",
                        button { class: "button primary together-create-button", r#type: "button",
                            onclick: move |_| ui.update(|player| {
                                let commands = player.together.service.create_room();
                                apply_all(player, commands);
                            }),
                            onkeydown: move |event| if activation_key(&event) {
                                ui.update(|player| {
                                    let commands = player.together.service.create_room();
                                    apply_all(player, commands);
                                });
                            },
                            {t("Создать комнату")}
                        }
                    }
                }
                div { class: "together-card together-join",
                    h2 { {t("Войти по коду")} }
                    div { class: "together-row",
                        span { class: "native-field",
                            Placeholder { text: t("Код комнаты"), shown: typed.is_empty() }
                            input { r#type: "text", class: "together-code-input", "aria-label": t("Код комнаты"), maxlength: "9",
                                autocomplete: "off", value: "{typed}",
                                oninput: move |event| code.set(event.value().to_uppercase()),
                                onkeydown: move |event| {
                                    event.stop_propagation();
                                    if event.key() == Key::Enter {
                                        join(ui, code(), error);
                                    }
                                },
                            }
                        }
                        button { class: "button primary together-join-button", r#type: "button", disabled: typed.trim().is_empty(),
                            onclick: move |_| join(ui, code(), error),
                            {t("Войти")}
                        }
                    }
                    if let Some(reason) = error() {
                        p { class: "together-hint together-error", role: "alert", "{reason}" }
                    }
                }
            } else {
                if role == Some(Role::Host) {
                    div { class: "together-card together-room",
                        h2 { {t("Код комнаты")} }
                        div { class: "together-row",
                            span { class: "together-code", "{room_text}" }
                            button { class: "button together-copy", r#type: "button", disabled: room.is_none(),
                                onclick: move |_| if let Some(room) = room.clone() { copy_code(ui, room) },
                                {t("Копировать")}
                            }
                        }
                        p { class: "together-hint", {t("Передайте код другу: он введёт его в «Войти по коду».")} }
                        Switch { label: t("Гость может управлять"), hint: t("Пауза, перемотка и смена песни у гостя меняют их и у вас.").to_owned(),
                            checked: permissions.guest_control,
                            change: move |on: bool| set_permissions(ui, |permissions| permissions.guest_control = on),
                        }
                        Switch { label: t("Общая очередь"), hint: t("Очередь гостя повторяет вашу, пока он в комнате.").to_owned(),
                            checked: permissions.shared_queue,
                            change: move |on: bool| set_permissions(ui, |permissions| permissions.shared_queue = on),
                        }
                    }
                }
                div { class: "together-card together-session",
                    if role == Some(Role::Guest) {
                        h2 { {tf("Комната {}", &[&room_text])} }
                    } else {
                        h2 { {t("Сеанс")} }
                    }
                    div { class: "together-facts",
                        div { class: "together-peer",
                            span { if role == Some(Role::Host) { {t("Гость")} } else { {t("Хост")} } }
                            span { {peer.clone().unwrap_or_else(|| t("не подключён").into())} }
                        }
                        div { class: "together-drift",
                            span { {t("Расхождение")} }
                            span { "{drift.map_or_else(|| \"—\".to_owned(), seconds)}" }
                        }
                        if let Some(rtt) = rtt {
                            div { class: "together-rtt",
                                span { {t("Задержка")} }
                                span { {tf("{} мс", &[&rtt])} }
                            }
                        }
                        if role == Some(Role::Guest) {
                            div { class: "together-control",
                                span { {t("Управление")} }
                                span { if permissions.guest_control { {t("Хост разрешил вам управлять")} } else { {t("Только у хоста")} } }
                            }
                        }
                    }
                    div { class: "together-row",
                        button { class: "button together-leave", r#type: "button",
                            onclick: move |_| ui.update(|player| {
                                let commands = player.together.service.disconnect();
                                apply_all(player, commands);
                            }),
                            if role == Some(Role::Host) { {t("Закрыть комнату")} } else { {t("Отключиться")} }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listen_together::{Local as SessionLocal, Service, protocol::tests::song};
    use crate::model::Settings;
    use dioxus::native::{DioxusDocument, DocumentConfig};

    thread_local! {
        static FIXTURE: std::cell::RefCell<Option<Player>> = const { std::cell::RefCell::new(None) };
    }

    fn provide() -> Ui {
        let player = use_hook(|| CopyValue::new(FIXTURE.with(|slot| slot.borrow_mut().take()).expect("fixture player")));
        use_context_provider(|| Ui {
            player,
            structure: Signal::new(0),
            playback: Signal::new(0),
            queue: Signal::new(0),
            rail: Signal::new(None),
            menu: Signal::new(None),
            search: Signal::new(crate::desktop::search::Search::default()),
        })
    }

    fn app() -> Element {
        provide();
        rsx! { Panel {} }
    }

    fn render(player: Player) -> DioxusDocument {
        FIXTURE.with(|slot| *slot.borrow_mut() = Some(player));
        let mut doc = DioxusDocument::new(VirtualDom::new(app), DocumentConfig::default());
        for css in [
            include_str!("style.css"),
            include_str!("native.css"),
            include_str!("blitz.css"),
            include_str!("settings.css"),
            include_str!("../../assets/plugins/listen-together/listen-together.css"),
        ] {
            doc.create_head_element("style", &[], &Some(css.into()));
        }
        doc.initial_build();
        doc.resolve(0.0);
        doc
    }

    fn texts(doc: &DioxusDocument, selector: &str) -> Vec<String> {
        doc.query_selector_all(selector).unwrap().into_iter().map(|id| doc.get_node(id).unwrap().text_content().trim().to_owned()).collect()
    }

    fn count(doc: &DioxusDocument, selector: &str) -> usize {
        doc.query_selector_all(selector).unwrap().len()
    }

    fn player(network: &crate::listen_together::MemoryNetwork) -> Player {
        let mut settings = Settings::default();
        settings.discord_enabled = false;
        settings.extensions.listen_together = true;
        let mut player = Player::from_settings(settings, std::env::temp_dir().join("juniper-together-settings.json"), None);
        player.together = Together::with_service(Service::new(Box::new(network.clone()), NAME));
        player
    }

    #[test]
    fn the_page_offers_a_room_and_a_code_field() {
        let network = crate::listen_together::MemoryNetwork::default();
        let doc = render(player(&network));
        assert_eq!(texts(&doc, ".together-status-text"), ["Вы ни с кем не слушаете."]);
        assert_eq!(texts(&doc, ".together-card h2"), ["Создать комнату", "Войти по коду"]);
        assert_eq!(texts(&doc, ".together-create-button"), ["Создать комнату"]);
        assert_eq!(count(&doc, ".together-code-input"), 1);
        assert_eq!(count(&doc, ".together-leave"), 0);
    }

    #[test]
    fn the_host_sees_the_code_the_guest_and_the_switches() {
        let network = crate::listen_together::MemoryNetwork::default();
        let mut host = player(&network);
        let _guest = host_with_guest(&mut host, Permissions { guest_control: true, shared_queue: false });
        let code = host.together.service.code().unwrap().to_owned();
        assert_eq!(host.together.service.status(), &Status::Connected);

        let doc = render(host);
        assert_eq!(texts(&doc, ".together[data-role=\"host\"][data-status=\"connected\"] .together-status-text"), ["Гость слушает вместе с вами."]);
        assert_eq!(texts(&doc, ".together-code"), [code]);
        assert_eq!(texts(&doc, ".together-copy"), ["Копировать"]);
        assert_eq!(texts(&doc, ".together-peer span"), ["Гость", "Гость"]);
        assert_eq!(texts(&doc, ".together-room .setting-label"), ["Гость может управлять", "Общая очередь"]);
        let switches = doc.query_selector_all(".together-room .toggle-switch").unwrap();
        let checked = switches.iter().map(|id| doc.get_node(*id).unwrap().attr(blitz_dom::LocalName::from("aria-checked")).unwrap_or_default().to_owned()).collect::<Vec<_>>();
        assert_eq!(checked, ["true", "false"]);
        assert_eq!(texts(&doc, ".together-leave"), ["Закрыть комнату"]);
        assert_eq!(count(&doc, ".together-create"), 0);
    }

    #[test]
    fn the_guest_sees_its_room_drift_and_who_controls() {
        let network = crate::listen_together::MemoryNetwork::default();
        let mut host = Service::new(Box::new(network.clone()), "Хост");
        host.create_room();
        host.poll(1_700_000_000_000, &SessionLocal::default());
        let mut guest = player(&network);
        guest.together.service.join(host.code().unwrap()).unwrap();
        let local = SessionLocal { song: Some(song("1")), position: 1_000, playing: true, buffering: false, queue: Vec::new() };
        for step in 0..5 {
            guest.together.service.poll(1_700_000_000_000 + step * 100, &SessionLocal::default());
            host.poll(1_700_000_000_000 + step * 100, &local);
        }
        assert_eq!(guest.together.service.status(), &Status::Connected);
        let doc = render(guest);
        assert_eq!(texts(&doc, ".together[data-role=\"guest\"] .together-status-text"), ["Вы слушаете вместе с хостом."]);
        assert_eq!(texts(&doc, ".together-session h2"), [format!("Комната {}", host.code().unwrap())]);
        assert_eq!(texts(&doc, ".together-peer span"), ["Хост", "Хост"]);
        assert_eq!(texts(&doc, ".together-control span").last().map(String::as_str), Some("Только у хоста"));
        assert_eq!(texts(&doc, ".together-leave"), ["Отключиться"]);
        assert_eq!(count(&doc, ".together-room"), 0, "no code card or switches for the guest");
    }

    #[test]
    fn autosave_keeps_personal_queue_even_after_reordering_and_shared_queue() {
        let mut p = player(&crate::listen_together::MemoryNetwork::default());
        let own = track_of(&p, &song("2"));
        apply(&mut p, Command::Upcoming(Some(song("2"))));
        p.settings.queue.upcoming.insert(0, own.clone());
        assert_eq!(p.settings_snapshot().queue.upcoming, std::slice::from_ref(&own));
        apply(&mut p, Command::ReplaceQueue(vec![song("4")]));
        assert_eq!(p.settings_snapshot().queue.upcoming, std::slice::from_ref(&own));
        assert_eq!(p.settings.queue.upcoming[0].id, "4");
        apply(&mut p, Command::OwnQueue);
        assert_eq!(p.settings.queue.upcoming, [own]);
    }

    #[test]
    fn commands_reach_the_player_and_the_guests_queue_comes_back() {
        let network = crate::listen_together::MemoryNetwork::default();
        let mut player = player(&network);
        let own = Track { id: "60".into(), store: "us".into(), title: "Своя".into(), ..Track::default() };
        player.settings.queue.upcoming = vec![own.clone()];
        apply(&mut player, Command::Upcoming(Some(song("2"))));
        assert_eq!(player.settings.queue.upcoming.iter().map(|track| track.id.as_str()).collect::<Vec<_>>(), ["2", "60"]);
        apply(&mut player, Command::Upcoming(Some(song("3"))));
        assert_eq!(player.settings.queue.upcoming.iter().map(|track| track.id.as_str()).collect::<Vec<_>>(), ["3", "60"], "the old hint goes");
        apply(&mut player, Command::ReplaceQueue(vec![song("4"), song("5")]));
        assert_eq!(player.settings.queue.upcoming.iter().map(|track| track.id.as_str()).collect::<Vec<_>>(), ["4", "5"]);
        apply(&mut player, Command::OwnQueue);
        assert_eq!(player.settings.queue.upcoming, [own]);
        // Without Apple Music the player says so instead of starting anything.
        apply(&mut player, Command::Play { song: song("9"), position: 0, playing: true });
        assert_eq!(player.notice.map(|(text, _)| text), Some("Подключите Apple Music в настройках."));
        assert_eq!(player.generation, 0);

        let track = Track { id: "123".into(), store: "US".into(), title: "a\nb".into(), art: Some("http://x".into()), ..Track::default() };
        let song = song_of(&track).unwrap();
        assert_eq!((song.store.as_str(), song.title.as_str(), song.art.as_deref()), ("us", "ab", None));
        song.validate().unwrap();
        assert!(song_of(&Track { id: "i.abc".into(), ..Track::default() }).is_none(), "library-only songs are not shared");
        assert_eq!(seconds(-300), "−0,3 с");
        assert_eq!(seconds(1_250), "+1,2 с");
    }
}
