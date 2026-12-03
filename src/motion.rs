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
    decode_file(&temporary_clip(bytes)?)
}

#[cfg(all(feature = "legacy-ui", windows))]
fn decode_file(path: &std::path::Path) -> Option<Clip> {
    with_media_foundation(path, |path| {
        let mut reader = FrameReader::open(path, false)?;
        let mut frames = Vec::new();
        let mut last = None;
        for _ in 0..600 {
            match reader.read()? {
                Sample::End => break,
                Sample::Frame(timestamp, sample) if samples_due(last, timestamp) => {
                    let frame = reader.pixels(&sample)?;
                    let pixels = frame
                        .bgra
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|pixel| egui::Color32::from_rgb(pixel[2], pixel[1], pixel[0]));
                    let size = [frame.width as usize, frame.height as usize];
                    frames.push(Arc::new(ColorImage {
                        size,
                        pixels: pixels.collect(),
                    }));
                    last = Some(timestamp);
                    if frames.len() >= 160 {
                        break;
                    }
                }
                _ => {}
            }
        }
        (frames.len() > 1).then_some(Clip { frames })
    })
}

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
use windows::{Win32::Media::MediaFoundation as mf, core::PCWSTR};

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
fn temporary_clip(bytes: &[u8]) -> Option<tempfile::TempPath> {
    use std::io::Write;
    let mut file = tempfile::Builder::new().suffix(".mp4").tempfile().ok()?;
    file.write_all(bytes).ok()?;
    file.flush().ok()?;
    Some(file.into_temp_path())
}

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
fn with_media_foundation<T>(
    path: &std::path::Path,
    read: impl FnOnce(PCWSTR) -> Option<T>,
) -> Option<T> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // All Source Readers and samples are released on the COM thread before shutdown.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let result = if mf::MFStartup(mf::MF_VERSION, mf::MFSTARTUP_NOSOCKET).is_ok() {
            let result = read(PCWSTR(path.as_ptr()));
            let _ = mf::MFShutdown();
            result
        } else {
            None
        };
        CoUninitialize();
        result
    }
}

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
const MIN_SAMPLE_INTERVAL: i64 = 650_000; // Media Foundation uses 100 ns units.

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
fn samples_due(last: Option<i64>, timestamp: i64) -> bool {
    last.is_none_or(|last| timestamp.saturating_sub(last) >= MIN_SAMPLE_INTERVAL)
}

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
struct FrameReader {
    reader: mf::IMFSourceReader,
    video: u32,
    width: usize,
    height: usize,
    stride: i32,
}

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
enum Sample {
    Empty,
    End,
    Frame(i64, mf::IMFSample),
}

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
pub(crate) struct DecodedFrame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bgra: Vec<u8>,
}

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
impl FrameReader {
    fn open(path: PCWSTR, hardware: bool) -> Option<Self> {
        use mf::*;

        // The current thread has initialized COM and Media Foundation.
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 4).ok()?;
            let attributes = attributes?;
            if hardware {
                #[cfg(feature = "blitz-ui")]
                configure_hardware(&attributes)?;
                #[cfg(not(feature = "blitz-ui"))]
                return None;
            } else {
                attributes
                    .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
                    .ok()?;
            }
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
            let format = reader.GetCurrentMediaType(video).ok()?;
            let dimensions = format.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
            let width = (dimensions >> 32) as usize;
            let height = dimensions as u32 as usize;
            if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
                return None;
            }
            let stride = format
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map_or(-(width as i32 * 4), |n| n as i32);
            Some(Self {
                reader,
                video,
                width,
                height,
                stride,
            })
        }
    }

    fn read(&mut self) -> Option<Sample> {
        use mf::*;

        let mut flags = 0;
        let mut timestamp = 0;
        let mut sample = None;
        unsafe {
            self.reader
                .ReadSample(
                    self.video,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut timestamp),
                    Some(&mut sample),
                )
                .ok()?;
        }
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return None;
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Some(Sample::End);
        }
        Some(sample.map_or(Sample::Empty, |sample| Sample::Frame(timestamp, sample)))
    }

    fn pixels(&self, sample: &mf::IMFSample) -> Option<DecodedFrame> {
        sample_pixels(sample, self.width, self.height, self.stride)
    }
}

#[cfg(all(feature = "blitz-ui", windows))]
unsafe fn configure_hardware(attributes: &mf::IMFAttributes) -> Option<()> {
    use mf::*;
    use windows::{
        Win32::Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Multithread,
            },
        },
        core::Interface,
    };

    unsafe {
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .ok()?;
        let device = device?;
        let protection = context?.cast::<ID3D11Multithread>().ok()?;
        let _ = protection.SetMultithreadProtected(true);
        let mut token = 0;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager).ok()?;
        let manager = manager?;
        manager.ResetDevice(&device, token).ok()?;
        attributes
            .SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)
            .ok()?;
        attributes
            .SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)
            .ok()?;
        attributes
            .SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)
            .ok()?;
    }
    Some(())
}

