use crate::catalog::{artwork_url, http_client, limited_body};
use eframe::egui::ColorImage;
use std::io::Cursor;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub template: String,
    pub pixels: u32,
}

pub struct Art {
    pub image: ColorImage,
    pub accent: Option<[u8; 3]>,
}

pub async fn fetch(client: &reqwest::Client, key: &Key) -> Option<Art> {
    let url = artwork_url(&key.template, key.pixels)?;
    let response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let bytes = limited_body(response, 5 * 1024 * 1024).await.ok()?;
    let pixels = key.pixels;
    tokio::task::spawn_blocking(move || decode(bytes, pixels))
        .await
        .ok()?
}

fn decode(bytes: Vec<u8>, pixels: u32) -> Option<Art> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(pixels, pixels).into_rgba8();
    let mut sum = [0_u32; 3];
    let mut weight = 0;
    for pixel in image.pixels().step_by(17) {
        let [r, g, b, a] = pixel.0.map(u32::from);
        let maximum = r.max(g).max(b);
        let saturation = maximum - r.min(g).min(b);
        if a > 128 && saturation > 24 && maximum > 38 {
            for (total, value) in sum.iter_mut().zip([r, g, b]) {
                *total += value * saturation;
            }
            weight += saturation;
        }
    }
    let accent = (weight > 0).then(|| sum.map(|value| (value / weight) as u8));
    Some(Art {
        image: ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ),
        accent,
    })
}

pub async fn worker(mut requests: tokio::sync::mpsc::Receiver<Key>, events: crate::engine::Events) {
    let client = http_client().ok();
    let mut pending = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = pending.join_next(), if !pending.is_empty() => {},
            request = requests.recv(), if pending.len() < 6 => {
                let Some(key) = request else { break };
                let client = client.clone();
                let events = events.clone();
                pending.spawn(async move {
                    let art = match &client {
                        Some(client) => fetch(client, &key).await,
                        None => None,
                    };
                    events.send(crate::engine::Event::Artwork(key, art));
                });
            }
        }
    }
}
