use crate::catalog::{artwork_url, limited_body};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
static DISK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub template: String,
    pub pixels: u32,
    pub blur: bool,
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

/// The artwork's dominant colour, weighted toward saturated pixels.
///
/// Samples a 20×20 thumbnail; each opaque pixel counts `12 + max - min` times, so
/// vivid colours lead and greyscale art still yields its average tone.
pub(crate) fn cover_tone(bytes: &[u8]) -> Option<[u8; 3]> {
    let image = image::load_from_memory(bytes).ok()?.thumbnail_exact(20, 20).into_rgba8();
    let mut sum = [0_u64; 3];
    let mut weight = 0_u64;
    for pixel in image.pixels() {
        let [r, g, b, a] = pixel.0.map(u64::from);
        if a < 128 {
            continue;
        }
        let w = 12 + r.max(g).max(b) - r.min(g).min(b);
        for (total, value) in sum.iter_mut().zip([r, g, b]) {
            *total += value * w;
        }
        weight += w;
    }
    (weight > 0).then(|| sum.map(|value| ((value + weight / 2) / weight) as u8))
}

pub(crate) async fn browser_bytes(client: &reqwest::Client, key: &Key) -> Option<Vec<u8>> {
    let url = artwork_url(&key.template, key.pixels)?;
    let path = crate::model::app_data().join("artwork")
        .join(format!("{:x}.img", Sha256::digest(url.as_str().as_bytes())));
    let cache = path.clone();
    if let Some(bytes) = tokio::task::spawn_blocking(move || {
        let file = fs::File::open(cache).ok()?;
        let mut bytes = Vec::new();
        file.take((MAX_IMAGE_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
        (bytes.len() <= MAX_IMAGE_BYTES && image::guess_format(&bytes).is_ok()).then_some(bytes)
    }).await.ok().flatten() {
        return Some(bytes);
    }
    let response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let bytes = limited_body(response, MAX_IMAGE_BYTES).await.ok()?;
    tokio::task::spawn_blocking(move || {
        image::guess_format(&bytes).ok()?;
        let _ = write_image(&path, &bytes);
        Some(bytes)
    }).await.ok()?
}

#[cfg(test)]
mod tone_tests {
    use super::cover_tone;
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    fn png(pixel: impl Fn(u32) -> [u8; 4]) -> Vec<u8> {
        let image = RgbaImage::from_fn(40, 40, |x, _| Rgba(pixel(x)));
        let mut bytes = Vec::new();
        image.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png).unwrap();
        bytes
    }

    #[test]
    fn saturated_half_outweighs_grey_half() {
        let tone = cover_tone(&png(|x| if x < 20 { [220, 30, 30, 255] } else { [128, 128, 128, 255] })).unwrap();
        assert!(tone[0] > 170 && tone[1] < 70, "{tone:?}");
    }

    #[test]
    fn transparent_art_has_no_tone() {
        assert_eq!(cover_tone(&png(|_| [255, 0, 0, 0])), None);
    }
}
