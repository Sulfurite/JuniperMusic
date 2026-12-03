//! One isolated WebView2 process for the official YouTube IFrame player.

use std::{borrow::Cow, ffi::OsString, io, process::Stdio};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::run_return::EventLoopExtRunReturn,
    window::{Fullscreen, Icon, WindowBuilder},
};
use tokio::process::{Child, Command};
#[cfg(windows)]
use wry::WebViewBuilderExtWindows;
use wry::{
    NewWindowResponse, WebContext, WebViewBuilder,
    http::{Response, header::CONTENT_TYPE},
};

const FLAG: &str = "--youtube-player";
const PROTOCOL: &str = "sulfurite";
#[cfg(windows)]
const PAGE: &str = "https://sulfurite.junipermusic/player";
#[cfg(not(windows))]
const PAGE: &str = "sulfurite://junipermusic/player";
pub(crate) const BROWSER_OPENED: i32 = 12;
const PLAYER_FAILED: i32 = 13;

pub(crate) fn open(id: &str, title: &str) -> io::Result<Child> {
    if !super::valid_id(id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid YouTube video ID",
        ));
    }
    Command::new(std::env::current_exe()?)
        .args([FLAG, id, title])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
}

pub(crate) fn requested() -> Option<(String, String)> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != OsString::from(FLAG) {
        return None;
    }
    let id = args
        .next()?
        .into_string()
        .ok()
        .filter(|id| super::valid_id(id))?;
    let title = args
        .next()
        .and_then(|title| title.into_string().ok())
        .unwrap_or_default();
    Some((id, title))
}

fn page(id: &str) -> String {
    // The launcher validates the ID against the URL-safe alphabet before
    // inserting it into JavaScript. No credential passes to this process.
    format!(
        r#"<!doctype html><html lang="ru"><head><meta charset="utf-8">
<meta name="referrer" content="strict-origin-when-cross-origin">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' https://www.youtube.com https://s.ytimg.com; frame-src https://www.youtube.com https://www.youtube-nocookie.com; style-src 'unsafe-inline'">
<style>
html,body{{margin:0;height:100%;background:#000;overflow:hidden}}
#stage,#player{{width:100%;height:100%;border:0}}
#error{{color:#fff;font:16px system-ui;max-width:28rem;margin:10vh auto;padding:16px}}
button{{background:#eee;color:#101010;border:0;border-radius:6px;padding:.65rem 1rem;margin:.5rem .3rem .5rem 0;font:inherit}}
</style></head>
<body><main id="stage"><div id="player"></div></main>
<section id="error" hidden><h1>YouTube</h1><p id="reason"></p>
<button id="external">Открыть на YouTube</button><button id="retry">Повторить</button>
</section>
<script>
const errorMessages = {{
  5: "Не удалось воспроизвести видео.",
  100: "Это видео удалено или стало закрытым.",
  101: "Автор запретил просмотр этого клипа во встроенном проигрывателе.",
  150: "Автор запретил просмотр этого клипа во встроенном проигрывателе.",
  153: "YouTube не принял идентификатор встроенного проигрывателя."
}};
let player;
const timeout = setTimeout(() => fail(), 18000);
function fail(reason) {{
  clearTimeout(timeout);
  if (player) player.destroy();
  document.getElementById("stage").hidden = true;
  document.getElementById("reason").textContent = errorMessages[reason] || "Проигрыватель YouTube недоступен.";
  document.getElementById("error").hidden = false;
}}
document.getElementById("external").onclick = () => window.ipc.postMessage("browser");
document.getElementById("retry").onclick = () => location.reload();
document.addEventListener("fullscreenchange", () =>
  window.ipc.postMessage(document.fullscreenElement ? "fullscreen:on" : "fullscreen:off"));
function onYouTubeIframeAPIReady() {{
  player = new YT.Player("player", {{
    videoId: "{id}",
    host: "https://www.youtube-nocookie.com",
    playerVars: {{ playsinline: 1, fs: 1, rel: 0, origin: location.origin }},
    events: {{
      onReady: () => clearTimeout(timeout),
      onError: event => fail(event.data),
    }},
  }});
}}
</script>
<script src="https://www.youtube.com/iframe_api" onerror="fail()"></script>
</body></html>"#
    )
}

enum PlayerEvent {
    Browser(String),
    Fullscreen(bool),
}

fn allowed_external(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && matches!(
                url.host_str(),
                Some("www.youtube.com" | "youtube.com" | "youtu.be" | "m.youtube.com")
            )
    })
}

pub(crate) fn run(id: &str, title: &str) {
    let status = match show(id, title) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("YouTube player: {error}");
            PLAYER_FAILED
        }
    };
    std::process::exit(status);
}

