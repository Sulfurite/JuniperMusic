use crate::catalog::limited_body;
#[cfg(feature = "legacy-ui")]
use crate::engine::{Event, Events};
#[cfg(feature = "legacy-ui")]
use egui::ColorImage;
use reqwest::{Client, Url};
#[cfg(feature = "legacy-ui")]
use std::{collections::VecDeque, sync::Arc};
#[cfg(feature = "legacy-ui")]
use tokio::sync::mpsc;

#[cfg(feature = "legacy-ui")]
pub const FRAME_MS: u64 = 67;
const MAX_PLAYLIST: usize = 128 * 1024;
const MAX_VIDEO: usize = 3 * 1024 * 1024;

#[cfg(feature = "legacy-ui")]
pub struct Clip {
    pub frames: Vec<Arc<ColorImage>>,
}

pub fn manifest_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (is_media_url(&url) && url.path().ends_with(".m3u8")).then_some(url)
}

fn is_media_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("mvod.itunes.apple.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

#[cfg(feature = "legacy-ui")]
pub async fn worker(mut requests: mpsc::Receiver<String>, events: Events) {
    let Ok(client) = crate::catalog::http_client() else {
        return;
    };
    let mut recent = VecDeque::<(String, Arc<Vec<u8>>)>::new();
    while let Some(mut url) = requests.recv().await {
        while let Ok(newest) = requests.try_recv() {
            url = newest;
        }
        let video = match recent.iter().find(|(key, _)| key == &url) {
            Some((_, video)) => Some(video.clone()),
            None => match download(&client, &url).await {
                Some(video) => {
                    let video = Arc::new(video);
                    if recent.len() >= 3 {
                        recent.pop_front();
                    }
                    recent.push_back((url.clone(), video.clone()));
                    Some(video)
                }
                None => None,
            },
        };
        let clip = if let Some(video) = video {
            tokio::task::spawn_blocking(move || decode(&video))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        events.send(Event::Motion(url, clip));
    }
}

async fn read_playlist(client: &Client, url: Url) -> Option<String> {
    let response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    String::from_utf8(limited_body(response, MAX_PLAYLIST).await.ok()?).ok()
}

pub(crate) async fn download(client: &Client, raw: &str) -> Option<Vec<u8>> {
    let master = manifest_url(raw)?;
    let text = read_playlist(client, master.clone()).await?;
    let lines: Vec<_> = text.lines().collect();
    let variant = lines
        .windows(2)
        .filter_map(|pair| {
            let tags = pair[0].strip_prefix("#EXT-X-STREAM-INF:")?;
            if !tags.contains("avc1.") {
                return None;
            }
            let res = tags
                .split(',')
                .find_map(|part| part.strip_prefix("RESOLUTION="))?;
            let (width, height) = res.split_once('x')?;
            let width = width.parse::<u32>().ok()?;
            let height = height.parse::<u32>().ok()?;
            let url = master.join(pair[1]).ok()?;
            (width >= 240
                && height >= 240
                && width <= 512
                && height <= 512
                && is_media_url(&url)
                && url.path().ends_with(".m3u8"))
            .then_some((width * height, url))
        })
        .min_by_key(|(area, _)| *area)?
        .1;

    // Apple motion playlists index a single fragmented MP4 via byte ranges.
    let text = read_playlist(client, variant.clone()).await?;
    if !text.lines().any(|line| line == "#EXT-X-ENDLIST")
        || text.lines().any(|line| line.starts_with("#EXT-X-KEY:"))
    {
        return None;
    }
    let init = text
        .lines()
        .find_map(|line| line.strip_prefix("#EXT-X-MAP:"))?
        .split_once("URI=\"")?
        .1
        .split('"')
        .next()?;
    let file = variant.join(init).ok()?;
    if !is_media_url(&file)
        || !file.path().ends_with(".mp4")
        || text
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .any(|line| variant.join(line).ok().as_ref() != Some(&file))
    {
        return None;
    }
    let response = client
        .get(file)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    limited_body(response, MAX_VIDEO).await.ok()
}

#[cfg(all(feature = "legacy-ui", not(windows)))]
fn decode(_: &[u8]) -> Option<Clip> {
    None
}

#[cfg(all(feature = "legacy-ui", windows))]
fn decode(bytes: &[u8]) -> Option<Clip> {
    use std::io::Write;
    let mut file = tempfile::Builder::new().suffix(".mp4").tempfile().ok()?;
    file.write_all(bytes).ok()?;
    file.flush().ok()?;
    let file = file.into_temp_path();
    decode_file(&file)
}

#[cfg(all(feature = "legacy-ui", windows))]
fn decode_file(path: &std::path::Path) -> Option<Clip> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{Media::MediaFoundation as mf, System::Com::*},
        core::PCWSTR,
    };
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // The Source Reader and samples are created and released on this COM thread.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let result = if mf::MFStartup(mf::MF_VERSION, mf::MFSTARTUP_NOSOCKET).is_ok() {
            let result = read_frames(PCWSTR(path.as_ptr()));
            let _ = mf::MFShutdown();
            result
        } else {
            None
        };
        CoUninitialize();
        result
    }
}

