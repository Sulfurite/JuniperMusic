//! A small, focusable search popup on the existing Win32 message thread.
//! The player HWND is never shown or resized. The edit control handles IME,
//! keyboard layouts, selection and clipboard operations natively.
use super::OverlayEvent;
use crate::{catalog::Page, i18n::t, model::Track};
use std::{cell::RefCell, mem::size_of, sync::Once};
use tokio::sync::mpsc::UnboundedSender;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

const LIMIT: usize = 8;
const WIDTH: i32 = 740;
const TOP: i32 = 51;
const HEADING: i32 = 30;
const ROW: i32 = 35;
const FOOT: i32 = 42;
const INPUT_X: i32 = 16;
const INPUT_Y: i32 = 15;
const TABS: [(i32, i32); 2] = [(6, 106), (116, 102)];
const BG: COLORREF = COLORREF(0x00191919);
const WHITE: COLORREF = COLORREF(0x00eeeeee);
const TEXT: COLORREF = COLORREF(0x00c8c8c8);
const MUTED: COLORREF = COLORREF(0x009d9d9d);
const LINE: COLORREF = COLORREF(0x00303030);
const SELECTED: COLORREF = COLORREF(0x002b2b2b);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::desktop::lyrics_overlay) enum Action { Play, Pause, Next, Lyrics }

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Play => t("Воспроизвести"),
            Self::Pause => t("Пауза"),
            Self::Next => t("Следующий трек"),
            Self::Lyrics => t("Текст поверх окон"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Play | Self::Pause => t("Пробел"),
            Self::Next => "Ctrl+→",
            Self::Lyrics => "Enter",
        }
    }
}

#[derive(Default)]
pub(in crate::desktop::lyrics_overlay) struct Home {
    actions: Vec<Action>,
    recent: Vec<Track>,
}

impl Home {
    pub(in crate::desktop::lyrics_overlay) fn from_player(player: &crate::desktop::player::Player) -> Self {
        let state = crate::desktop::tray::TrayState::from_player(player, true);
        let mut actions = Vec::new();
        if state.can_toggle {
            actions.push(if state.playing { Action::Pause } else { Action::Play });
        }
        if state.can_next { actions.push(Action::Next); }
        if actions.len() < 2 { actions.push(Action::Lyrics); }
        let mut recent = Vec::new();
        if player.has_catalog() {
            for track in player.settings.queue.recent() {
                if track.playable() && !recent.iter().any(|other: &Track| other.same_song(track)) {
                    recent.push(track.clone());
                    if recent.len() == LIMIT - actions.len() { break; }
                }
            }
        }
        Self { actions, recent }
    }
}

pub(in crate::desktop::lyrics_overlay) fn songs(page: &Page) -> Vec<Track> {
    let mut tracks: Vec<Track> = Vec::new();
    for track in page.groups.iter().flat_map(|group| &group.tracks) {
        if track.playable() && !tracks.iter().any(|other| other.same_song(track)) {
            tracks.push(track.clone());
            if tracks.len() == LIMIT { break; }
        }
    }
    tracks
}

#[derive(Default)]
struct Matches {
    id: u64,
    library: bool,
    empty: bool,
    actions: Vec<Action>,
    tracks: Vec<Track>,
    selected: usize,
    message: &'static str,
}

impl Matches {
    fn count(&self) -> usize { self.actions.len() + self.tracks.len() }

    fn tracks_y(&self) -> i32 {
        TOP + HEADING + if self.actions.is_empty() { 0 } else { HEADING + ROW * self.actions.len() as i32 }
    }

    fn bottom(&self) -> i32 {
        let end = if self.tracks.is_empty() && !self.actions.is_empty() {
            TOP + HEADING + ROW * self.actions.len() as i32
        } else {
            self.tracks_y() + ROW * self.tracks.len().max(1) as i32
        };
        end + 7
    }