fn show(id: &str, title: &str) -> Result<i32, Box<dyn std::error::Error>> {
    let mut event_loop = EventLoopBuilder::<PlayerEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let external_proxy = proxy.clone();
    let icon = image::load_from_memory(include_bytes!("../../assets/juniper.png"))
        .ok()
        .and_then(|image| {
            let rgba = image.into_rgba8();
            let (width, height) = rgba.dimensions();
            Icon::from_rgba(rgba.into_raw(), width, height).ok()
        });
    let window_title = if title.is_empty() {
        "YouTube".to_owned()
    } else {
        format!("{title} — YouTube")
    };
    let window = WindowBuilder::new()
        .with_title(window_title)
        .with_window_icon(icon)
        .with_inner_size(LogicalSize::new(960.0, 540.0))
        .with_min_inner_size(LogicalSize::new(480.0, 270.0))
        .build(&event_loop)?;
    let mut context = WebContext::new(Some(crate::model::app_data().join("youtube-webview")));
    let html = page(id);
    let watch = super::watch_url(id);
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_custom_protocol(PROTOCOL.into(), move |_, request| {
            let found = request.uri().path() == "/player";
            Response::builder()
                .status(if found { 200 } else { 404 })
                .header(CONTENT_TYPE, "text/html; charset=utf-8")
                .header("Referrer-Policy", "strict-origin-when-cross-origin")
                .header("Cache-Control", "no-store")
                .body(Cow::Owned(if found {
                    html.clone().into_bytes()
                } else {
                    Vec::new()
                }))
                .expect("static response")
        })
        .with_url(PAGE)
        .with_background_color((0, 0, 0, 255))
        .with_navigation_handler(|url| url == PAGE)
        .with_new_window_req_handler(move |url, _| {
            if allowed_external(&url) {
                let _ = external_proxy.send_event(PlayerEvent::Browser(url));
            }
            NewWindowResponse::Deny
        })
        .with_ipc_handler(move |request| {
            if request.uri() != PAGE {
                return;
            }
            let event = match request.body().as_str() {
                "browser" => PlayerEvent::Browser(watch.clone()),
                "fullscreen:on" => PlayerEvent::Fullscreen(true),
                "fullscreen:off" => PlayerEvent::Fullscreen(false),
                _ => return,
            };
            let _ = proxy.send_event(event);
        });
    // WebView2 treats the local page as HTTPS at the stable application
    // identity, so cross-origin iframe requests carry the matching Referer.
    #[cfg(windows)]
    let builder = builder.with_https_scheme(true);
    let webview = builder.build(&window)?;
    let exit = event_loop.run_return(|event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *flow = ControlFlow::Exit,
            Event::UserEvent(PlayerEvent::Browser(url)) => {
                *flow = ControlFlow::ExitWithCode(if webbrowser::open(&url).is_ok() {
                    BROWSER_OPENED
                } else {
                    PLAYER_FAILED
                });
            }
            Event::UserEvent(PlayerEvent::Fullscreen(on)) => {
                window.set_fullscreen(on.then(|| Fullscreen::Borderless(window.current_monitor())));
            }
            _ => {}
        }
    });
    drop(webview);
    Ok(exit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricts_redirects_to_real_youtube_origins() {
        assert!(allowed_external(
            "https://www.youtube.com/watch?v=GX8Hg6kWQYI"
        ));
        assert!(!allowed_external(
            "https://www.youtube.com.evil.example/watch?v=GX8Hg6kWQYI"
        ));
        assert!(!allowed_external("https://www.youtube.com@evil.example/"));
        assert!(!allowed_external("http://www.youtube.com/"));
    }

    #[test]
    fn configures_the_embedded_player_and_referrer() {
        let html = page("GX8Hg6kWQYI");
        assert!(html.contains("https://www.youtube.com/iframe_api"));
        assert!(html.contains("strict-origin-when-cross-origin"));
        assert!(html.contains("origin: location.origin"));
        assert!(html.contains("videoId: \"GX8Hg6kWQYI\""));
        assert!(!html.contains("autoplay: 1"));
    }
}