#[cfg(all(feature = "legacy-ui", windows))]
fn read_frames(path: windows::core::PCWSTR) -> Option<Clip> {
    use windows::Win32::Media::MediaFoundation::*;

    // COM calls use a valid Source Reader on the current thread.
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1).ok()?;
        let attributes = attributes?;
        attributes
            .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
            .ok()?;
        let reader = MFCreateSourceReaderFromURL(path, &attributes).ok()?;
        let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        reader
            .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
            .ok()?;
        reader.SetStreamSelection(video, true).ok()?;
        let rgb = MFCreateMediaType().ok()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ok()?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).ok()?;
        reader.SetCurrentMediaType(video, None, &rgb).ok()?;
        let current = reader.GetCurrentMediaType(video).ok()?;
        let dimensions = current.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
        let width = (dimensions >> 32) as usize;
        let height = dimensions as u32 as usize;
        if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
            return None;
        }
        let stride = current
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map_or(-(width as i32 * 4), |n| n as i32);
        let mut frames = Vec::new();
        let mut last = None;
        for _ in 0..600 {
            let mut flags = 0;
            let mut timestamp = 0;
            let mut sample = None;
            reader
                .ReadSample(
                    video,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut timestamp),
                    Some(&mut sample),
                )
                .ok()?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || frames.len() >= 160 {
                break;
            }
            if let Some(sample) = sample
                && last.is_none_or(|last| timestamp - last >= 650_000)
            {
                let image = sample_image(&sample, width, height, stride)?;
                frames.push(Arc::new(image));
                last = Some(timestamp);
            }
        }
        (frames.len() > 1).then_some(Clip { frames })
    }
}