#[cfg(all(feature = "blitz-ui", windows))]
pub(crate) fn stream_frames(
    bytes: &[u8],
    cancelled: impl Fn() -> bool,
    present: impl FnMut(DecodedFrame),
) {
    let Some(file) = temporary_clip(bytes) else {
        return;
    };
    stream_file(&file, cancelled, present);
}

#[cfg(all(feature = "blitz-ui", windows))]
fn stream_file(
    path: &std::path::Path,
    cancelled: impl Fn() -> bool,
    mut present: impl FnMut(DecodedFrame),
) {
    use std::time::{Duration, Instant};

    // Reopen the buffered fMP4 on loop. Its fragments do not always support seeking.
    let _ = with_media_foundation(path, |path| {
        let mut hardware = true;
        while !cancelled() {
            let mut first = None;
            let mut last = None;
            let mut start = Instant::now();
            let result = (|| {
                let mut reader = FrameReader::open(path, hardware)?;
                for _ in 0..1_200 {
                    if cancelled() {
                        return None;
                    }
                    let (timestamp, sample) = match reader.read()? {
                        Sample::End => break,
                        Sample::Empty => continue,
                        Sample::Frame(timestamp, sample) => (timestamp, sample),
                    };
                    if !samples_due(last, timestamp) {
                        continue;
                    }
                    let first = *first.get_or_insert_with(|| {
                        start = Instant::now();
                        timestamp
                    });
                    let ticks = timestamp.saturating_sub(first).clamp(0, 60 * 10_000_000);
                    let wait = Duration::from_nanos(ticks as u64 * 100);
                    while let Some(remaining) = wait.checked_sub(start.elapsed()) {
                        if cancelled() {
                            return None;
                        }
                        std::thread::sleep(remaining.min(Duration::from_millis(32)));
                    }

                    // Skip stale frames if the decoder or thread fell behind its media clock.
                    if last.is_none() || start.elapsed() <= wait + Duration::from_millis(100) {
                        present(reader.pixels(&sample)?);
                    }
                    last = Some(timestamp);
                }
                last
            })();
            if cancelled() {
                break;
            }
            match (result, hardware) {
                (Some(_), _) => std::thread::sleep(Duration::from_millis(32)),
                (None, true) => hardware = false,
                (None, false) => break,
            }
        }
        Some(())
    });
}

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
fn sample_pixels(
    sample: &mf::IMFSample,
    width: usize,
    height: usize,
    stride: i32,
) -> Option<DecodedFrame> {
    use mf::*;
    use windows::core::Interface;

    // Lock sizes are supplied by Media Foundation, and checked row by row below.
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
                    .and_then(|first| bgra_frame(bytes, width, height, first, pitch))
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
            bgra_frame(bytes, width, height, first, stride)
        } else {
            None
        };
        let _ = buffer.Unlock();
        image
    }
}

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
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

#[cfg(all(windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
fn bgra_frame(
    bytes: &[u8],
    width: usize,
    height: usize,
    first: usize,
    stride: i32,
) -> Option<DecodedFrame> {
    let stride = stride as isize;
    let row_bytes = width * 4;
    if stride.unsigned_abs() < row_bytes {
        return None;
    }
    let mut bgra = Vec::with_capacity(row_bytes * height);
    for y in 0..height {
        let start = first.checked_add_signed(y as isize * stride)?;
        bgra.extend_from_slice(bytes.get(start..start.checked_add(row_bytes)?)?);
    }
    Some(DecodedFrame {
        width: width as u32,
        height: height as u32,
        bgra,
    })
}

#[cfg(all(test, windows, any(feature = "legacy-ui", feature = "blitz-ui")))]
mod tests {
    #[test]
    fn padded_rows_follow_the_reported_scanline_and_pitch() {
        assert_eq!(super::linear_stride(310, 414, 1240, 532480), 1280);
        assert_eq!(super::linear_stride(360, 360, -1440, 541696), -1472);
        assert_eq!(super::linear_stride(310, 414, 1240, 1240 * 414), 1240);
        let bgra = [3, 2, 1, 255, 0, 0, 0, 0, 6, 5, 4, 255, 0, 0, 0, 0];
        let frame = super::bgra_frame(&bgra, 1, 2, 8, -8).unwrap();
        assert_eq!((frame.width, frame.height), (1, 2));
        assert_eq!(frame.bgra, [6, 5, 4, 255, 3, 2, 1, 255]);
        assert!(super::bgra_frame(&bgra, 1, 3, 8, -8).is_none());
    }

    #[cfg(feature = "legacy-ui")]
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
