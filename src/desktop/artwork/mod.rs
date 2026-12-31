//! Apple motion artwork for the native Blitz renderer.

mod gpu;

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    time::Duration,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use dioxus::{native::DioxusDocument, prelude::*};
use tokio::sync::{OnceCell, Semaphore, oneshot, watch};

use crate::{
    catalog,
    motion::{self, DecodedFrame, Detail},
};

// About two shelves of compressed video ahead of the viewport, with no decoder running.
const PREFETCH_MARGIN: f32 = 480.0;
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
static DOWNLOADS: Semaphore = Semaphore::const_new(6);
// A zoomed cover can use the entire download budget of six cards.
static LARGE_DOWNLOAD: Semaphore = Semaphore::const_new(1);
static PREFETCH: Semaphore = Semaphore::const_new(2);
static FRAMES: tokio::sync::Notify = tokio::sync::Notify::const_new();
#[cfg(test)]
static STREAMS: AtomicUsize = AtomicUsize::new(0);
#[cfg(test)]
static UPLOADS: AtomicUsize = AtomicUsize::new(0);

/// Coalesce all the visible cards' independent clocks into at most one repaint per 33 ms.
pub(super) fn use_video_frames() {
    let window = super::shell::use_window();
    use_future(move || {
        let window = window.clone();
        async move {
            loop {
                FRAMES.notified().await;
                window.redraw();
                tokio::time::sleep(Duration::from_millis(32)).await;
            }
        }
    });
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Visibility { Hidden, Near, Visible }

struct Watch {
    element: String,
    visibility: Signal<Visibility>,
}

thread_local! {
    static WATCHES: RefCell<BTreeMap<usize, Watch>> = const { RefCell::new(BTreeMap::new()) };
}

#[component]
pub(in crate::desktop) fn MotionArtwork(url: String, #[props(default)] large: bool) -> Element {
    let visibility = use_signal(|| Visibility::Hidden);
    let (id, element) = use_hook(|| {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let element = format!("juniper-motion-{id}");
        WATCHES.with_borrow_mut(|watches| {
            watches.insert(id, Watch { element: element.clone(), visibility });
        });
        (id, element)
    });
    use_drop(move || {
        WATCHES.with_borrow_mut(|watches| watches.remove(&id));
    });
    rsx! {
        span { id: element, "data-motion-size": if large { "large" } else { "card" }, "aria-hidden": "true", style: "position:absolute;inset:0;pointer-events:none;",
            if visibility() == Visibility::Visible || (!large && visibility() == Visibility::Near) {
                MotionClip { url, large, visible: visibility() == Visibility::Visible }
            }
        }
    }
}

/// Keep the same request when a preloaded cover enters view. Dropping this component
/// cancels a download, while leaving just the visible area stops only the decoder.
#[component]
fn MotionClip(url: String, large: bool, visible: bool) -> Element {
    let detail = if large { Detail::Large } else { Detail::Card };
    let mut loaded = use_signal(|| None);
    let mut failed = use_signal(|| false);
    let visibility = use_hook(|| watch::Sender::new(visible));
    visibility.send_if_modified(|old| std::mem::replace(old, visible) != visible);
    use_future(move || {
        let url = url.clone();
        let mut visibility = visibility.subscribe();
        async move {
            let mut clip = compressed_clip(&url, detail, &mut visibility).await;
            if clip.is_none() {
                // Retry a failed prefetch once, and only if the cover is on screen.
                tokio::time::sleep(Duration::from_secs(1)).await;
                if visibility.wait_for(|v| *v).await.is_ok() {
                    clip = compressed_clip(&url, detail, &mut visibility).await;
                }
            }
            loaded.set(clip);
        }
    });
    rsx! {
        if visible && !failed() {
            if let Some(clip) = loaded() {
                MotionStream { clip, large, on_failure: move |_| failed.set(true) }
            }
        }
    }
}

#[component]
fn MotionStream(clip: Clip, large: bool, on_failure: EventHandler<()>) -> Element {
    let detail = if large { Detail::Large } else { Detail::Card };
    let mut ready = use_signal(|| false);
    let cancelled = use_hook(|| Arc::new(AtomicBool::new(false)));
    let output: LatestFrame = use_hook(Default::default);
    let cleanup = cancelled.clone();
    let frame_queue = output.clone();
    use_drop(move || cleanup.store(true, Ordering::Relaxed));
    use_future(move || {
        let clip = clip.clone();
        let cancelled = cancelled.clone();
        let output = frame_queue.clone();
        async move {
            let (started, wait_for_start) = oneshot::channel();
            let worker = tokio::task::spawn_blocking(move || {
                let mut started = Some(started);
                #[cfg(test)]
                STREAMS.fetch_add(1, Ordering::SeqCst);
                motion::stream_file(
                    clip.path(),
                    detail,
                    || cancelled.load(Ordering::Relaxed),
                    |frame| {
                        let Some(previous) = output.swap(frame) else {
                            return;
                        };
                        if let Some(started) = started.take() {
                            let _ = started.send(());
                        }
                        if !previous {
                            FRAMES.notify_one();
                        }
                    },
                );
                #[cfg(test)]
                STREAMS.fetch_sub(1, Ordering::SeqCst);
                if started.is_some() && !cancelled.load(Ordering::Relaxed) {
                    clip.invalidate();
                }
            });
            if wait_for_start.await.is_ok() {
                ready.set(true);
            }
            let _ = worker.await;
            on_failure.call(());
        }
    });
    rsx! {
        if ready() {
            MotionCanvas { output, large }
        }
    }
}

#[component]
fn MotionCanvas(output: LatestFrame, large: bool) -> Element {
    let paint = gpu::use_frame_source(output, large);
    rsx! {
        canvas {
            "data-juniper-managed": "true", "data-paint-source": "{paint}",
            style: "position:absolute;inset:0;width:100%;height:100%;",
        }
    }
}

#[derive(Clone, Default)]
struct LatestFrame(Arc<Mutex<Option<DecodedFrame>>>);

impl PartialEq for LatestFrame {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl LatestFrame {
    fn swap(&self, frame: DecodedFrame) -> Option<bool> {
        let previous = self.0.lock().ok()?.replace(frame);
        Some(previous.is_some())
    }

    fn take(&self) -> Option<DecodedFrame> {
        self.0.lock().ok()?.take()
    }
}

/// Keep a read handle to prevent eviction while Media Foundation reopens a loop.
enum ClipFile {
    Cached(PathBuf, Option<std::fs::File>, AtomicBool),
    Temporary(tempfile::TempPath),
}

impl Drop for ClipFile {
    fn drop(&mut self) {
        if let Self::Cached(path, guard, invalid) = self && *invalid.get_mut() {
            drop(guard.take());
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Clone)]
struct Clip(Arc<ClipFile>);

impl PartialEq for Clip {
    fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}

impl Clip {
    fn path(&self) -> &Path {
        match &*self.0 {
            ClipFile::Cached(path, ..) => path,
            ClipFile::Temporary(path) => path,
        }
    }

    fn invalidate(&self) {
        if let ClipFile::Cached(_, _, invalid) = &*self.0 {
            invalid.store(true, Ordering::Relaxed);
        }
    }

    fn open(path: &Path, detail: Detail) -> Option<Self> {
        use std::{io::Read, os::windows::fs::OpenOptionsExt};
        // FILE_SHARE_READ: a playing loop cannot be replaced under the decoder.
        let mut file = std::fs::File::options().read(true).share_mode(1).open(path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > detail.max_bytes() as u64
            || meta.modified().ok()?.elapsed().is_ok_and(|age| age > Duration::from_secs(30 * 86400))
        {
            return None;
        }
        let mut header = [0; 8];
        file.read_exact(&mut header).ok()?;
        (&header[4..] == b"ftyp").then(|| Self(Arc::new(ClipFile::Cached(path.to_owned(), Some(file), AtomicBool::new(false)))))
    }

    fn store(path: &Path, bytes: &[u8], detail: Detail) -> Option<Self> {
        if bytes.get(4..8)? != b"ftyp" || bytes.len() > detail.max_bytes() {
            return None;
        }
        if crate::art::write_clip(path, bytes).is_ok()
            && let Some(clip) = Self::open(path, detail)
        {
            return Some(clip);
        }
        motion::temporary_clip(bytes).map(|p| Self(Arc::new(ClipFile::Temporary(p))))
    }
}

type PendingClips = HashMap<String, std::sync::Weak<OnceCell<Option<Clip>>>>;
static PENDING: LazyLock<Mutex<PendingClips>> = LazyLock::new(Default::default);
static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| catalog::http_client().ok());

// The disk index recognises only 64 hex digits. Preserve existing card cache keys.
fn clip_key(url: &str, detail: Detail) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    if detail == Detail::Large {
        hash.update(b"large\0");
    }
    hash.update(url.as_bytes());
    format!("{:x}", hash.finalize())
}

async fn compressed_clip(url: &str, detail: Detail, visibility: &mut watch::Receiver<bool>) -> Option<Clip> {
    let url = motion::manifest_url(url)?;
    let key = clip_key(url.as_str(), detail);
    let entry = {
        let mut pending = PENDING.lock().ok()?;
        pending.retain(|_, entry| entry.strong_count() > 0);
        let slot = pending.entry(key.clone()).or_default();
        slot.upgrade().unwrap_or_else(|| {
            let entry = Arc::new(OnceCell::new());
            *slot = Arc::downgrade(&entry);
            entry
        })
    };
    entry.get_or_init(|| async {
        let path = crate::model::app_data().join("motion-artwork")
            .join(format!("{key}.mp4"));
        let cached = path.clone();
        if let Some(clip) = tokio::task::spawn_blocking(move || Clip::open(&cached, detail)).await.ok()? {
            return Some(clip);
        }
        #[cfg(test)]
        if std::env::var_os("JUNIPER_QA_CACHE_ONLY").is_some() {
            return None;
        }
        // Promote a queued prefetch immediately as its row enters the viewport.
        let _prefetch = tokio::select! {
            biased;
            visible = visibility.wait_for(|v| *v) => { visible.ok()?; None }
            permit = PREFETCH.acquire() => Some(permit.ok()?),
        };
        let slot = if detail == Detail::Large {
            LARGE_DOWNLOAD.acquire().await.ok()?
        } else {
            DOWNLOADS.acquire().await.ok()?
        };
        let bytes = motion::download(CLIENT.as_ref()?, url.as_str(), detail).await?;
        tokio::task::spawn_blocking(move || {
            // Hold the permit until the buffer is released, even if the viewer closes.
            let _slot = slot;
            Clip::store(&path, &bytes, detail)
        }).await.ok()?
    }).await.clone()
}

/// The launcher calls this after layout/scroll updates and on window occlusion or focus changes.
/// Returns `true` when any cover changed visibility so decoders can stop or resume immediately.
pub(in crate::desktop) fn refresh_visibility(doc: &DioxusDocument, window_visible: bool) -> bool {
    let mut changed = false;
    WATCHES.with_borrow(|watches| {
        for watch in watches.values() {
            let next = target_visibility(window_visible, || artwork_bounds(doc, &watch.element));
            let mut visibility = watch.visibility;
            if *visibility.peek() != next {
                visibility.set(next);
                changed = true;
            }
        }
    });
    changed
}

fn target_visibility(
    window_visible: bool,
    bounds: impl FnOnce() -> Option<ArtworkBounds>,
) -> Visibility {
    if window_visible {
        bounds().map_or(Visibility::Hidden, ArtworkBounds::visibility)
    } else {
        Visibility::Hidden
    }
}

#[derive(Clone, Copy)]
struct ArtworkBounds {
    cover: [f32; 4],
    viewport: [f32; 4],
}

impl ArtworkBounds {
    fn visibility(self) -> Visibility {
        if self.visible_area(0.0) > 0.0 {
            Visibility::Visible
        } else if self.visible_area(PREFETCH_MARGIN) > 0.0 {
            Visibility::Near
        } else {
            Visibility::Hidden
        }
    }
    fn visible_area(self, margin: f32) -> f32 {
        let [x, y, right, bottom] = self.cover;
        let [l, t, r, b] = self.viewport;
        let w = right.min(r + margin) - x.max(l - margin);
        let h = bottom.min(b + margin) - y.max(t - margin);
        if w >= 2.0 && h >= 2.0 { w * h } else { 0.0 }
    }
}

/// All clipping boxes use the same preload margin, so intersect them only once.
fn artwork_bounds(doc: &DioxusDocument, element: &str) -> Option<ArtworkBounds> {
    let mut node = doc.get_node(doc.get_element_by_id(element)?)?;
    let viewport = doc.viewport();
    let scale = viewport.scale();
    let scroll = doc.viewport_scroll();
    let rect_for = |node: &blitz_dom::Node| {
        let origin =
            node.absolute_position(node.scroll_offset.x as f32, node.scroll_offset.y as f32);
        let size = node.final_layout.size;
        let left = origin.x - scroll.x as f32;
        let top = origin.y - scroll.y as f32;
        [left, top, left + size.width, top + size.height]
    };
    let cover = rect_for(node);
    let mut left = 0.0_f32;
    let mut top = 0.0_f32;
    let mut right = viewport.window_size.0 as f32 / scale;
    let mut bottom = viewport.window_size.1 as f32 / scale;
    while let Some(parent) = node.layout_parent.get() {
        node = doc.get_node(parent)?;
        let overflow = node.style.overflow;
        if overflow.x == Default::default() && overflow.y == Default::default() { continue; }
        let [clip_left, clip_top, clip_right, clip_bottom] = rect_for(node);
        if overflow.x != Default::default() {
            left = left.max(clip_left);
            right = right.min(clip_right);
        }
        if overflow.y != Default::default() {
            top = top.max(clip_top);
            bottom = bottom.min(clip_bottom);
        }
    }
    Some(ArtworkBounds { cover, viewport: [left, top, right, bottom] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "opens a temporary Windows GPU window with five motion covers"]
    fn motion_window_fixture() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _entered = rt.enter();
        assert_eq!(std::env::var("JUNIPER_TEST_MIXES").unwrap().lines().count(), 5);
        let mut settings = crate::model::Settings::default();
        settings.window = [980., 550.];
        crate::desktop::shell::launch_fixture(motion_fixture, &settings);
        assert!(CHECKED.load(Ordering::SeqCst), "visible → offscreen → visible");
    }

    static CHECKED: AtomicBool = AtomicBool::new(false);

    /// Same generated H.264 fixtures and cache-only environment as scripts/qa.ps1.
    #[test]
    #[ignore = "requires a synthetic cached H.264 clip, Media Foundation and a WGPU adapter"]
    fn motion_visibility_frames() {
        use crate::desktop::shell::Headless;
        fn fixture() -> Element {
            use_video_frames();
            let url = std::env::var("JUNIPER_TEST_MIXES").unwrap().lines().next().unwrap().to_owned();
            rsx! {
                div { id: "art-scroll", style: "width:400px;height:340px;overflow-y:scroll;",
                    div { style: "width:240px;height:240px;position:relative;overflow:hidden;",
                        MotionArtwork { url }
                    }
                    div { style: "height:1400px;" }
                }
            }
        }
        assert!(std::env::var_os("JUNIPER_QA_CACHE_ONLY").is_some());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _entered = rt.enter();
        let mut upload = gpu::upload_probe();
        let mut doc = Headless::new(fixture, 640, 480);
        let mut valid = true;
        for (phase, shown, occluded, dy, active) in [
            ("visible", true, false, 0., true),
            ("tray", false, false, 0., false),
            ("restored", true, false, 0., true),
            ("occluded", true, true, 0., false),
            ("revealed", true, false, 0., true),
            ("offscreen", true, false, 400., false),
            ("returned", true, false, -400., true),
        ] {
            doc.motion_visibility(shown, occluded);
            doc.scroll("#art-scroll", 0., dy);
            let mut pump = |duration| {
                let until = std::time::Instant::now() + duration;
                let mut paints = 0;
                let mut commands = 0;
                while std::time::Instant::now() < until {
                    if let Some(count) = doc.motion_frame() {
                        upload();
                        paints += 1;
                        commands += count.commands();
                    }
                    std::thread::sleep(Duration::from_millis(6));
                }
                (paints, commands)
            };
            pump(Duration::from_millis(950));
            let start = UPLOADS.load(Ordering::SeqCst);
            let (paints, commands) = pump(Duration::from_millis(650));
            let streams = STREAMS.load(Ordering::SeqCst);
            let uploads = UPLOADS.load(Ordering::SeqCst) - start;
            eprintln!("MOTION {phase} streams={streams} uploads={uploads} paints={paints} commands={commands}");
            valid &= if active {
                streams == 1 && uploads >= 5 && paints >= 5 && commands > 0
            } else {
                streams == 0 && uploads == 0 && paints == 0 && commands == 0
            };
        }
        assert!(valid, "decoder, upload or redraw failed to stop or resume");
    }

    fn motion_fixture() -> Element {
        use_video_frames();
        let window = crate::desktop::shell::use_window();
        let urls = std::env::var("JUNIPER_TEST_MIXES").unwrap();
        use_future(move || {
            let window = window.clone();
            async move {
                let mut ok = true;
                for (offset, expected) in [(0., 5), (350., 0), (-350., 5)] {
                    window.scroll_by("motion-scroll", 0., offset);
                    tokio::time::sleep(Duration::from_millis(1400)).await;
                    let before = UPLOADS.load(Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(650)).await;
                    let count = STREAMS.load(Ordering::SeqCst);
                    let uploaded = UPLOADS.load(Ordering::SeqCst) - before;
                    eprintln!("motion window: offset {offset}, {count} streams, {uploaded} video frames");
                    ok &= count == expected && if expected == 0 { uploaded == 0 } else { uploaded >= 15 };
                }
                CHECKED.store(ok, Ordering::SeqCst);
                crate::desktop::shell::later(window, |w| w.close());
            }
        });
        rsx! {
            div { id: "motion-scroll", style: "width:980px;height:520px;overflow-y:scroll;background-color:#101014;",
                div { style: "display:flex;gap:12px;padding:24px;",
                    for url in urls.lines() {
                        div { style: "width:168px;height:168px;position:relative;overflow:hidden;border-radius:8px;",
                            MotionArtwork { url: url.to_owned() }
                        }
                    }
                }
                div { style: "height:1200px;background-color:#171721;" }
            }
        }
    }

    #[test]
    #[ignore = "requires five Apple motion manifests and Windows Media Foundation"]
    fn live_motion_mix() {
        let urls = std::env::var("JUNIPER_TEST_MIXES").unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let jobs: Vec<_> = urls.lines().enumerate().map(|(i, url)| {
            let url = url.to_owned();
            runtime.spawn(async move {
                let begin = std::time::Instant::now();
                let clip = compressed_clip(&url, Detail::Card, &mut watch::channel(true).1).await.expect("clip");
                let load = begin.elapsed();
                tokio::task::spawn_blocking(move || {
                    use std::cell::Cell;
                    let frames = Cell::new(0);
                    let mut first = None;
                    let mut different = false;
                    let start = std::time::Instant::now();
                    motion::stream_file(clip.path(), Detail::Card, || frames.get() >= 20 || start.elapsed().as_secs() >= 6, |frame| {
                        frames.set(frames.get() + 1);
                        let initial = first.get_or_insert_with(|| (start.elapsed(), frame.bgra.clone()));
                        different |= initial.1 != frame.bgra;
                    });
                    eprintln!("mix {i}: load {load:?}, first {:?}, frames {}, changed {different}, elapsed {:?}",
                        first.map(|x| x.0), frames.get(), start.elapsed());
                    frames.get() == 20 && different
                }).await.unwrap()
            })
        }).collect();
        assert_eq!(jobs.len(), 5);
        let mut passed = 0;
        for job in jobs {
            passed += usize::from(runtime.block_on(job).unwrap_or_default());
        }
        assert_eq!(passed, 5);
    }

    #[test]
    fn zoom_and_card_clips_have_separate_indexable_keys() {
        use sha2::{Digest, Sha256};
        let url = "https://mvod.itunes.apple.com/a/master.m3u8";
        let card = clip_key(url, Detail::Card);
        let large = clip_key(url, Detail::Large);
        assert_eq!(card, format!("{:x}", Sha256::digest(url.as_bytes())));
        assert_ne!(card, large);
        assert_eq!(large.len(), 64);
        assert!(large.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn motion_clips_reopen_from_disk_and_reject_bad_headers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{:064x}.mp4", 1));
        let bytes = b"\0\0\0\x18ftypisom";
        assert!(Clip::open(&path, Detail::Card).is_none());
        assert!(Clip::store(&path, b"not a clip", Detail::Card).is_none());
        let clip = Clip::store(&path, bytes, Detail::Card).unwrap();
        assert_eq!(clip.path(), path);
        drop(clip);
        assert_eq!(std::fs::read(Clip::open(&path, Detail::Card).unwrap().path()).unwrap(), bytes);
        std::fs::write(&path, b"bad").unwrap();
        assert!(Clip::open(&path, Detail::Card).is_none());
    }

    #[test]
    fn motion_whole_row_enters_view_and_stops_past_the_clip() {
        let states = |y: f32| (0..5).map(|i| {
            let x = i as f32 * 180.;
            ArtworkBounds { cover: [x, y, x + 166., y + 166.], viewport: [0., 0., 900., 540.] }.visibility()
        }).collect::<Vec<_>>();
        assert_eq!(states(1100.), [Visibility::Hidden; 5]);
        assert_eq!(states(680.), [Visibility::Near; 5]);
        assert_eq!(states(520.), [Visibility::Visible; 5]);
        assert_eq!(states(100.), [Visibility::Visible; 5]);
        assert_eq!(states(-170.), [Visibility::Near; 5]);
        assert_eq!(states(-710.), [Visibility::Hidden; 5]);
    }

    #[test]
    fn clipping_keeps_prefetch_separate_from_playback() {
        let b = ArtworkBounds { cover: [40., 99., 90., 149.], viewport: [50., 20., 100., 100.] };
        assert_eq!(b.visible_area(0.), 0.);
        assert_eq!(b.visible_area(1.), 82.);
        assert_eq!(b.visible_area(50.), 2500.);
    }

    #[test]
    fn slow_painter_gets_latest_frame_without_accumulating_frames() {
        let output = LatestFrame::default();
        let frame = |value| DecodedFrame {
            width: 1,
            height: 1,
            bgra: vec![value, 0, 0, 0],
        };
        assert_eq!(output.swap(frame(1)), Some(false));
        assert_eq!(output.swap(frame(2)), Some(true));
        assert_eq!(output.take().unwrap().bgra[0], 2);
        assert!(output.take().is_none());
        assert_eq!(output.swap(frame(3)), Some(false));
    }

    #[test]
    fn background_hides_motion_covers_and_foreground_restores_them() {
        let onscreen = ArtworkBounds {
            cover: [20., 20., 186., 186.],
            viewport: [0., 0., 900., 540.],
        };
        let near = ArtworkBounds {
            cover: [20., 680., 186., 846.],
            viewport: [0., 0., 900., 540.],
        };
        assert_eq!(target_visibility(true, || Some(onscreen)), Visibility::Visible);
        assert_eq!(target_visibility(true, || Some(near)), Visibility::Near);
        // Unfocused/occluded window pauses covers without inspecting layout bounds.
        assert_eq!(
            target_visibility(false, || -> Option<ArtworkBounds> { panic!("should not measure hidden window") }),
            Visibility::Hidden
        );
        // Returning to foreground restores the exact visibility state.
        assert_eq!(target_visibility(true, || Some(onscreen)), Visibility::Visible);
    }
}