#[cfg(all(feature = "legacy-ui", windows))]
fn sample_image(
    sample: &windows::Win32::Media::MediaFoundation::IMFSample,
    width: usize,
    height: usize,
    stride: i32,
) -> Option<ColorImage> {
    use windows::{Win32::Media::MediaFoundation::*, core::Interface};

    // The decoder can align each row independently of the active media type.
    unsafe {
        let buffer = sample.GetBufferByIndex(0).ok()?;
        if let Ok(surface) = buffer.cast::<IMF2DBuffer2>() {
            let mut scanline = std::ptr::null_mut();
            let mut base = std::ptr::null_mut();
            let mut pitch = 0;
            let mut length = 0;
            surface
                .Lock2DSize(
                    MF2DBuffer_LockFlags_Read,
                    &mut scanline,
                    &mut pitch,
                    &mut base,
                    &mut length,
                )
                .ok()?;
            let image = if !base.is_null() && !scanline.is_null() {
                let bytes = std::slice::from_raw_parts(base, length as usize);
                (scanline as usize)
                    .checked_sub(base as usize)
                    .and_then(|first| bgra_image(bytes, width, height, first, pitch))
            } else {
                None
            };
            let _ = surface.Unlock2D();
            return image;
        }

        let buffer = sample.ConvertToContiguousBuffer().ok()?;
        let mut base = std::ptr::null_mut();
        let mut length = 0;
        buffer.Lock(&mut base, None, Some(&mut length)).ok()?;
        let image = if !base.is_null() {
            let bytes = std::slice::from_raw_parts(base, length as usize);
            let stride = linear_stride(width, height, stride, bytes.len());
            let pitch = stride.unsigned_abs() as usize;
            let first = if stride < 0 { pitch * (height - 1) } else { 0 };
            bgra_image(bytes, width, height, first, stride)
        } else {
            None
        };
        let _ = buffer.Unlock();
        image
    }
}

#[cfg(all(feature = "legacy-ui", windows))]
fn linear_stride(width: usize, height: usize, reported: i32, length: usize) -> i32 {
    // The software AVC decoder may return padded macroblocks in a linear buffer.
    let padded_pitch = width.next_multiple_of(16) * 4;
    let padded_size = padded_pitch * height.next_multiple_of(16);
    if length == padded_size && (reported.unsigned_abs() as usize) < padded_pitch {
        reported.signum() * padded_pitch as i32
    } else {
        reported
    }
}

#[cfg(all(feature = "legacy-ui", windows))]
fn bgra_image(
    bytes: &[u8],
    width: usize,
    height: usize,
    first: usize,
    stride: i32,
) -> Option<ColorImage> {
    use egui::Color32;

    let stride = stride as isize;
    let row_bytes = width * 4;
    if stride.unsigned_abs() < row_bytes {
        return None;
    }
    let mut image = ColorImage::new([width, height], Color32::BLACK);
    for (y, target) in image.pixels.chunks_exact_mut(width).enumerate() {
        let start = first.checked_add_signed(y as isize * stride)?;
        let pixels = bytes.get(start..start.checked_add(row_bytes)?)?;
        for (target, bgra) in target.iter_mut().zip(pixels.as_chunks::<4>().0) {
            *target = Color32::from_rgb(bgra[2], bgra[1], bgra[0]);
        }
    }
    Some(image)
}

#[cfg(all(feature = "legacy-ui", test, windows))]
mod tests {
    #[test]
    fn padded_rows_follow_the_reported_scanline_and_pitch() {
        assert_eq!(super::linear_stride(310, 414, 1240, 532480), 1280);
        assert_eq!(super::linear_stride(360, 360, -1440, 541696), -1472);
        assert_eq!(super::linear_stride(310, 414, 1240, 1240 * 414), 1240);
        let bgra = [3, 2, 1, 255, 0, 0, 0, 0, 6, 5, 4, 255, 0, 0, 0, 0];
        let image = super::bgra_image(&bgra, 1, 2, 8, -8).unwrap();
        let pixels = image
            .pixels
            .iter()
            .map(|pixel| [pixel.r(), pixel.g(), pixel.b()])
            .collect::<Vec<_>>();
        assert_eq!(pixels, [[4, 5, 6], [1, 2, 3]]);
    }

    #[test]
    #[ignore = "requires an Apple motion MP4 and Windows Media Foundation"]
    fn apple_motion_mp4_decodes_distinct_frames() {
        let file = std::env::var_os("JUNIPER_MOTION_TEST_FILE").expect("Apple motion MP4");
        let clip = super::decode_file(std::path::Path::new(&file)).expect("decode AVC motion");
        assert!(clip.frames.len() >= 60);
        assert!(
            clip.frames
                .windows(2)
                .any(|pair| pair[0].pixels != pair[1].pixels)
        );
    }
}
