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

const LIMIT: usize = 6;
const WIDTH: i32 = 530;
const ROW: i32 = 50;
const TOP: i32 = 62;
const FOOT: i32 = 38;
const BG: COLORREF = COLORREF(0x00262120);
const WHITE: COLORREF = COLORREF(0x00fafafa);
const MUTED: COLORREF = COLORREF(0x00c5bdb9);
const ACCENT: COLORREF = COLORREF(0x007363ff);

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
    tracks: Vec<Track>,
    selected: usize,
    message: &'static str,
}

impl Matches {
    fn begin(&mut self, empty: bool) {
        self.id += 1;
        self.tracks.clear();
        self.selected = 0;
        self.message = if empty { t("Введите название трека или имя артиста") } else { t("Ищем…") };
    }

    fn receive(&mut self, id: u64, result: Result<Vec<Track>, &'static str>) {
        if id != self.id { return; }
        match result {
            Ok(tracks) => {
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
    fonts: [HFONT; 3],
    background: HBRUSH,
    selected: HBRUSH,
}

thread_local! {
    static POPUP: RefCell<Option<Popup>> = const { RefCell::new(None) };
}

fn handles() -> Option<(HWND, HWND)> {
    POPUP.with_borrow(|slot| slot.as_ref().map(|p| (p.hwnd, p.input)))
}

fn px(value: i32, dpi: i32) -> i32 { (value * dpi + 48) / 96 }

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
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let input = match CreateWindowExW(
            WINDOW_EX_STYLE::default(), w!("EDIT"), w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            px(46, dpi), px(18, dpi), px(WIDTH - 180, dpi), px(28, dpi),
            Some(hwnd), None, Some(instance), None,
        ) {
            Ok(input) => input,
            Err(err) => { let _ = DestroyWindow(hwnd); return Err(err); }
        };
        let fonts = [(20, 400), (16, 600), (13, 400)].map(|(size, weight)| {
            CreateFontW(-px(size, dpi), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"))
        });
        SendMessageW(input, WM_SETFONT, Some(WPARAM(fonts[0].0 as usize)), None);
        const EM_SETLIMITTEXT: u32 = 0x00c5;
        SendMessageW(input, EM_SETLIMITTEXT, Some(WPARAM(180)), None);
        Ok(Popup {
            hwnd, input, events, dpi, fonts, rows: Matches::default(),
            background: CreateSolidBrush(BG), selected: CreateSolidBrush(COLORREF(0x00423837)),
        })
    }
}

fn fit_rows() {
    let Some((hwnd, dpi, rows)) = POPUP.with_borrow(|slot| {
        slot.as_ref().map(|p| (p.hwnd, p.dpi, p.rows.tracks.len().max(1) as i32))
    }) else { return };
    let width = px(WIDTH, dpi);
    let height = px(TOP + ROW * rows + FOOT, dpi);
    unsafe {
        let _ = SetWindowPos(hwnd, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, px(26, dpi), px(26, dpi));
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
        if handles().is_none() {
            let Ok(popup) = create(events.clone(), work) else {
                crate::journal::warn("quick-search", "could not create search window");
                return;
            };
            POPUP.set(Some(popup));
        }
        let Some((hwnd, input)) = handles() else { return };
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let width = px(WIDTH, dpi);
        let height = px(TOP + ROW * LIMIT as i32 + FOOT, dpi);
        let x = work.left + (work.right - work.left - width).max(0) / 2;
        let y = work.top + (work.bottom - work.top - height).max(0) / 3;
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE);
        let _ = SetWindowTextW(input, w!(""));
        POPUP.with_borrow_mut(|slot| {
            if let Some(p) = slot { p.rows.begin(true); }
        });
        fit_rows();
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
            let _ = p.events.send(OverlayEvent::Query(p.rows.id, String::new(), p.rows.library));
        }
    });
    unsafe { let _ = ShowWindow(hwnd, SW_HIDE); }
}

pub(super) fn shutdown() {
    let Some(p) = POPUP.take() else { return };
    unsafe {
        let _ = DestroyWindow(p.hwnd);
        for font in p.fonts { let _ = DeleteObject(HGDIOBJ(font.0)); }
        for brush in [p.background, p.selected] { let _ = DeleteObject(HGDIOBJ(brush.0)); }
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
        let track = p.rows.tracks.get(index.unwrap_or(p.rows.selected))?;
        p.events.send(OverlayEvent::Play(Box::new(track.clone()), next)).ok()
    });
    if sent.is_some() { dismiss(); }
}

