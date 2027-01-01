use crate::catalog::{artwork_identity, artwork_url, limited_body, private_artwork};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_UPLOADED_COVER_BYTES: usize = 24 * 1024 * 1024;
const MAX_FILES: usize = 512;
const MAX_DISK_BYTES: u64 = 96 * 1024 * 1024;
static DISK: Mutex<Option<ArtworkIndex>> = Mutex::new(None);
#[cfg(windows)]
static VIDEO_DISK: Mutex<Option<ArtworkIndex>> = Mutex::new(None);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub template: String,
    pub pixels: u32,
    pub blur: bool,
}

/// Only Juniper writes these files. Scan once on the first write, then account for
/// replacements and evictions under the same lock as the atomic rename.
struct ArtworkIndex {
    directory: PathBuf,
    files: std::collections::VecDeque<(PathBuf, u64)>,
    size: u64,
}

impl ArtworkIndex {
    fn open(directory: &Path, extension: &str) -> std::io::Result<Self> {
        let mut files = Vec::new();
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let Some(name) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            if path.extension().is_none_or(|ext| ext != extension)
                || name.len() != 64 || !name.bytes().all(|c| c.is_ascii_hexdigit()) {
                continue;
            }
            let meta = entry.metadata()?;
            if meta.is_file() {
                files.push((path, meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
            }
        }
        files.sort_unstable_by_key(|(_, _, time)| *time);
        Ok(Self {
            directory: directory.to_owned(),
            size: files.iter().map(|(_, size, _)| size).sum(),
            files: files.into_iter().map(|(path, size, _)| (path, size)).collect(),
        })
    }

    fn record(&mut self, path: &Path, size: u64) {
        if let Some(i) = self.files.iter().position(|(file, _)| file == path)
            && let Some((_, previous)) = self.files.remove(i)
        {
            self.size -= previous;
        }
        self.size += size;
        self.files.push_back((path.to_owned(), size));
        let mut i = 0;
        while self.files.len() > MAX_FILES || self.size > MAX_DISK_BYTES {
            let Some((file, bytes)) = self.files.get(i) else { break };
            if let Err(error) = fs::remove_file(file)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                i += 1;
                continue;
            }
            self.size -= bytes;
            self.files.remove(i);
        }
    }
}

fn write_image(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_cache(&DISK, "img", path, bytes)
}

#[cfg(windows)]
pub(crate) fn write_clip(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_cache(&VIDEO_DISK, "mp4", path, bytes)
}

fn write_cache(index: &Mutex<Option<ArtworkIndex>>, extension: &str, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let directory = path.parent().ok_or(std::io::ErrorKind::NotFound)?;
    fs::create_dir_all(directory)?;
    let mut tmp = tempfile::NamedTempFile::new_in(directory)?;
    tmp.write_all(bytes)?;
    let mut disk = index.lock().unwrap();
    if disk.as_ref().is_none_or(|cache| cache.directory != directory) {
        *disk = Some(ArtworkIndex::open(directory, extension)?);
    }
    tmp.persist(path)?;
    disk.as_mut().unwrap().record(path, bytes.len() as u64);
    Ok(())
}

/// The artwork's dominant colour, weighted toward saturated pixels.
///
/// Left edge of the text column in the full-screen grid. Hidden covers
/// and the narrow lyrics panel use the whole canvas.
pub(crate) fn words_left(art:crate::model::LyricStageArtwork)->f32{
    use crate::model::LyricStageArtwork::*;
    match art {Left=>1.0/2.08,Poster=>0.45,_=>0.0}
}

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
    // An uploaded song's cover comes in one size and is shrunk here, so each size is its own
    // file; it stays found after the signature of its address has changed.
    let private = private_artwork(&url);
    let mut identity = artwork_identity(&url);
    if private {
        identity = format!("{identity}#{}", key.pixels);
    }
    let path = crate::model::app_data().join("artwork")
        .join(format!("{:x}.img", Sha256::digest(identity.as_bytes())));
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
    let limit = if private { MAX_UPLOADED_COVER_BYTES } else { MAX_IMAGE_BYTES };
    let bytes = limited_body(response, limit).await.ok()?;
    let pixels = key.pixels;
    tokio::task::spawn_blocking(move || {
        image::guess_format(&bytes).ok()?;
        let bytes = if private { shrink(bytes, pixels)? } else { bytes };
        let _ = write_image(&path, &bytes);
        Some(bytes)
    }).await.ok()?
}

/// The picture within `pixels` a side, as the window expects artwork to arrive.
fn shrink(bytes: Vec<u8>, pixels: u32) -> Option<Vec<u8>> {
    let image = image::load_from_memory(&bytes).ok()?;
    if image.width() <= pixels && image.height() <= pixels {
        return Some(bytes);
    }
    let small = image.resize(pixels, pixels, image::imageops::FilterType::Lanczos3).into_rgba8();
    let mut out = std::io::Cursor::new(Vec::new());
    small.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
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
    fn cover_index_counts_replacements_and_preserves_unrelated_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = |n: usize| dir.path().join(format!("{n:064x}.img"));
        let unrelated = dir.path().join("keep.img");
        std::fs::write(&unrelated, b"keep").unwrap();
        std::fs::write(path(1), b"1").unwrap();
        let mut index = super::ArtworkIndex::open(dir.path(), "img").unwrap();
        assert_eq!(index.size, 1);
        index.record(&path(1), 2);
        assert_eq!((index.files.len(), index.size), (1, 2));
        index.record(&path(2), super::MAX_DISK_BYTES);
        assert!(!path(1).exists());
        assert_eq!(index.size, super::MAX_DISK_BYTES);
        assert_eq!(std::fs::read(unrelated).unwrap(), b"keep");
    }

    #[test]
    #[ignore = "disk benchmark"]
    fn perf_cover_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = |n: usize| dir.path().join(format!("{n:064x}.img"));
        let bytes = [42; 8192];
        for i in 0..450 {
            std::fs::write(path(i), bytes).unwrap();
        }
        let mut times = Vec::new();
        for i in 450..514 {
            let start = std::time::Instant::now();
            super::write_image(&path(i), &bytes).unwrap();
            times.push(start.elapsed());
        }
        times.sort();
        eprintln!("64 cover writes: total {:?}, median {:?}, p95 {:?}", times.iter().sum::<std::time::Duration>(), times[32], times[60]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 512);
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

#[test]
fn words_keep_readable_contrast_on_light_dark_patterned_and_moving_frames(){
    // Same sRGB-domain bound as the final pass of background.wgsl.
    let luminance=|rgb:[f32;3]|{
        let [r,g,b]=rgb.map(|c| if c<=0.04045 {c/12.92}else{((c+0.055)/1.055).powf(2.4)});
        0.2126*r+0.7152*g+0.0722*b
    };
    let white=luminance([245./255.,246./255.,251./255.]);
    let mut previous=0.;
    for i in 0..=255{
        let gray=i as f32/255.;
        for rgb in [[gray;3],[1.,gray,0.],[gray,0.,1.],[0.,gray,0.],[0.06;3]]{
            let [r,g,b]=rgb;
            let l=0.2126*r*r+0.7152*g*g+0.0722*b*b;
            let gain=(0.155/l.max(0.155)).sqrt();
            let bg=luminance(rgb.map(|c|c*gain));
            assert!((white+0.05)/(bg+0.05)>=4.5);
            if l<=0.155{assert_eq!(gain,1.);}
            if rgb==[gray;3]{
                assert!((bg-previous).abs()<0.005);
                previous=bg;
            }
        }
    }
}
