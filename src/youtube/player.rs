//! The YouTube player window: a separate process with its own WebView that
//! hosts the YouTube IFrame player. The main interface stays free of web
//! content, and the player's cookies live in their own profile.
//!
//! The page is served from a local origin (`http://juniper.localhost`) because
//! YouTube refuses embeds that arrive without a referrer. When a video cannot
//! be embedded the clip opens in the browser instead.

use std::{borrow::Cow, ffi::OsString};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Icon, WindowBuilder},
};
use wry::{
    NewWindowResponse, WebContext, WebViewBuilder,
    http::{Response, header::CONTENT_TYPE},
};

const FLAG: &str = "--youtube-player";
#[cfg(windows)]
const PAGE: &str = "http://juniper.localhost/player";
#[cfg(not(windows))]
const PAGE: &str = "juniper://localhost/player";

/// Opens the player for `id` in a new process. Returns false when the process
/// could not start, so the caller can fall back to the browser.
pub(crate) fn open(id: &str, title: &str) -> bool {
    super::valid_id(id)
        && std::env::current_exe()
            .and_then(|exe| std::process::Command::new(exe).args([FLAG, id, title]).spawn())
            .is_ok()
}

/// The video id and title when this process was started as the player.
pub(crate) fn requested() -> Option<(String, String)> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != OsString::from(FLAG) {
        return None;
    }
    let id = args.next()?.into_string().ok().filter(|id| super::valid_id(id))?;
    let title = args.next().and_then(|title| title.into_string().ok()).unwrap_or_default();
    Some((id, title))
}

fn page(id: &str) -> String {
    // `id` is validated to [A-Za-z0-9_-]{11}, so it is safe inside the script.
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8">
<meta name="referrer" content="strict-origin-when-cross-origin">
<style>html,body{{margin:0;height:100%;background:#000;overflow:hidden}}#player{{width:100%;height:100%;border:0}}</style>
</head><body><div id="player"></div>
<script>
function fail(reason) {{ window.ipc.postMessage("fallback:" + reason); }}
function onYouTubeIframeAPIReady() {{
  new YT.Player("player", {{
    videoId: "{id}",
    host: "https://www.youtube-nocookie.com",
    playerVars: {{ autoplay: 1, playsinline: 1, rel: 0, origin: location.origin }},
    events: {{ onError: event => fail(event.data) }},
  }});
}}
</script>
<script src="https://www.youtube.com/iframe_api" onerror="fail('api')"></script>
</body></html>"#
    )
}

enum PlayerEvent {
    /// The clip cannot play here; open it in the browser and quit.
    Fallback,
}

pub(crate) fn run(id: &str, title: &str) {
    if let Err(error) = show(id, title) {
        eprintln!("YouTube player: {error}");
        let _ = webbrowser::open(&super::watch_url(id));
    }
}

fn show(id: &str, title: &str) -> Result<(), Box<dyn std::error::Error>> {
    let event_loop = EventLoopBuilder::<PlayerEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let icon = image::load_from_memory(include_bytes!("../../assets/juniper.png")).ok().and_then(|image| {
        let rgba = image.into_rgba8();
        let (width, height) = rgba.dimensions();
        Icon::from_rgba(rgba.into_raw(), width, height).ok()
    });
    let window_title = if title.is_empty() { "YouTube".to_owned() } else { format!("{title} — YouTube") };
    let window = WindowBuilder::new()
        .with_title(window_title)
        .with_window_icon(icon)
        .with_inner_size(LogicalSize::new(960.0, 540.0))
        .with_min_inner_size(LogicalSize::new(320.0, 180.0))
        .build(&event_loop)?;
    let mut context = WebContext::new(Some(crate::model::app_data().join("youtube-webview")));
    let html = page(id);
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_custom_protocol("juniper".into(), move |_, request| {
            let found = request.uri().path() == "/player";
            Response::builder()
                .status(if found { 200 } else { 404 })
                .header(CONTENT_TYPE, "text/html; charset=utf-8")
                .body(Cow::Owned(if found { html.clone().into_bytes() } else { Vec::new() }))
                .expect("static response")
        })
        .with_url(PAGE)
        .with_autoplay(true)
        .with_background_color((0, 0, 0, 255))
        .with_navigation_handler(|url| url == PAGE)
        // Links out of the player ("Watch on YouTube", the channel) go to the browser.
        .with_new_window_req_handler(|url, _| {
            if url.starts_with("https://") {
                let _ = webbrowser::open(&url);
            }
            NewWindowResponse::Deny
        })
        .with_ipc_handler(move |request| {
            if request.body().starts_with("fallback:") {
                let _ = proxy.send_event(PlayerEvent::Fallback);
            }
        })
        .build(&window)?;
    let watch = super::watch_url(id);
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let _ = (&webview, &context);
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            Event::UserEvent(PlayerEvent::Fallback) => {
                let _ = webbrowser::open(&watch);
                *flow = ControlFlow::Exit;
            }
            _ => {}
        }
    })
}