pub(super) fn key(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN { return false; }
    let Some((hwnd, input)) = handles() else { return false };
    if msg.hwnd != input && msg.hwnd != hwnd { return false; }
    match VIRTUAL_KEY(msg.wParam.0 as u16) {
        VK_ESCAPE => dismiss(),
        VK_RETURN => activate(None),
        VK_TAB => { if msg.lParam.0 & (1 << 30) == 0 { query(true); } }
        VK_UP | VK_DOWN => {
            POPUP.with_borrow_mut(|slot| {
                if let Some(p) = slot {
                    let delta = if msg.wParam.0 == VK_UP.0 as usize { -1 } else { 1 };
                    p.rows.selected = p.rows.selected.saturating_add_signed(delta)
                        .min(p.rows.tracks.len().saturating_sub(1));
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
    let bottom = TOP + ROW * p.rows.tracks.len().max(1) as i32;
    // SAFETY: DC is valid from BeginPaint to EndPaint. Restore selected objects before returning.
    unsafe {
        FillRect(dc, &rect(0, 0, WIDTH, bottom + FOOT), p.background);
        SetBkMode(dc, TRANSPARENT);
        let old = SelectObject(dc, HGDIOBJ(p.fonts[0].0));
        let label = |text: &str, mut area: RECT, font: usize, color| {
            SetTextColor(dc, color);
            SelectObject(dc, HGDIOBJ(p.fonts[font].0));
            let mut utf16: Vec<_> = text.encode_utf16().collect();
            DrawTextW(dc, &mut utf16, &mut area, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
        };
        label("♫", rect(18, 0, 28, TOP), 0, ACCENT);
        label(if p.rows.library { t("Медиатека") } else { "Apple Music" }, rect(WIDTH-112, 0, 104, TOP), 1, ACCENT);
        FillRect(dc, &rect(14, TOP-4, WIDTH-28, 1), p.selected);
        if p.rows.tracks.is_empty() {
            label(p.rows.message, rect(20, TOP, WIDTH-40, 52), 1, MUTED);
        }
        for (i, track) in p.rows.tracks.iter().enumerate() {
            let y = TOP + i as i32 * ROW;
            if i == p.rows.selected {
                FillRect(dc, &rect(10, y, WIDTH-20, ROW-1), p.selected);
                SetDCBrushColor(dc, ACCENT);
                FillRect(dc, &rect(10, y+7, 3, ROW-15), HBRUSH(GetStockObject(DC_BRUSH).0));
                label("▶", rect(WIDTH-40, y, 24, ROW), 1, ACCENT);
            }
            label(&track.title, rect(23, y+3, WIDTH-75, 23), 1, WHITE);
            label(&track.artist, rect(23, y+24, WIDTH-75, 20), 2, MUTED);
        }
        let help = format!("Enter  {}      Ctrl+Enter  {}      Ctrl+Tab  ⇄      Esc  ×", t("Воспроизвести"), t("Следующим"));
        label(&help, rect(18, bottom, WIDTH-36, FOOT), 2, MUTED);
        SelectObject(dc, old);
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
        WM_LBUTTONDOWN => {
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
            let x = (lp.0 as i16 as i32) * 96 / dpi;
            let y = ((lp.0 >> 16) as i16 as i32) * 96 / dpi;
            if y < TOP {
                if x >= WIDTH-124 { query(true); }
            } else {
                activate(Some(((y-TOP) / ROW) as usize));
            }
            if let Some((_, input)) = handles() && unsafe { IsWindowVisible(hwnd) }.as_bool() {
                unsafe { let _ = SetFocus(Some(input)); }
            }
        }
        WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as _);
            unsafe { SetTextColor(dc, WHITE); SetBkColor(dc, BG); }
            return POPUP.with_borrow(|slot| LRESULT(slot.as_ref().map_or(0, |p| p.background.0 as isize)));
        }
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            POPUP.with_borrow(|slot| { if let Some(p) = slot { paint(p, dc); } });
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
        if let Some(dir) = std::env::var_os("JUNIPER_SNAPSHOTS") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            POPUP.with_borrow(|slot| {
                let p = slot.as_ref().unwrap();
                let width = px(WIDTH, p.dpi);
                let height = px(TOP + ROW * 2 + FOOT, p.dpi);
                let surface = super::super::DibSurface::new(width, height).unwrap();
                paint(p, surface.dc);
                let mut pixels = image::RgbaImage::new(width as u32, height as u32);
                // Only paint the test edit control into a private, offscreen DC.
                unsafe {
                    let _ = SetViewportOrgEx(surface.dc, px(46, p.dpi), px(18, p.dpi), None);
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
                pixels.save(dir.join("quick-search.png")).unwrap();
            });
        }
        assert!(press(VK_DOWN));
        assert!(press(VK_RETURN));
        let OverlayEvent::Play(item, _) = rx.try_recv().unwrap() else { panic!("play") };
        assert_eq!(item.id, "i.3");
        assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
        assert!(matches!(rx.try_recv(), Ok(OverlayEvent::Query(_, term, true)) if term.is_empty()));
        shutdown();
    }
}