    fn hit(&self, y: i32) -> Option<usize> {
        let action = y - TOP - HEADING;
        if action >= 0 && action < self.actions.len() as i32 * ROW {
            return Some((action / ROW) as usize);
        }
        let track = y - self.tracks_y();
        (track >= 0 && track < self.tracks.len() as i32 * ROW)
            .then(|| self.actions.len() + (track / ROW) as usize)
    }

    fn begin(&mut self, empty: bool) {
        self.id += 1;
        self.empty = empty;
        self.actions.clear();
        self.tracks.clear();
        self.selected = 0;
        self.message = if empty { t("Введите название трека или имя артиста") } else { t("Ищем…") };
    }

    fn receive(&mut self, id: u64, result: Result<Vec<Track>, &'static str>) {
        if id != self.id { return; }
        match result {
            Ok(tracks) => {
                let previous=self.selected.checked_sub(self.actions.len()).and_then(|i|self.tracks.get(i));
                let mut tracks=tracks;
                if let Some(song)=previous{
                    let index=tracks.iter().position(|t|t.same_song(song)).unwrap_or_else(||{
                        if tracks.len()==LIMIT {tracks.pop();}
                        tracks.push(song.clone());
                        tracks.len()-1
                    });
                    self.selected=index+self.actions.len();
                }
                self.tracks = tracks;
                self.message = t("Ничего не найдено");
            }
            Err(message) => self.message = message,
        }
    }
}

struct Popup {
    hwnd: HWND,
    input: HWND,
    events: UnboundedSender<OverlayEvent>,
    rows: Matches,
    dpi: i32,
    fonts: [HFONT; 4],
    background: HBRUSH,
    buffer: Option<super::DibSurface>,
}

thread_local! {
    static POPUP: RefCell<Option<Popup>> = const { RefCell::new(None) };
}

fn handles() -> Option<(HWND, HWND)> {
    POPUP.with_borrow(|slot| slot.as_ref().map(|p| (p.hwnd, p.input)))
}

fn px(value: i32, dpi: i32) -> i32 { (value * dpi + 48) / 96 }

// Keep the full set of actions reachable on smaller displays and at high scaling.
const MAX_HEIGHT: i32 = TOP + 2 * HEADING + ROW * LIMIT as i32 + FOOT + 8;

fn fit_dpi(dpi: u32, work: RECT) -> i32 {
    let width = work.right - work.left;
    let height = work.bottom - work.top;
    if width <= 0 || height <= 0 { return dpi.max(96) as i32; }
    (dpi.max(96) as i32).min((width - 24) * 96 / WIDTH)
        .min((height - 24) * 96 / MAX_HEIGHT).max(48)
}

fn create(events: UnboundedSender<OverlayEvent>, work: RECT) -> windows::core::Result<Popup> {
    static REGISTER: Once = Once::new();
    let class = w!("JuniperQuickSearch");
    // SAFETY: Popup and its child are owned by this message thread until shutdown.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        REGISTER.call_once(|| {
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class,
                ..Default::default()
            });
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW, class, w!("Juniper Music"), WS_POPUP | WS_CLIPCHILDREN,
            work.left, work.top, WIDTH, 160, None, None, Some(instance), None,
        )?;
        let dpi = fit_dpi(GetDpiForWindow(hwnd), work);
        let input = match CreateWindowExW(
            WINDOW_EX_STYLE::default(), w!("EDIT"), w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            px(INPUT_X, dpi), px(INPUT_Y, dpi), px(WIDTH - 2 * INPUT_X, dpi), px(23, dpi),
            Some(hwnd), None, Some(instance), None,
        ) {
            Ok(input) => input,
            Err(err) => { let _ = DestroyWindow(hwnd); return Err(err); }
        };
        let fonts = [
            (16, 500, w!("Segoe UI")), (14, 500, w!("Segoe UI")),
            (13, 500, w!("Segoe UI")), (14, 400, w!("Segoe MDL2 Assets")),
        ].map(|(size, weight, face)| {
            CreateFontW(-px(size, dpi), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, face)
        });
        SendMessageW(input, WM_SETFONT, Some(WPARAM(fonts[0].0 as usize)), None);
        const EM_SETLIMITTEXT: u32 = 0x00c5;
        SendMessageW(input, EM_SETLIMITTEXT, Some(WPARAM(180)), None);
        Ok(Popup {
            hwnd, input, events, dpi, fonts, rows: Matches::default(),
            background: CreateSolidBrush(BG), buffer: super::DibSurface::new(px(WIDTH, dpi), px(MAX_HEIGHT, dpi)),
        })
    }
}

