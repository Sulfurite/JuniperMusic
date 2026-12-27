//! Native Win32 transparent, borderless, always-on-top, click-through lyrics overlay window.
//!
//! Runs on its own lightweight message-pump thread using Direct2D + DirectWrite into a 32-bit
//! premultiplied BGRA DIB section presented with `UpdateLayeredWindow(ULW_ALPHA)`. Also owns
//! Win32 global `RegisterHotKey` registrations for toggling the overlay and its click-through lock.

use super::state::{OverlayLine, RenderFrame, ScreenRect, Win32Hotkey, clamp_position};
use std::{
    cell::RefCell,
    collections::VecDeque,
    mem::size_of,
    ptr::null_mut,
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicIsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedSender;
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
                    D2D1_PIXEL_FORMAT,
                },
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
                D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
                D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
                D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
                D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Brush,
                ID2D1DCRenderTarget, ID2D1Factory,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC,
                DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
                DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
                DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{
                AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
                CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
                HBITMAP, HDC, HGDIOBJ, SelectObject,
            },
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            LibraryLoader::GetModuleHandleW,
        },
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{
                HOT_KEY_MODIFIERS, RegisterHotKey, ReleaseCapture, TME_LEAVE, TRACKMOUSEEVENT,
                TrackMouseEvent, UnregisterHotKey,
            },
            WindowsAndMessaging::{
                CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
                DispatchMessageW, GWL_EXSTYLE, GWL_USERDATA, GetMessageW, GetSystemMetrics,
                GetWindowLongPtrW, GetWindowRect, HCURSOR, HTCAPTION, HWND_TOPMOST, IDC_SIZEALL,
                KillTimer, LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
                SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
                SPI_GETWORKAREA, SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE,
                SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetCursor, SetTimer, SetWindowLongPtrW,
                SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage, ULW_ALPHA,
                UpdateLayeredWindow, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
                WM_EXITSIZEMOVE, WM_HOTKEY, WM_LBUTTONDOWN, WM_MOUSEMOVE,
                WM_NCLBUTTONDOWN, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
                WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::{Interface, IUnknown, PCWSTR, w},
};

const WM_APP_COMMAND: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const HOTKEY_TOGGLE_OVERLAY: i32 = 1;
const HOTKEY_TOGGLE_LOCK: i32 = 2;
const LOCK_FLASH_TIMER_ID: usize = 1;
const LOCK_FLASH_MS: u32 = 1_400;

/// Commands posted from the main Juniper UI runtime to the Win32 overlay thread.
pub(super) enum OverlayCommand {
    Render(RenderFrame),
    Hide,
    SetHotkeys {
        toggle: Option<Win32Hotkey>,
        lock: Option<Win32Hotkey>,
    },
    FlashLock(bool),
    Shutdown,
}

/// Events emitted by the Win32 overlay thread back to the main Juniper UI runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OverlayEvent {
    Moved([i32; 2]),
    ToggleOverlay,
    ToggleLock,
}

/// Thread-safe handle to the running Win32 overlay message loop.
pub(super) struct OverlayHost {
    hwnd: Arc<AtomicIsize>,
    queue: Arc<Mutex<VecDeque<OverlayCommand>>>,
}

impl OverlayHost {
    pub(super) fn start(events: UnboundedSender<OverlayEvent>) -> Option<Self> {
        let queue = Arc::new(Mutex::new(VecDeque::<OverlayCommand>::new()));
        let hwnd_slot = Arc::new(AtomicIsize::new(0));
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<isize>(1);

        let thread_queue = queue.clone();
        let thread_hwnd = hwnd_slot.clone();
        std::thread::Builder::new()
            .name("juniper-lyrics-overlay".into())
            .spawn(move || {
                run_thread(thread_queue, thread_hwnd, events, ready_tx);
            })
            .ok()?;

        let raw = ready_rx.recv().ok()?;
        if raw == 0 {
            return None;
        }
        Some(Self {
            hwnd: hwnd_slot,
            queue,
        })
    }

    pub(super) fn send(&self, command: OverlayCommand) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        if let Ok(mut queue) = self.queue.lock() {
            // Coalesce consecutive Render commands so the Win32 thread always paints the latest frame.
            if matches!(command, OverlayCommand::Render(_))
                && matches!(queue.back(), Some(OverlayCommand::Render(_)))
            {
                queue.pop_back();
            }
            queue.push_back(command);
        }
        // SAFETY: `raw` is a live HWND owned by the overlay thread while non-zero.
        unsafe {
            let _ = PostMessageW(Some(HWND(raw as _)), WM_APP_COMMAND, WPARAM(0), LPARAM(0));
        }
    }

    pub(super) fn shutdown(&self) {
        self.send(OverlayCommand::Shutdown);
    }
}

