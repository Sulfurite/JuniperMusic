//! Apple motion artwork for the native Blitz renderer.

mod gpu;

use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use dioxus::{native::DioxusDocument, prelude::*};
use tokio::sync::{OnceCell, Semaphore, oneshot};

use crate::{
    catalog,
    motion::{self, DecodedFrame},
};

const MAX_PLAYING: usize = 2;
const MAX_CACHED_CLIPS: usize = 3;
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
static DECODE_SLOTS: Semaphore = Semaphore::const_new(MAX_PLAYING);

struct Watch {
    element: String,
    visible: Signal<bool>,
    failed: Signal<bool>,
}

thread_local! {
    static WATCHES: RefCell<BTreeMap<usize, Watch>> = const { RefCell::new(BTreeMap::new()) };
}

#[component]
pub(in crate::desktop) fn MotionArtwork(url: String) -> Element {
    let visible = use_signal(|| false);
    let mut failed = use_signal(|| false);
    let (id, element) = use_hook(|| {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let element = format!("juniper-motion-{id}");
        WATCHES.with_borrow_mut(|watches| {
            watches.insert(
                id,
                Watch {
                    element: element.clone(),
                    visible,
                    failed,
                },
            );
        });
        (id, element)
    });
    use_drop(move || {
        WATCHES.with_borrow_mut(|watches| watches.remove(&id));
    });
    rsx! {
        span { id: element, "aria-hidden": "true", style: "position:absolute;inset:0;pointer-events:none;",
            if visible() && !failed() {
                MotionStream { url, on_failure: move |_| failed.set(true) }
            }
        }
    }
}