fn fit_rows() {
    let Some((hwnd, input, dpi, bottom, empty)) = POPUP.with_borrow(|slot| {
        slot.as_ref().map(|p| (p.hwnd, p.input, p.dpi, p.rows.bottom(), p.rows.empty))
    }) else { return };
    let width = px(WIDTH, dpi);
    let height = px(bottom + FOOT, dpi);
    unsafe {
        // Keep a native caret while the parent paints the empty-field hint.
        let edit_width = if empty { 3 } else { WIDTH - 2 * INPUT_X };
        let _ = SetWindowPos(input, None, 0, 0, px(edit_width, dpi), px(23, dpi),
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = SetWindowPos(hwnd, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, px(32, dpi), px(32, dpi));
        if SetWindowRgn(hwnd, Some(region), false) == 0 { let _ = DeleteObject(HGDIOBJ(region.0)); }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub(super) fn toggle(events: &UnboundedSender<OverlayEvent>) {
    // No thread-local borrow is held across focus changes or synchronous messages.
    unsafe {
        if let Some((hwnd, _)) = handles() && IsWindowVisible(hwnd).as_bool() {
            dismiss();
            return;
        }
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() { return; }
        let work = info.rcWork;
        // Recreate fonts and the backing surface only when the target monitor
        // changes scale. Do not reuse ids of in-flight queries from the old popup.
        let previous = POPUP.with_borrow(|slot| {
            slot.as_ref().map(|p| (p.hwnd, p.dpi, p.rows.id, p.rows.library))
        });
        if let Some((hwnd, dpi, _, _)) = previous {
            let _ = SetWindowPos(hwnd, None, work.left, work.top, 0, 0,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE);
            if fit_dpi(GetDpiForWindow(hwnd), work) != dpi { shutdown(); }
        }
        if handles().is_none() {
            let Ok(mut popup) = create(events.clone(), work) else {
                crate::journal::warn("quick-search", "could not create search window");
                return;
            };
            if let Some((_, _, id, library)) = previous {
                popup.rows.id = id;
                popup.rows.library = library;
            }
            POPUP.set(Some(popup));
        }
        let Some((hwnd, input, dpi)) = POPUP.with_borrow(|slot| {
            slot.as_ref().map(|p| (p.hwnd, p.input, p.dpi))
        }) else { return };
        let width = px(WIDTH, dpi);
        let height = px(MAX_HEIGHT, dpi);
        let x = work.left + (work.right - work.left - width).max(0) / 2;
        let y = work.top + (work.bottom - work.top - height).max(0) / 3;
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE);
        if GetWindowTextLengthW(input) == 0 {
            query(false);
        } else {
            // The edit sends EN_CHANGE synchronously, which requests the home rows.
            let _ = SetWindowTextW(input, w!(""));
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(input));
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn dismiss() {
    let Some((hwnd, _)) = handles() else { return };
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() { return; }
    POPUP.with_borrow_mut(|slot| {
        if let Some(p) = slot {
            p.rows.begin(true);
            let _ = p.events.send(OverlayEvent::DismissSearch);
        }
    });
    unsafe { let _ = ShowWindow(hwnd, SW_HIDE); }
}

pub(super) fn shutdown() {
    let Some(p) = POPUP.take() else { return };
    unsafe {
        let _ = DestroyWindow(p.hwnd);
        for font in p.fonts { let _ = DeleteObject(HGDIOBJ(font.0)); }
        let _ = DeleteObject(HGDIOBJ(p.background.0));
    }
}

fn query(change_source: bool) {
    let Some((_, input)) = handles() else { return };
    let mut text = [0; 181];
    let n = unsafe { GetWindowTextW(input, &mut text) } as usize;
    let term = String::from_utf16_lossy(&text[..n]).trim().to_owned();
    POPUP.with_borrow_mut(|slot| {
        if let Some(p) = slot {
            if change_source { p.rows.library = !p.rows.library; }
            p.rows.begin(term.is_empty());
            let _ = p.events.send(OverlayEvent::Query(p.rows.id, term, p.rows.library));
        }
    });
    fit_rows();
}

pub(super) fn home(id: u64, home: Home) {
    let changed = POPUP.with_borrow_mut(|slot| {
        let Some(p) = slot else { return false };
        if p.rows.id != id || !p.rows.empty { return false; }
        p.rows.actions = home.actions;
        p.rows.tracks = home.recent;
        true
    });
    if changed { fit_rows(); }
}

pub(super) fn results(id: u64, result: Result<Vec<Track>, &'static str>) {
    let changed = POPUP.with_borrow_mut(|slot| {
        let Some(p) = slot else { return false };
        if p.rows.id != id { return false; }
        p.rows.receive(id, result);
        true
    });
    if changed { fit_rows(); }
}

fn activate(index: Option<usize>) {
    let next = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let sent = POPUP.with_borrow(|slot| {
        let p = slot.as_ref()?;
        let i = index.unwrap_or(p.rows.selected);
        if let Some(&action) = p.rows.actions.get(i) {
            return p.events.send(OverlayEvent::QuickAction(action)).ok();
        }
        let track = p.rows.tracks.get(i - p.rows.actions.len())?;
        p.events.send(OverlayEvent::Play(Box::new(track.clone()), next)).ok()
    });
    if sent.is_some() { dismiss(); }
}

pub(super) fn key(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN { return false; }
    let Some((hwnd, input)) = handles() else { return false };
    if msg.hwnd != input && msg.hwnd != hwnd { return false; }
    match VIRTUAL_KEY(msg.wParam.0 as u16) {
        VK_SPACE | VK_RIGHT => {
            let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
            let index = POPUP.with_borrow(|slot| {
                slot.as_ref()?.rows.actions.iter().position(|a| match a {
                    Action::Play | Action::Pause => msg.wParam.0 == VK_SPACE.0 as usize && !ctrl,
                    Action::Next => msg.wParam.0 == VK_RIGHT.0 as usize && ctrl,
                    Action::Lyrics => false,
                })
            });
            if index.is_none() { return false; }
            activate(index);
        }
        VK_ESCAPE => dismiss(),
        VK_RETURN => activate(None),
        VK_TAB => { if msg.lParam.0 & (1 << 30) == 0 { query(true); } }
        VK_UP | VK_DOWN => {
            POPUP.with_borrow_mut(|slot| {
                if let Some(p) = slot {
                    let delta = if msg.wParam.0 == VK_UP.0 as usize { -1 } else { 1 };
                    p.rows.selected = p.rows.selected.saturating_add_signed(delta)
                        .min(p.rows.count().saturating_sub(1));
                }
            });
            unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
        }
        _ => return false,
    }
    true
}

fn paint(p: &Popup, dc: HDC) {
    let scale = |x| px(x, p.dpi);
    let rect = |x, y, w, h| RECT { left: scale(x), top: scale(y), right: scale(x+w), bottom: scale(y+h) };
    let bottom = p.rows.bottom();
    let height = bottom + FOOT;
    // SAFETY: all drawing uses the paint DC or a private memory DC on its owning thread.
    unsafe {
        let saved = SaveDC(dc);
        SetBkMode(dc, TRANSPARENT);
        SelectObject(dc, GetStockObject(NULL_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        let fill = |x, y, width, height, radius, color| {
            SetDCBrushColor(dc, color);
            let area = rect(x, y, width, height);
            let d = scale(radius * 2);
            let _ = RoundRect(dc, area.left, area.top, area.right + 1, area.bottom + 1, d, d);
        };
        let label = |text: &str, mut area: RECT, font: usize, color, align| {
            SetTextColor(dc, color);
            SelectObject(dc, HGDIOBJ(p.fonts[font].0));
            let mut utf16: Vec<_> = text.encode_utf16().collect();
            DrawTextW(dc, &mut utf16, &mut area, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | align);
        };
        let line = |y| {
            SetDCBrushColor(dc, LINE);
            FillRect(dc, &rect(6, y, WIDTH-12, 1), HBRUSH(GetStockObject(DC_BRUSH).0));
        };
        // One quiet surface, a single highlighted row and the two search scopes.
        FillRect(dc, &rect(0, 0, WIDTH, height), p.background);
        fill(0, 0, WIDTH, height, 16, COLORREF(0x00343434));
        fill(1, 1, WIDTH-2, height-2, 15, BG);
        if p.rows.empty {
            let hint = if p.rows.library { t("Поиск в медиатеке") } else { t("Поиск в Apple Music") };
            label(hint, rect(INPUT_X + 4, 0, WIDTH - 40, TOP), 0, MUTED, DT_LEFT);
        }
        line(TOP - 1);
        let row = |index, y, icon: &str, name: &str, detail: &str, key: bool| {
            let selected = p.rows.selected == index;
            if selected { fill(5, y, WIDTH-10, ROW, 9, SELECTED); }
            let color = if selected { WHITE } else { TEXT };
            label(icon, rect(13, y, 20, ROW), 3, color, DT_CENTER);
            let detail_width = if key { 82 } else if detail.is_empty() { 0 } else { WIDTH / 3 };
            label(name, rect(40, y, WIDTH - 68 - detail_width, ROW), 1, color, DT_LEFT);
            if key {
                let w = match detail { "Enter" => 47, "Ctrl+→" => 60, _ => 66 };
                fill(WIDTH - 15 - w, y + 9, w, 18, 9, if selected { COLORREF(0x00404040) } else { SELECTED });
                label(detail, rect(WIDTH - 15 - w, y + 9, w, 18), 2, TEXT, DT_CENTER);
            } else {
                label(detail, rect(WIDTH - 16 - detail_width, y, detail_width, ROW), 2, MUTED, DT_RIGHT);
            }
        };
        if !p.rows.actions.is_empty() {
            label(t("Быстрые действия"), rect(16, TOP+2, WIDTH-32, HEADING), 2, MUTED, DT_LEFT);
            for (i, &action) in p.rows.actions.iter().enumerate() {
                let icon = match action {
                    Action::Play => "\u{e768}", Action::Pause => "\u{e769}",
                    Action::Next => "\u{e893}", Action::Lyrics => "\u{e8bd}",
                };
                row(i, TOP + HEADING + i as i32 * ROW, icon, action.label(), action.key(), true);
            }
        }
        let start = p.rows.tracks_y();
        if !p.rows.tracks.is_empty() {
            let title = if p.rows.empty { t("Недавно слушали") } else { t("Треки") };
            label(title, rect(16, start - HEADING + 2, WIDTH-32, HEADING), 2, MUTED, DT_LEFT);
            for (i, track) in p.rows.tracks.iter().enumerate() {
                let index = i + p.rows.actions.len();
                let icon = if index == p.rows.selected { "\u{e768}" } else { "\u{ec4f}" };
                row(index, start + i as i32 * ROW, icon, &track.title, &track.artist, false);
            }
        } else if p.rows.actions.is_empty() {
            label(p.rows.message, rect(16, TOP, WIDTH-32, HEADING + ROW), 1, MUTED, DT_LEFT);
        }
        line(bottom);
        for (i, (x, w)) in TABS.into_iter().enumerate() {
            let active = p.rows.library == (i == 1);
            let text = if i == 1 { t("Медиатека") } else { "Apple Music" };
            if active { fill(x, bottom+5, w, FOOT-10, 11, SELECTED); }
            label(text, rect(x, bottom+5, w, FOOT-10), 1, if active { WHITE } else { MUTED }, DT_CENTER);
        }
        if p.rows.selected >= p.rows.actions.len() && !p.rows.tracks.is_empty() {
            let hint = format!("Ctrl+Enter  {}", t("Следующим"));
            label(&hint, rect(WIDTH-242, bottom, 225, FOOT), 2, MUTED, DT_RIGHT);
        }
        let _ = RestoreDC(dc, saved);
    }
}

fn mouse(lp: LPARAM, click: bool) {
    let Some((hwnd, input)) = handles() else { return };
    let (row, switch) = POPUP.with_borrow(|slot| {
        let Some(p) = slot else { return (None, false) };
        let x = (lp.0 as i16 as i32) * 96 / p.dpi;
        let y = ((lp.0 >> 16) as i16 as i32) * 96 / p.dpi;
        let switch = y >= p.rows.bottom() + 5 && y < p.rows.bottom() + FOOT - 5
            && TABS.iter().enumerate().any(|(i, &(left, width))| {
                (left..left + width).contains(&x) && (i == 1) != p.rows.library
            });
        (p.rows.hit(y), switch)
    });
    if click {
        if switch { query(true); }
        if row.is_some() { activate(row); }
        if unsafe { IsWindowVisible(hwnd) }.as_bool() {
            unsafe { let _ = SetFocus(Some(input)); }
        }
    } else if let Some(i) = row {
        POPUP.with_borrow_mut(|slot| {
            if let Some(p) = slot && p.rows.selected != i {
                p.rows.selected = i;
                unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            }
        });
    }
}
unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if (wp.0 >> 16) as u32 == EN_CHANGE => query(false),
        WM_CLOSE => dismiss(),
        WM_ACTIVATE if wp.0 & 0xffff == 0 => {
            // Defer hiding until Windows has finished handing off focus.
            unsafe { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); }
        }
        WM_MOUSEMOVE => mouse(lp, false),
        WM_LBUTTONDOWN => mouse(lp, true),
        WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as _);
            unsafe { SetTextColor(dc, WHITE); SetBkColor(dc, BG); }
            return POPUP.with_borrow(|slot| LRESULT(slot.as_ref().map_or(0, |p| p.background.0 as isize)));
        }
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            POPUP.with_borrow(|slot| {
                if let Some(p) = slot {
                    if let Some(buffer) = &p.buffer {
                        paint(p, buffer.dc);
                        let _ = BitBlt(dc, 0, 0, buffer.width, px(p.rows.bottom() + FOOT, p.dpi),
                            Some(buffer.dc), 0, 0, SRCCOPY);
                    } else {
                        paint(p, dc);
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
        },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Group;

    fn snapshot(input: HWND, file: &str) {
        if let Some(dir) = std::env::var_os("JUNIPER_SNAPSHOTS") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            POPUP.with_borrow(|slot| {
                let p = slot.as_ref().unwrap();
                let width = px(WIDTH, p.dpi);
                let height = px(p.rows.bottom() + FOOT, p.dpi);
                let surface = super::super::DibSurface::new(width, height).unwrap();
                paint(p, surface.dc);
                let mut pixels = image::RgbaImage::new(width as u32, height as u32);
                // Only paint the test edit control into a private, offscreen DC.
                unsafe {
                    let _ = SetViewportOrgEx(surface.dc, px(INPUT_X, p.dpi), px(INPUT_Y, p.dpi), None);
                    SendMessageW(input, WM_PRINT, Some(WPARAM(surface.dc.0 as _)),
                        Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as _)));
                    let _ = GdiFlush();
                    let len = pixels.len() as i32;
                    assert_eq!(GetBitmapBits(surface.bitmap, len, pixels.as_mut_ptr().cast()), len);
                }
                for pixel in pixels.pixels_mut() {
                    pixel.0.swap(0, 2);
                    pixel.0[3] = 255;
                }
                pixels.save(dir.join(file)).unwrap();
            });
        }
    }

    #[test]
    fn search_fits_a_small_high_dpi_monitor() {
        let work = RECT { left: -1280, right: 0, top: 0, bottom: 680 };
        let dpi = fit_dpi(192, work);
        assert!(px(WIDTH, dpi) <= 1280 - 24);
        assert!(px(MAX_HEIGHT, dpi) <= 680 - 24);
        assert_eq!(fit_dpi(96, work), 96);
    }

    #[test]
    fn native_edit_queries_and_plays_only_current_results() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let popup = create(tx, RECT::default()).unwrap();
        let input = popup.input;
        let hwnd = popup.hwnd;
        POPUP.set(Some(popup));
        // Realize the edit control outside the visible desktop without taking focus.
        unsafe {
            SetWindowPos(hwnd, None, -32000, -32000, 0, 0,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE | SWP_SHOWWINDOW).unwrap();
        }
        query(false);
        let OverlayEvent::Query(id, term, false) = rx.try_recv().unwrap() else { panic!("home") };
        assert!(term.is_empty());
        let song = |id: &str, title: &str, artist: &str| Track {
            id: id.into(), title: title.into(), artist: artist.into(), ..Default::default()
        };
        home(id, Home {
            actions: vec![Action::Pause, Action::Next],
            recent: vec![
                song("12", "Маленькая леди", "Dora"),
                song("13", "The 1975", "The 1975"),
                song("14", "Мама", "Dora"),
                song("15", &"Длинное название трека ".repeat(5), &"Имя исполнителя ".repeat(5)),
            ],
        });
        snapshot(input, "quick-search-home.png");
        POPUP.with_borrow(|slot| {
            let rows = &slot.as_ref().unwrap().rows;
            assert_eq!(rows.hit(TOP + HEADING), Some(0));
            assert_eq!(rows.hit(rows.tracks_y() - 1), None);
            assert_eq!(rows.hit(rows.tracks_y()), Some(2));
            assert_eq!(rows.hit(rows.bottom()), None);
        });
        unsafe {
            SendMessageW(input, WM_CHAR, Some(WPARAM('М' as usize)), Some(LPARAM(1)));
            assert!(matches!(rx.try_recv(), Ok(OverlayEvent::Query(_, term, false)) if term == "М"));
            SetWindowTextW(input, w!("Мама")).unwrap();
        }
        let OverlayEvent::Query(first, term, false) = rx.try_recv().unwrap() else { panic!("query") };
        assert_eq!(term, "Мама");
        let press = |vk: VIRTUAL_KEY| key(&MSG {
            hwnd: input, message: WM_KEYDOWN, wParam: WPARAM(vk.0 as usize), ..Default::default()
        });
        assert!(press(VK_TAB));
        let OverlayEvent::Query(second, _, true) = rx.try_recv().unwrap() else { panic!("library") };
        let track = |id: &str| Track {
            id: id.into(),
            title: if id == "2" { "Мама" } else { "Мама (Live)" }.into(),
            artist: "Dora".into(),
            ..Default::default()
        };
        results(first, Ok(vec![track("1")]));
        assert!(press(VK_RETURN));
        assert!(rx.try_recv().is_err());
        let page = Page {
            groups: vec![Group {
                title: String::new(),
                tracks: vec![track("2"), track("2"), track("bad"), track("i.3")],
                collections: vec![],
            }],
            collection: None,
        };
        let hits = songs(&page);
        assert_eq!(hits.len(), 2);
        results(second, Ok(hits));
        snapshot(input, "quick-search.png");
        assert!(press(VK_DOWN));
        assert!(press(VK_RETURN));
        let OverlayEvent::Play(item, _) = rx.try_recv().unwrap() else { panic!("play") };
        assert_eq!(item.id, "i.3");
        assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
        assert!(matches!(rx.try_recv(), Ok(OverlayEvent::DismissSearch)));
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowTextW(input, w!("")).unwrap();
        }
        let OverlayEvent::Query(id, _, true) = rx.try_recv().unwrap() else { panic!("cleared") };
        home(id, Home { actions: vec![Action::Play, Action::Next], recent: vec![] });
        assert!(press(VK_DOWN));
        assert!(press(VK_RETURN));
        assert_eq!(rx.try_recv().unwrap(), OverlayEvent::QuickAction(Action::Next));
        assert_eq!(rx.try_recv().unwrap(), OverlayEvent::DismissSearch);
        shutdown();
    }
}