/// Owns a top-down 32-bit BGRA DIB section selected into a compatible memory DC.
struct DibSurface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    width: i32,
    height: i32,
}

impl DibSurface {
    fn new(width: i32, height: i32) -> Option<Self> {
        let width = width.max(1);
        let height = height.max(1);
        // SAFETY: Standard GDI DIB section allocation with valid header; cleaned up in `Drop`.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    // Negative height selects a top-down DIB matching Direct2D's coordinate space.
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bitmap) if !bitmap.is_invalid() && !bits.is_null() => bitmap,
                _ => {
                    let _ = DeleteDC(dc);
                    return None;
                }
            };
            let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
            Some(Self {
                dc,
                bitmap,
                previous,
                width,
                height,
            })
        }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        // SAFETY: Restores the original GDI bitmap before deleting our DIB and memory DC.
        unsafe {
            if !self.dc.is_invalid() {
                if !self.previous.is_invalid() {
                    let _ = SelectObject(self.dc, self.previous);
                }
                if !self.bitmap.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
                }
                let _ = DeleteDC(self.dc);
            }
        }
    }
}

struct D2dRenderer {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    rt: Option<ID2D1DCRenderTarget>,
    surface: Option<DibSurface>,
}

impl D2dRenderer {
    fn new() -> Option<Self> {
        // SAFETY: Single-threaded D2D1 factory and shared DWrite factory created on our COM STA thread.
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let rt = create_dc_target(&d2d);
            Some(Self {
                d2d,
                dwrite,
                rt,
                surface: None,
            })
        }
    }

    fn ensure_target(&mut self) -> Option<ID2D1DCRenderTarget> {
        if self.rt.is_none() {
            self.rt = create_dc_target(&self.d2d);
        }
        self.rt.clone()
    }

    fn ensure_surface(&mut self, width: i32, height: i32) -> Option<&DibSurface> {
        let needs_new = self
            .surface
            .as_ref()
            .is_none_or(|s| s.width != width || s.height != height);
        if needs_new {
            self.surface = DibSurface::new(width, height);
        }
        self.surface.as_ref()
    }
}

fn create_dc_target(d2d: &ID2D1Factory) -> Option<ID2D1DCRenderTarget> {
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    // SAFETY: Valid properties struct for a premultiplied 32-bit BGRA DC render target.
    unsafe { d2d.CreateDCRenderTarget(&props).ok() }
}

fn vec2(x: f32, y: f32) -> windows::Win32::Graphics::Direct2D::D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
    let mut props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
    props.startPoint.X = x;
    props.startPoint.Y = y;
    props
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn accent_color(accent: [u8; 3], mix_white: f32, alpha: f32) -> D2D1_COLOR_F {
    let mix = mix_white.clamp(0.0, 1.0);
    let r = (f32::from(accent[0]) / 255.0) * (1.0 - mix) + mix;
    let g = (f32::from(accent[1]) / 255.0) * (1.0 - mix) + mix;
    let b = (f32::from(accent[2]) / 255.0) * (1.0 - mix) + mix;
    rgba(r, g, b, alpha)
}