#[component]
fn MotionStream(url: String, on_failure: EventHandler<()>) -> Element {
    let mut ready = use_signal(|| false);
    let cancelled = use_hook(|| Arc::new(AtomicBool::new(false)));
    let output: LatestFrame = use_hook(Default::default);
    let wake: Arc<dyn Fn() + Send + Sync> = use_hook(|| {
        let window = super::shell::window();
        Arc::new(window.redraw_notifier())
    });
    let cleanup = cancelled.clone();
    let frame_queue = output.clone();
    use_drop(move || cleanup.store(true, Ordering::Relaxed));
    use_future(move || {
        let url = url.clone();
        let cancelled = cancelled.clone();
        let output = frame_queue.clone();
        let wake = wake.clone();
        async move {
            let Some(bytes) = compressed_clip(&url).await else {
                on_failure.call(());
                return;
            };
            let Ok(slot) = DECODE_SLOTS.acquire().await else {
                on_failure.call(());
                return;
            };
            let (started, wait_for_start) = oneshot::channel();
            let worker = tokio::task::spawn_blocking(move || {
                let _slot = slot;
                let mut started = Some(started);
                motion::stream_frames(
                    &bytes,
                    || cancelled.load(Ordering::Relaxed),
                    |frame| {
                        let Some(previous) = output.swap(frame) else {
                            return;
                        };
                        if let Some(started) = started.take() {
                            let _ = started.send(());
                        }
                        if !previous {
                            wake();
                        }
                    },
                );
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
            MotionCanvas { output }
        }
    }
}

/// An Apple Music video preview with sound (`motion::play_preview`), letterboxed in its
/// parent. `on_end` receives whether the clip played to its end.
#[component]
pub(in crate::desktop) fn PreviewVideo(url: String, volume: f64, on_end: EventHandler<bool>) -> Element {
    let mut size = use_signal(|| None::<(u32, u32)>);
    let cancelled = use_hook(|| Arc::new(AtomicBool::new(false)));
    let output: LatestFrame = use_hook(Default::default);
    let wake: Arc<dyn Fn() + Send + Sync> = use_hook(|| {
        let window = super::shell::window();
        Arc::new(window.redraw_notifier())
    });
    let cleanup = cancelled.clone();
    let frame_queue = output.clone();
    use_drop(move || cleanup.store(true, Ordering::Relaxed));
    use_future(move || {
        let url = url.clone();
        let cancelled = cancelled.clone();
        let output = frame_queue.clone();
        let wake = wake.clone();
        async move {
            let (started, wait_for_start) = oneshot::channel();
            let worker = tokio::task::spawn_blocking(move || {
                let mut started = Some(started);
                motion::play_preview(
                    &url,
                    volume,
                    || cancelled.load(Ordering::Relaxed),
                    |frame| {
                        let dimensions = (frame.width, frame.height);
                        let Some(previous) = output.swap(frame) else {
                            return;
                        };
                        if let Some(started) = started.take() {
                            let _ = started.send(dimensions);
                        }
                        if !previous {
                            wake();
                        }
                    },
                )
            });
            if let Ok(dimensions) = wait_for_start.await {
                size.set(Some(dimensions));
            }
            let finished = worker.await.unwrap_or(false);
            on_end.call(finished);
        }
    });
    rsx! {
        div { style: "position:absolute;inset:0;display:flex;align-items:center;justify-content:center;background:#000;",
            if let Some((width, height)) = size() {
                div { style: "position:relative;height:100%;max-width:100%;aspect-ratio:{width} / {height};",
                    MotionCanvas { output: output.clone() }
                }
            }
        }
    }
}

#[component]
fn MotionCanvas(output: LatestFrame) -> Element {
    let paint = gpu::use_frame_source(output);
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

type CachedClip = Arc<OnceCell<Arc<Vec<u8>>>>;
static CLIP_CACHE: Mutex<VecDeque<(String, CachedClip)>> = Mutex::new(VecDeque::new());
static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| catalog::http_client().ok());

async fn compressed_clip(url: &str) -> Option<Arc<Vec<u8>>> {
    let client = CLIENT.as_ref()?;
    let entry = {
        let mut cache = CLIP_CACHE.lock().ok()?;
        let (key, entry) = match cache.iter().position(|(key, _)| key == url) {
            Some(index) => cache.remove(index)?,
            None => (url.to_owned(), Arc::new(OnceCell::new())),
        };
        cache.push_back((key, entry.clone()));
        if cache.len() > MAX_CACHED_CLIPS {
            cache.pop_front();
        }
        entry
    };
    entry
        .get_or_try_init(|| async { motion::download(client, url).await.map(Arc::new).ok_or(()) })
        .await
        .ok()
        .cloned()
}

/// The launcher calls this after layout/scroll updates and on window occlusion.
pub(in crate::desktop) fn refresh_visibility(doc: &DioxusDocument, window_visible: bool) {
    WATCHES.with_borrow(|watches| {
        let mut visible = Vec::new();
        if window_visible {
            for (&id, watch) in watches.iter() {
                if *watch.failed.peek() {
                    continue;
                }
                if let Some(area) = visible_area(doc, &watch.element) {
                    visible.push((id, area));
                }
            }
        }
        visible.sort_unstable_by(|(a_id, a_area), (b_id, b_area)| {
            b_area.total_cmp(a_area).then_with(|| a_id.cmp(b_id))
        });
        for (&id, watch) in watches.iter() {
            let should_play = visible
                .iter()
                .take(MAX_PLAYING)
                .any(|(playing, _)| *playing == id);
            if *watch.visible.peek() != should_play {
                let mut signal = watch.visible;
                signal.set(should_play);
            }
        }
    });
}

fn visible_area(doc: &DioxusDocument, element: &str) -> Option<f32> {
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
    let [mut left, mut top, mut right, mut bottom] = rect_for(node);
    left = left.max(0.0);
    top = top.max(0.0);
    right = right.min(viewport.window_size.0 as f32 / scale);
    bottom = bottom.min(viewport.window_size.1 as f32 / scale);
    while let Some(parent) = node.layout_parent.get() {
        node = doc.get_node(parent)?;
        let [clip_left, clip_top, clip_right, clip_bottom] = rect_for(node);
        if node.style.overflow.x != Default::default() {
            left = left.max(clip_left);
            right = right.min(clip_right);
        }
        if node.style.overflow.y != Default::default() {
            top = top.max(clip_top);
            bottom = bottom.min(clip_bottom);
        }
    }
    let width = right - left;
    let height = bottom - top;
    (width >= 2.0 && height >= 2.0).then_some(width * height)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
