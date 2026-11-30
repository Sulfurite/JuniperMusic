use crate::catalog::{artwork_url, http_client, limited_body};
use eframe::egui::ColorImage;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime},
};
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
static DISK: Mutex<()> = Mutex::new(());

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
    let path = crate::model::app_data()
        .join("artwork")
        .join(format!("{:x}.img", Sha256::digest(url.as_str().as_bytes())));
    let pixels = key.pixels;
    let cached_path = path.clone();
    if let Some(art) = tokio::task::spawn_blocking(move || {
        let file = fs::File::open(&cached_path).ok()?;
        let mut bytes = Vec::new();
        (&file)
            .take((MAX_IMAGE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return None;
        }
        let art = decode(&bytes, pixels)?;
        if file
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|time| {
                time.elapsed()
                    .is_ok_and(|age| age > Duration::from_secs(3600))
            })
            && let Ok(handle) = fs::OpenOptions::new().write(true).open(&cached_path)
        {
            let _ = handle.set_times(fs::FileTimes::new().set_modified(SystemTime::now()));
        }
        Some(art)
    })
    .await
    .ok()?
    {
        return Some(art);
    }
    let response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let bytes = limited_body(response, MAX_IMAGE_BYTES).await.ok()?;
    tokio::task::spawn_blocking(move || {
        let art = decode(&bytes, pixels)?;
        let _ = write_image(&path, &bytes);
        Some(art)
    })
    .await
    .ok()?
}

fn write_image(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let _disk = DISK.lock().unwrap();
    let directory = path.parent().ok_or(std::io::ErrorKind::NotFound)?;
    fs::create_dir_all(directory)?;
    let mut tmp = tempfile::NamedTempFile::new_in(directory)?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;

    let mut files = fs::read_dir(directory)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_stem()?.to_str()?;
            if path.extension()?.to_str()? != "img"
                || name.len() != 64
                || !name.bytes().all(|c| c.is_ascii_hexdigit())
            {
                return None;
            }
            let meta = entry.metadata().ok()?;
            (meta.is_file()).then(|| {
                (
                    path,
                    meta.len(),
                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                )
            })
        })
        .collect::<Vec<(PathBuf, u64, SystemTime)>>();
    let mut size = files.iter().map(|(_, size, _)| size).sum::<u64>();
    if files.len() > 512 || size > 96 * 1024 * 1024 {
        files.sort_unstable_by_key(|(_, _, time)| *time);
        let mut count = files.len();
        for (file, bytes, _) in files {
            if count <= 512 && size <= 96 * 1024 * 1024 {
                break;
            }
            if fs::remove_file(file).is_ok() {
                count -= 1;
                size -= bytes;
            }
        }
    }
    Ok(())
}

fn decode(bytes: &[u8], pixels: u32) -> Option<Art> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1536);
    limits.max_image_height = Some(1536);
    limits.max_alloc = Some(30 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(pixels, pixels).into_rgba8();
    let mut sum = [0_u64; 3];
    let mut weight = 0;
    for pixel in image.pixels().step_by(17) {
        let [r, g, b, a] = pixel.0.map(u64::from);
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