fn rect_f(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

struct WindowState {
    hwnd: HWND,
    hwnd_slot: Arc<AtomicIsize>,
    queue: Arc<Mutex<VecDeque<OverlayCommand>>>,
    events: UnboundedSender<OverlayEvent>,
    renderer: D2dRenderer,
    last_frame: Option<RenderFrame>,
    visible: bool,
    click_through: bool,
    hovered: bool,
    dpi: u32,
    win_pos: [i32; 2],
    last_saved_pos: Option<[i32; 2]>,
    positioned: bool,
    lock_flash: Option<(bool, Instant)>,
    hotkeys: (Option<Win32Hotkey>, Option<Win32Hotkey>),
}

impl WindowState {
    /// Drains queued overlay commands. Returns `true` when `OverlayCommand::Shutdown` was
    /// received so the caller can drop any borrow of `WindowState` before calling `DestroyWindow`.
    fn drain_commands(&mut self) -> bool {
        let commands: Vec<OverlayCommand> = {
            let Ok(mut guard) = self.queue.lock() else {
                return false;
            };
            guard.drain(..).collect()
        };
        for command in commands {
            match command {
                OverlayCommand::Render(frame) => {
                    self.apply_frame(frame);
                }
                OverlayCommand::Hide => {
                    self.hide();
                }
                OverlayCommand::SetHotkeys { toggle, lock } => {
                    self.sync_hotkeys(toggle, lock);
                }
                OverlayCommand::FlashLock(locked) => {
                    self.lock_flash = Some((locked, Instant::now() + Duration::from_millis(u64::from(LOCK_FLASH_MS))));
                    // SAFETY: Timer belongs to our window on this thread.
                    unsafe {
                        let _ = SetTimer(Some(self.hwnd), LOCK_FLASH_TIMER_ID, LOCK_FLASH_MS, None);
                    }
                    self.repaint();
                }
                OverlayCommand::Shutdown => {
                    self.unregister_hotkeys();
                    return true;
                }
            }
        }
        false
    }

    fn apply_frame(&mut self, frame: RenderFrame) {
        if frame.settings.click_through != self.click_through {
            self.set_click_through(frame.settings.click_through);
        }
        // Recompute position when the user resets or externally changes `settings.position`.
        if frame.settings.position != self.last_saved_pos {
            self.last_saved_pos = frame.settings.position;
            self.positioned = false;
        }
        self.last_frame = Some(frame);
        self.repaint();
    }

    fn set_click_through(&mut self, click_through: bool) {
        self.click_through = click_through;
        if click_through {
            self.hovered = false;
        }
        // SAFETY: Modifies WS_EX_TRANSPARENT on our own layered popup HWND.
        unsafe {
            let mut ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) as u32;
            if click_through {
                ex |= WS_EX_TRANSPARENT.0;
            } else {
                ex &= !WS_EX_TRANSPARENT.0;
            }
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex as isize);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn hide(&mut self) {
        if self.visible {
            // SAFETY: Hides our own window on its owning thread.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
            self.hovered = false;
        }
    }

    fn sync_hotkeys(&mut self, toggle: Option<Win32Hotkey>, lock: Option<Win32Hotkey>) {
        if self.hotkeys == (toggle, lock) {
            return;
        }
        self.unregister_hotkeys();
        self.hotkeys = (toggle, lock);
        // SAFETY: Registers global hotkeys bound to our overlay HWND on its owning thread.
        unsafe {
            if let Some(hk) = toggle {
                let _ = RegisterHotKey(
                    Some(self.hwnd),
                    HOTKEY_TOGGLE_OVERLAY,
                    HOT_KEY_MODIFIERS(hk.modifiers),
                    hk.vk,
                );
            }
            if let Some(hk) = lock {
                let _ = RegisterHotKey(
                    Some(self.hwnd),
                    HOTKEY_TOGGLE_LOCK,
                    HOT_KEY_MODIFIERS(hk.modifiers),
                    hk.vk,
                );
            }
        }
    }

    fn unregister_hotkeys(&mut self) {
        // SAFETY: Unregisters our two hotkey IDs on our own HWND.
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_TOGGLE_OVERLAY);
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_TOGGLE_LOCK);
        }
        self.hotkeys = (None, None);
    }

    fn active_lock_flash(&mut self) -> Option<bool> {
        let (locked, until) = self.lock_flash?;
        if Instant::now() < until {
            Some(locked)
        } else {
            self.lock_flash = None;
            None
        }
    }

    fn repaint(&mut self) {
        let lock_flash = self.active_lock_flash();
        let Some(frame) = self.last_frame.clone() else {
            self.hide();
            return;
        };
        if !frame.settings.enabled {
            self.hide();
            return;
        }
        let has_content = frame.snapshot.primary.is_some();
        if !has_content && frame.settings.click_through && lock_flash.is_none() {
            self.hide();
            return;
        }

        let settings = frame.settings.sanitized();
        let scale = (self.dpi.max(96) as f32) / 96.0;
        let logical_w = settings.width;
        let pad_x = 26.0_f32;
        let pad_y = 14.0_f32;
        let gap = 6.0_f32;
        let text_w = (logical_w - pad_x * 2.0).max(120.0);
        let primary_size = settings.font_size;
        let secondary_size = (primary_size * 0.62).clamp(13.0, 26.0);

        let primary_text = frame
            .snapshot
            .primary
            .as_ref()
            .map(|line| line.text.as_str())
            .or(frame.placeholder.as_deref())
            .unwrap_or("♪ Juniper Music");

        let secondary_text = if settings.lines >= 2 {
            frame.snapshot.secondary.as_deref()
        } else {
            None
        };

        let Some((primary_layout, primary_metrics)) =
            create_text_layout(&self.renderer.dwrite, primary_text, primary_size, text_w, true, false)
        else {
            return;
        };
        let secondary_pair = secondary_text.and_then(|text| {
            create_text_layout(
                &self.renderer.dwrite,
                text,
                secondary_size,
                text_w,
                false,
                frame.snapshot.secondary_is_annotation,
            )
        });

        let primary_h = primary_metrics.height.clamp(primary_size * 1.15, primary_size * 2.9);
        let secondary_h = secondary_pair
            .as_ref()
            .map_or(0.0, |(_, metrics)| metrics.height.clamp(secondary_size * 1.1, secondary_size * 1.6));

        let base_h = if settings.lines >= 2 {
            pad_y * 2.0 + primary_size * 1.42 + gap + secondary_size * 1.38
        } else {
            pad_y * 2.0 + primary_size * 1.48
        };
        let content_h = primary_h + if secondary_pair.is_some() { gap + secondary_h } else { 0.0 };
        let logical_h = base_h.max(pad_y * 2.0 + content_h).ceil();

        let phys_w = (logical_w * scale).round().max(1.0) as i32;
        let phys_h = (logical_h * scale).round().max(1.0) as i32;

        let (work_area, virtual_screen) = screen_bounds();
        if !self.positioned {
            self.win_pos = clamp_position(settings.position, [phys_w, phys_h], work_area, virtual_screen);
            self.positioned = true;
        } else if settings.position.is_none() {
            // Re-anchor cleanly near the bottom center if width/height changed while in default placement.
            self.win_pos = clamp_position(None, [phys_w, phys_h], work_area, virtual_screen);
        } else {
            self.win_pos = clamp_position(Some(self.win_pos), [phys_w, phys_h], work_area, virtual_screen);
        }

        let Some(rt) = self.renderer.ensure_target() else {
            return;
        };
        let Some(surface) = self.renderer.ensure_surface(phys_w, phys_h) else {
            return;
        };
        let mem_dc = surface.dc;

        let sub_rect = RECT {
            left: 0,
            top: 0,
            right: phys_w,
            bottom: phys_h,
        };
        // SAFETY: `mem_dc` owns a valid 32-bit premultiplied BGRA DIB of size `(phys_w, phys_h)`.
        let draw_ok = unsafe {
            if rt.BindDC(mem_dc, &sub_rect).is_err() {
                self.renderer.rt = None;
                return;
            }
            let dpi_f = self.dpi.max(96) as f32;
            rt.SetDpi(dpi_f, dpi_f);
            // Grayscale AA preserves true per-pixel premultiplied alpha without ClearType fringing.
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));

            self.paint_scene(
                &rt,
                &frame,
                logical_w,
                logical_h,
                pad_x,
                gap,
                primary_h,
                content_h,
                &primary_layout,
                secondary_pair.as_ref().map(|(layout, _)| layout),
                lock_flash,
            );

            rt.EndDraw(None, None).is_ok()
        };

        if !draw_ok {
            self.renderer.rt = None;
            return;
        }

        let pt_src = POINT { x: 0, y: 0 };
        let pt_dst = POINT {
            x: self.win_pos[0],
            y: self.win_pos[1],
        };
        let size = SIZE {
            cx: phys_w,
            cy: phys_h,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        // SAFETY: Presents the premultiplied 32-bit BGRA surface to our layered popup HWND.
        unsafe {
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&pt_dst),
                Some(&size),
                Some(mem_dc),
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            if !self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                self.visible = true;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn paint_scene(
        &self,
        rt: &ID2D1DCRenderTarget,
        frame: &RenderFrame,
        logical_w: f32,
        logical_h: f32,
        pad_x: f32,
        gap: f32,
        primary_h: f32,
        content_h: f32,
        primary_layout: &IDWriteTextLayout,
        secondary_layout: Option<&IDWriteTextLayout>,
        lock_flash: Option<bool>,
    ) {
        let settings = &frame.settings;
        let unlocked = !settings.click_through;
        let scrim_alpha = if unlocked && self.hovered {
            settings.opacity.max(0.32)
        } else if unlocked && frame.snapshot.primary.is_none() {
            settings.opacity.max(0.36)
        } else {
            settings.opacity
        };

        // 1. Translucent rounded scrim backdrop + subtle drag cue when unlocked.
        let card = D2D1_ROUNDED_RECT {
            rect: rect_f(1.5, 1.5, logical_w - 1.5, logical_h - 1.5),
            radiusX: 16.0,
            radiusY: 16.0,
        };
        if scrim_alpha > 0.005 {
            if let Ok(bg_brush) = unsafe { rt.CreateSolidColorBrush(&rgba(0.055, 0.065, 0.095, scrim_alpha), None) } {
                unsafe { rt.FillRoundedRectangle(&card, &bg_brush) };
            }
        }

        let border_color = if unlocked && self.hovered {
            Some(accent_color(frame.accent, 0.25, 0.72))
        } else if unlocked {
            Some(rgba(1.0, 1.0, 1.0, 0.24))
        } else if scrim_alpha > 0.06 {
            Some(rgba(1.0, 1.0, 1.0, (scrim_alpha * 0.14).min(0.14)))
        } else {
            None
        };
        if let Some(color) = border_color {
            if let Ok(border_brush) = unsafe { rt.CreateSolidColorBrush(&color, None) } {
                let stroke = if unlocked && self.hovered { 1.5 } else { 1.0 };
                unsafe { rt.DrawRoundedRectangle(&card, &border_brush, stroke, None) };
            }
        }

        // Subtle drag handle pill at top center while unlocked.
        if unlocked {
            let grip_color = if self.hovered {
                accent_color(frame.accent, 0.35, 0.85)
            } else {
                rgba(1.0, 1.0, 1.0, 0.28)
            };
            if let Ok(grip_brush) = unsafe { rt.CreateSolidColorBrush(&grip_color, None) } {
                let grip = D2D1_ROUNDED_RECT {
                    rect: rect_f(logical_w * 0.5 - 18.0, 5.5, logical_w * 0.5 + 18.0, 8.5),
                    radiusX: 1.5,
                    radiusY: 1.5,
                };
                unsafe { rt.FillRoundedRectangle(&grip, &grip_brush) };
            }
        }

        let top_y = ((logical_h - content_h) * 0.5).max(10.0);

        // 2. Primary lyric line (or instrumental indicator / unlocked placeholder).
        let Some(shadow_soft) = (unsafe { rt.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 0.55), None) }).ok() else {
            return;
        };
        let Some(shadow_drop) = (unsafe { rt.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 0.78), None) }).ok() else {
            return;
        };
        let Some(bright_brush) = (unsafe { rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None) }).ok() else {
            return;
        };
        let Some(muted_brush) = (unsafe { rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.46), None) }).ok() else {
            return;
        };

        let primary_origin = vec2(pad_x, top_y).startPoint;

        if let Some(line) = &frame.snapshot.primary {
            if line.instrumental {
                unsafe {
                    paint_instrumental_dots(
                        rt,
                        logical_w * 0.5,
                        top_y + primary_h * 0.5,
                        (settings.font_size * 0.16).clamp(3.5, 6.5),
                        line.progress,
                        frame.accent,
                    );
                }
            } else {
                // Draw dark outline + soft drop shadow BEFORE per-word drawing effects are set on the layout.
                for (dx, dy, brush) in [
                    (-1.0_f32, 0.0_f32, &shadow_soft),
                    (1.0, 0.0, &shadow_soft),
                    (0.0, -1.0, &shadow_soft),
                    (0.0, 1.0, &shadow_soft),
                    (0.0, 2.0, &shadow_drop),
                ] {
                    let pt = vec2(primary_origin.X + dx, primary_origin.Y + dy).startPoint;
                    unsafe {
                        rt.DrawTextLayout(
                            pt,
                            primary_layout,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                }

                // Apply word-by-word or smooth line-level highlight sweep.
                unsafe {
                    apply_line_highlight(
                        rt,
                        primary_layout,
                        line,
                        primary_origin.X,
                        primary_origin.Y,
                        &bright_brush,
                        &muted_brush,
                        frame.accent,
                    );
                    rt.DrawTextLayout(
                        primary_origin,
                        primary_layout,
                        &bright_brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
            }
        } else {
            // Unlocked placeholder so the user can position the overlay before playing a song.
            let pt_shadow = vec2(primary_origin.X, primary_origin.Y + 1.5).startPoint;
            unsafe {
                rt.DrawTextLayout(
                    pt_shadow,
                    primary_layout,
                    &shadow_drop,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
            if let Ok(hint_brush) = unsafe { rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.72), None) } {
                unsafe {
                    rt.DrawTextLayout(
                        primary_origin,
                        primary_layout,
                        &hint_brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
            }
        }

        // 3. Optional secondary line (next lyric line, translation, or romanization).
        if let Some(sec_layout) = secondary_layout {
            let sec_origin = vec2(pad_x, top_y + primary_h + gap).startPoint;
            for (dx, dy, brush) in [
                (-0.8_f32, 0.0_f32, &shadow_soft),
                (0.8, 0.0, &shadow_soft),
                (0.0, 1.6, &shadow_drop),
            ] {
                let pt = vec2(sec_origin.X + dx, sec_origin.Y + dy).startPoint;
                unsafe {
                    rt.DrawTextLayout(
                        pt,
                        sec_layout,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
            }
            let sec_alpha = if frame.snapshot.secondary_is_annotation { 0.82 } else { 0.72 };
            if let Ok(sec_brush) = unsafe { rt.CreateSolidColorBrush(&rgba(0.92, 0.94, 0.98, sec_alpha), None) } {
                unsafe {
                    rt.DrawTextLayout(
                        sec_origin,
                        sec_layout,
                        &sec_brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
            }
        }

        // 4. Brief status dot in top-right when click-through lock is toggled via global hotkey.
        if let Some(locked) = lock_flash {
            let dot_color = if locked {
                accent_color(frame.accent, 0.1, 0.95)
            } else {
                rgba(0.35, 0.92, 0.58, 0.95)
            };
            if let Ok(dot_brush) = unsafe { rt.CreateSolidColorBrush(&dot_color, None) } {
                let dot = D2D1_ELLIPSE {
                    point: vec2(logical_w - 14.0, 14.0).startPoint,
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                unsafe { rt.FillEllipse(&dot, &dot_brush) };
            }
        }
    }
}

unsafe fn paint_instrumental_dots(
    rt: &ID2D1DCRenderTarget,
    cx: f32,
    cy: f32,
    base_radius: f32,
    progress: f32,
    accent: [u8; 3],
) {
    let spacing = base_radius * 4.2;
    let shadow = unsafe { rt.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 0.65), None) }.ok();
    for index in 0..3 {
        let phase = (progress * 3.0 - index as f32).clamp(0.0, 1.0);
        let pulse = (phase * std::f32::consts::PI).sin().max(0.0);
        let radius = base_radius * (0.82 + 0.35 * pulse);
        let alpha = 0.42 + 0.58 * pulse;
        let x = cx + (index as f32 - 1.0) * spacing;
        let y = cy - 2.5 * pulse;
        if let Some(shadow_brush) = &shadow {
            let s_ellipse = D2D1_ELLIPSE {
                point: vec2(x, y + 1.5).startPoint,
                radiusX: radius + 0.8,
                radiusY: radius + 0.8,
            };
            unsafe { rt.FillEllipse(&s_ellipse, shadow_brush) };
        }
        let color = accent_color(accent, 0.55 + 0.45 * (1.0 - pulse), alpha);
        if let Ok(brush) = unsafe { rt.CreateSolidColorBrush(&color, None) } {
            let ellipse = D2D1_ELLIPSE {
                point: vec2(x, y).startPoint,
                radiusX: radius,
                radiusY: radius,
            };
            unsafe { rt.FillEllipse(&ellipse, &brush) };
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn apply_line_highlight(
    rt: &ID2D1DCRenderTarget,
    layout: &IDWriteTextLayout,
    line: &OverlayLine,
    origin_x: f32,
    origin_y: f32,
    bright: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    muted: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    accent: [u8; 3],
) {
    let bright_unk: IUnknown = bright.cast().unwrap();
    let muted_unk: IUnknown = muted.cast().unwrap();

    if !line.word_timed {
        // Line-timed lyrics: sweep smoothly from bright accent-tinted white to soft readable white.
        let total_utf16 = line.text.encode_utf16().count() as u32;
        if total_utf16 == 0 {
            return;
        }
        let range = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: total_utf16,
        };
        if let Some(brush) = unsafe {
            sweep_brush_for_range(
                rt,
                layout,
                range,
                origin_x,
                origin_y,
                line.progress,
                accent_color(accent, 0.72, 1.0),
                rgba(1.0, 1.0, 1.0, 0.76),
            )
        } {
            let _ = unsafe { layout.SetDrawingEffect(&brush, range) };
        }
        return;
    }

    let mut utf16_pos = 0u32;
    for segment in &line.segments {
        let len = segment.text.encode_utf16().count() as u32;
        if len == 0 {
            continue;
        }
        let range = DWRITE_TEXT_RANGE {
            startPosition: utf16_pos,
            length: len,
        };
        utf16_pos = utf16_pos.saturating_add(len);

        let p = segment.progress.clamp(0.0, 1.0);
        if p >= 0.995 {
            let _ = unsafe { layout.SetDrawingEffect(&bright_unk, range) };
        } else if p <= 0.005 {
            let _ = unsafe { layout.SetDrawingEffect(&muted_unk, range) };
        } else if let Some(brush) = unsafe {
            sweep_brush_for_range(
                rt,
                layout,
                range,
                origin_x,
                origin_y,
                p,
                accent_color(accent, 0.62, 1.0),
                rgba(1.0, 1.0, 1.0, 0.46),
            )
        } {
            let _ = unsafe { layout.SetDrawingEffect(&brush, range) };
        } else if let Ok(blend_brush) = unsafe {
            rt.CreateSolidColorBrush(&accent_color(accent, 0.65, 0.46 + 0.54 * p), None)
        } {
            if let Ok(unk) = blend_brush.cast::<IUnknown>() {
                let _ = unsafe { layout.SetDrawingEffect(&unk, range) };
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn sweep_brush_for_range(
    rt: &ID2D1DCRenderTarget,
    layout: &IDWriteTextLayout,
    range: DWRITE_TEXT_RANGE,
    origin_x: f32,
    origin_y: f32,
    progress: f32,
    sung_color: D2D1_COLOR_F,
    unsung_color: D2D1_COLOR_F,
) -> Option<IUnknown> {
    let mut metrics = [DWRITE_HIT_TEST_METRICS::default(); 4];
    let mut actual = 0u32;
    let hr = unsafe {
        layout.HitTestTextRange(
            range.startPosition,
            range.length,
            origin_x,
            origin_y,
            Some(&mut metrics),
            &mut actual,
        )
    };
    if hr.is_err() || actual == 0 {
        return None;
    }
    let count = (actual as usize).min(metrics.len());
    let mut left = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    for item in &metrics[..count] {
        if item.width > 0.0 {
            left = left.min(item.left);
            right = right.max(item.left + item.width);
        }
    }
    if !left.is_finite() || !right.is_finite() || right - left < 1.0 {
        return None;
    }
    let p = progress.clamp(0.0, 1.0);
    let edge = 0.08_f32;
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: sung_color,
        },
        D2D1_GRADIENT_STOP {
            position: (p - edge).clamp(0.0, 1.0),
            color: sung_color,
        },
        D2D1_GRADIENT_STOP {
            position: (p + edge).clamp(0.0, 1.0),
            color: unsung_color,
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: unsung_color,
        },
    ];
    let collection = unsafe {
        rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
    }
    .ok()?;
    let mut props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
    props.startPoint.X = left;
    props.startPoint.Y = origin_y;
    props.endPoint.X = right;
    props.endPoint.Y = origin_y;
    let brush = unsafe { rt.CreateLinearGradientBrush(&props, None, &collection) }.ok()?;
    let base: ID2D1Brush = brush.cast().ok()?;
    base.cast().ok()
}

fn create_text_layout(
    dwrite: &IDWriteFactory,
    text: &str,
    font_size: f32,
    max_width: f32,
    primary: bool,
    italic: bool,
) -> Option<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let weight = if primary {
        DWRITE_FONT_WEIGHT_SEMI_BOLD
    } else {
        DWRITE_FONT_WEIGHT_MEDIUM
    };
    let style = if italic {
        DWRITE_FONT_STYLE_ITALIC
    } else {
        DWRITE_FONT_STYLE_NORMAL
    };
    // SAFETY: Valid static UTF-16 font family/locale strings and live UTF-16 slice.
    unsafe {
        let format = dwrite
            .CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                style,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size,
                w!(""),
            )
            .ok()?;
        let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let _ = format.SetWordWrapping(if primary {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        });
        let max_height = if primary { font_size * 3.0 } else { font_size * 1.6 };
        let layout = dwrite
            .CreateTextLayout(&utf16, &format, max_width, max_height)
            .ok()?;
        if !primary {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            if let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(&format) {
                let _ = layout.SetTrimming(&trimming, Some(&sign));
            }
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics).ok()?;
        Some((layout, metrics))
    }
}

fn screen_bounds() -> (ScreenRect, ScreenRect) {
    let mut work = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    // SAFETY: `SPI_GETWORKAREA` writes a single `RECT` into `work`.
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut work).cast()), Default::default());
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        let primary = ScreenRect {
            left: work.left,
            top: work.top,
            right: work.right,
            bottom: work.bottom,
        };
        let virtual_screen = if vw > 0 && vh > 0 {
            ScreenRect {
                left: vx,
                top: vy,
                right: vx + vw,
                bottom: vy + vh,
            }
        } else {
            primary
        };
        (primary, virtual_screen)
    }
}

static REGISTER_CLASS: Once = Once::new();
const CLASS_NAME: PCWSTR = w!("JuniperLyricsOverlayClass");

fn run_thread(
    queue: Arc<Mutex<VecDeque<OverlayCommand>>>,
    hwnd_slot: Arc<AtomicIsize>,
    events: UnboundedSender<OverlayEvent>,
    ready_tx: std::sync::mpsc::SyncSender<isize>,
) {
    // SAFETY: Dedicated STA thread initializes COM, registers the overlay window class,
    // creates the layered popup HWND, and runs its message loop until `WM_QUIT`.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Some(renderer) = D2dRenderer::new() else {
            let _ = ready_tx.send(0);
            CoUninitialize();
            return;
        };

        let module = GetModuleHandleW(None).unwrap_or_default();
        let hinstance = HINSTANCE(module.0);
        REGISTER_CLASS.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance,
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
        });

        let ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = match CreateWindowExW(
            ex_style,
            CLASS_NAME,
            w!("Juniper Lyrics Overlay"),
            WS_POPUP,
            0,
            0,
            760,
            110,
            None,
            None,
            Some(hinstance),
            None,
        ) {
            Ok(hwnd) if !hwnd.is_invalid() => hwnd,
            _ => {
                let _ = ready_tx.send(0);
                CoUninitialize();
                return;
            }
        };

        let dpi = GetDpiForWindow(hwnd).max(96);
        let state = Box::new(RefCell::new(WindowState {
            hwnd,
            hwnd_slot: Arc::clone(&hwnd_slot),
            queue,
            events,
            renderer,
            last_frame: None,
            visible: false,
            click_through: false,
            hovered: false,
            dpi,
            win_pos: [0, 0],
            last_saved_pos: None,
            positioned: false,
            lock_flash: None,
            hotkeys: (None, None),
        }));
        let raw_state = Box::into_raw(state);
        SetWindowLongPtrW(hwnd, GWL_USERDATA, raw_state as isize);

        let raw_hwnd = hwnd.0 as isize;
        hwnd_slot.store(raw_hwnd, Ordering::Release);
        let _ = ready_tx.send(raw_hwnd);

        // Drain anything already queued before `ready_tx` returned.
        let _ = PostMessageW(Some(hwnd), WM_APP_COMMAND, WPARAM(0), LPARAM(0));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        hwnd_slot.store(0, Ordering::Release);
        CoUninitialize();
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: `GWL_USERDATA` holds the `RefCell<WindowState>` pointer installed after
    // `CreateWindowExW` and cleared/freed in `WM_DESTROY`. Never hold a borrow across
    // `DestroyWindow`, `SendMessageW`, `ReleaseCapture`, or `DefWindowProcW`, and never
    // dereference `state_ptr` on unhandled messages.
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWL_USERDATA) as *mut RefCell<WindowState> };
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    match msg {
        WM_APP_COMMAND => {
            let shutdown = {
                // SAFETY: `state_ptr` is valid until `WM_DESTROY` clears `GWL_USERDATA`.
                let cell = unsafe { &*state_ptr };
                cell.try_borrow_mut()
                    .map(|mut state| state.drain_commands())
                    .unwrap_or(false)
            };
            if shutdown {
                // SAFETY: Borrow of `WindowState` was dropped above; destroying our own HWND.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            let cell = unsafe { &*state_ptr };
            if let Ok(state) = cell.try_borrow() {
                match wparam.0 as i32 {
                    HOTKEY_TOGGLE_OVERLAY => {
                        let _ = state.events.send(OverlayEvent::ToggleOverlay);
                    }
                    HOTKEY_TOGGLE_LOCK => {
                        let _ = state.events.send(OverlayEvent::ToggleLock);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let cell = unsafe { &*state_ptr };
            if let Ok(mut state) = cell.try_borrow_mut()
                && !state.click_through
                && !state.hovered
            {
                state.hovered = true;
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                state.repaint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let cell = unsafe { &*state_ptr };
            if let Ok(mut state) = cell.try_borrow_mut()
                && state.hovered
            {
                state.hovered = false;
                state.repaint();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let show_drag_cursor = {
                let cell = unsafe { &*state_ptr };
                cell.try_borrow().is_ok_and(|state| !state.click_through)
            };
            if show_drag_cursor {
                unsafe {
                    if let Ok(cursor) = LoadCursorW(None, IDC_SIZEALL) {
                        let _: HCURSOR = SetCursor(Some(cursor));
                        return LRESULT(1);
                    }
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONDOWN => {
            let can_drag = {
                let cell = unsafe { &*state_ptr };
                cell.try_borrow().is_ok_and(|state| !state.click_through)
            };
            if can_drag {
                // SAFETY: Borrow of `WindowState` was dropped above before pumping the modal move loop.
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        Some(WPARAM(HTCAPTION as usize)),
                        Some(LPARAM(0)),
                    );
                }
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
                let cell = unsafe { &*state_ptr };
                if let Ok(mut state) = cell.try_borrow_mut() {
                    let (work, virt) = screen_bounds();
                    let clamped = clamp_position(
                        Some([rect.left, rect.top]),
                        [rect.right - rect.left, rect.bottom - rect.top],
                        work,
                        virt,
                    );
                    state.win_pos = clamped;
                    state.last_saved_pos = Some(clamped);
                    state.positioned = true;
                    let _ = state.events.send(OverlayEvent::Moved(clamped));
                    state.repaint();
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            if new_dpi >= 96 {
                let cell = unsafe { &*state_ptr };
                if let Ok(mut state) = cell.try_borrow_mut() {
                    if new_dpi != state.dpi {
                        state.dpi = new_dpi;
                        state.repaint();
                    }
                } else {
                    // Re-entered while `repaint()` already holds the borrow: defer cleanly.
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_DPICHANGED, wparam, lparam);
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == LOCK_FLASH_TIMER_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), LOCK_FLASH_TIMER_ID);
                }
                let cell = unsafe { &*state_ptr };
                if let Ok(mut state) = cell.try_borrow_mut() {
                    state.lock_flash = None;
                    state.repaint();
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            {
                let cell = unsafe { &*state_ptr };
                if let Ok(mut state) = cell.try_borrow_mut() {
                    state.unregister_hotkeys();
                }
            }
            // SAFETY: Borrow of `WindowState` was dropped above; destroying our own HWND.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: Clear `GWL_USERDATA` before reclaiming `Box` so no re-entrant message can
            // observe a freed pointer, mark `hwnd_slot` closed, unregister hotkeys, then quit.
            unsafe {
                SetWindowLongPtrW(hwnd, GWL_USERDATA, 0);
                let mut state = Box::from_raw(state_ptr).into_inner();
                state.hwnd_slot.store(0, Ordering::Release);
                state.unregister_hotkeys();
                drop(state);
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
