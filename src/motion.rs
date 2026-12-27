use crate::catalog::limited_body;
use reqwest::{Client, Url};

// The motion artwork player that downloads these is Windows-only (desktop::artwork).
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_PLAYLIST: usize = 128 * 1024;
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const MAX_VIDEO: usize = 12 * 1024 * 1024;
/// The full-size loop of a cover shown large.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const MAX_LARGE_VIDEO: usize = 72 * 1024 * 1024;

/// How big a loop is wanted: a small one on a card, the sharpest one over the whole window.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Detail {
    Card,
    Large,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Detail {
    pub(crate) fn max_bytes(self) -> usize {
        match self {
            Self::Card => MAX_VIDEO,
            Self::Large => MAX_LARGE_VIDEO,
        }
    }

    /// The longest side of a frame that is decoded.
    fn max_side(self) -> u32 {
        match self {
            Self::Card => 512,
            Self::Large => 1440,
        }
    }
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

#[cfg_attr(not(windows), allow(dead_code))]
async fn read_playlist(client: &Client, url: Url) -> Option<String> {
    let response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    String::from_utf8(limited_body(response, MAX_PLAYLIST).await.ok()?).ok()
}

/// The H.264 variant of a master playlist to play: on a card the smallest sharp enough one,
/// large the biggest, at its best bit rate. HEVC, which Apple uses above that, needs a
/// decoder Windows does not ship.
#[cfg_attr(not(windows), allow(dead_code))]
fn variant(master: &Url, text: &str, detail: Detail) -> Option<Url> {
    let lines: Vec<_> = text.lines().collect();
    let fitting = lines.windows(2).filter_map(|pair| {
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
        let bandwidth = tags
            .split(',')
            .find_map(|part| part.strip_prefix("BANDWIDTH="))
            .and_then(|value| value.parse::<u64>().ok());
        let url = master.join(pair[1]).ok()?;
        (width >= 240
            && height >= 240
            && width <= detail.max_side()
            && height <= detail.max_side()
            && is_media_url(&url)
            && url.path().ends_with(".m3u8"))
        .then_some((u64::from(width) * u64::from(height), bandwidth, url))
    });
    match detail {
        Detail::Card => fitting.min_by_key(|(area, bandwidth, _)| (*area, bandwidth.unwrap_or(u64::MAX))),
        Detail::Large => fitting.max_by_key(|(area, bandwidth, _)| (*area, bandwidth.unwrap_or(0))),
    }
    .map(|(_, _, url)| url)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) async fn download(client: &Client, raw: &str, detail: Detail) -> Option<Vec<u8>> {
    let master = manifest_url(raw)?;
    let text = read_playlist(client, master.clone()).await?;
    let variant = variant(&master, &text, detail)?;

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
    let mut request = client.get(file);
    if detail == Detail::Large {
        // Tens of megabytes: longer than the client allows an ordinary request.
        request = request.timeout(std::time::Duration::from_secs(120));
    }
    let response = request
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    limited_body(response, detail.max_bytes()).await.ok()
}

#[cfg(windows)]
use windows::{Win32::Media::MediaFoundation as mf, core::PCWSTR};

#[cfg(windows)]
pub(crate) fn temporary_clip(bytes: &[u8]) -> Option<tempfile::TempPath> {
    use std::io::Write;
    let mut file = tempfile::Builder::new().suffix(".mp4").tempfile().ok()?;
    file.write_all(bytes).ok()?;
    file.flush().ok()?;
    Some(file.into_temp_path())
}

#[cfg(windows)]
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

#[cfg(windows)]
// Keep native 24–30 fps clips smooth. The small tolerance covers rounded 30 fps timestamps.
const MIN_SAMPLE_INTERVAL: i64 = 320_000; // Media Foundation uses 100 ns units.

#[cfg(windows)]
fn samples_due(last: Option<i64>, timestamp: i64) -> bool {
    last.is_none_or(|last| timestamp.saturating_sub(last) >= MIN_SAMPLE_INTERVAL)
}

#[cfg(windows)]
struct FrameReader {
    reader: mf::IMFSourceReader,
    video: u32,
    width: usize,
    height: usize,
    stride: i32,
    visible: Visible,
}

/// The part of a decoded frame that is the picture. A decoder pads a frame to whole 16-pixel
/// blocks and says which part to show in the display aperture: copying the padded rows too
/// drew a band of repeated or stale picture along one edge of the cover.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Visible {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

#[cfg(any(windows, test))]
impl Visible {
    fn whole(width: usize, height: usize) -> Self {
        Self { x: 0, y: 0, width, height }
    }

    /// The aperture `(x, y, width, height)` inside a `width` x `height` frame, if it is one.
    fn within(aperture: (i64, i64, i64, i64), width: usize, height: usize) -> Option<Self> {
        let (x, y, w, h) = aperture;
        let fits = |offset: i64, size: i64, room: usize| offset >= 0 && size > 0 && offset + size <= room as i64;
        (fits(x, w, width) && fits(y, h, height)).then_some(Self {
            x: x as usize,
            y: y as usize,
            width: w as usize,
            height: h as usize,
        })
    }
}

#[cfg(windows)]
enum Sample {
    Empty,
    End,
    Frame(i64, mf::IMFSample),
}

#[cfg(any(windows, test))]
pub(crate) struct DecodedFrame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bgra: Vec<u8>,
}

#[cfg(windows)]
impl FrameReader {
    fn open(path: PCWSTR, hardware: bool, max_side: u32) -> Option<Self> {
        use mf::*;

        // The current thread has initialized COM and Media Foundation.
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 4).ok()?;
            let attributes = attributes?;
            if hardware {
                configure_hardware(&attributes)?;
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
            // A decoder pads a frame to whole 16-pixel blocks.
            let room = max_side.next_multiple_of(16) as usize;
            if !(1..=room).contains(&width) || !(1..=room).contains(&height) {
                return None;
            }
            let stride = format
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map_or(-(width as i32 * 4), |n| n as i32);
            let aperture = |key: &windows::core::GUID| {
                let mut area = [0_u8; std::mem::size_of::<MFVideoArea>()];
                format.GetBlob(key, &mut area, None).ok()?;
                let area: MFVideoArea = std::ptr::read_unaligned(area.as_ptr().cast());
                Visible::within(
                    (
                        i64::from(area.OffsetX.value),
                        i64::from(area.OffsetY.value),
                        i64::from(area.Area.cx),
                        i64::from(area.Area.cy),
                    ),
                    width,
                    height,
                )
            };
            let visible = aperture(&MF_MT_MINIMUM_DISPLAY_APERTURE)
                .or_else(|| aperture(&MF_MT_GEOMETRIC_APERTURE))
                .unwrap_or(Visible::whole(width, height));
            Some(Self {
                reader,
                video,
                width,
                height,
                stride,
                visible,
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
        sample_pixels(sample, self.width, self.height, self.stride, self.visible)
    }
}

#[cfg(windows)]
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

#[cfg(windows)]
pub(crate) fn stream_file(
    path: &std::path::Path,
    detail: Detail,
    cancelled: impl Fn() -> bool,
    mut present: impl FnMut(DecodedFrame),
) {
    use std::time::{Duration, Instant};

    // Reopen the buffered fMP4 on loop. Its fragments do not always support seeking.
    let _ = with_media_foundation(path, |path| {
        // Cards play tiny AVC clips: avoid creating a D3D device per card and per loop. A
        // large one is worth the graphics card. Either falls back to the other.
        let mut hardware = detail == Detail::Large;
        let mut switched = false;
        while !cancelled() {
            let mut first = None;
            let mut last = None;
            let mut start = Instant::now();
            let result = (|| {
                let mut reader = FrameReader::open(path, hardware, detail.max_side())?;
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
            match result {
                Some(_) => std::thread::sleep(Duration::from_millis(32)),
                None if !switched => {
                    switched = true;
                    hardware = !hardware;
                }
                None => break,
            }
        }
        Some(())
    });
}

#[cfg(windows)]
fn sample_pixels(
    sample: &mf::IMFSample,
    width: usize,
    height: usize,
    stride: i32,
    visible: Visible,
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
                    .and_then(|first| bgra_frame(bytes, visible, first, pitch))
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
            bgra_frame(bytes, visible, first_row(bytes.len(), pitch, height, stride), stride)
        } else {
            None
        };
        let _ = buffer.Unlock();
        image
    }
}

#[cfg(windows)]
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

/// Where the top row of a linear buffer starts. Bottom-up (a negative stride), the top row is
/// the buffer's last: when the decoder padded the frame with rows of its own, the frame's
/// height counted from the start landed on them instead.
#[cfg(any(windows, test))]
fn first_row(length: usize, pitch: usize, height: usize, stride: i32) -> usize {
    if stride >= 0 || pitch == 0 {
        return 0;
    }
    let rows = if length.is_multiple_of(pitch) { (length / pitch).max(height) } else { height };
    pitch * (rows.max(1) - 1)
}

/// The visible part of a frame whose top row starts at `first`, `stride` bytes per row on.
#[cfg(any(windows, test))]
fn bgra_frame(bytes: &[u8], visible: Visible, first: usize, stride: i32) -> Option<DecodedFrame> {
    let stride = stride as isize;
    let row_bytes = visible.width * 4;
    if stride.unsigned_abs() < (visible.x + visible.width) * 4 {
        return None;
    }
    let mut bgra = Vec::with_capacity(row_bytes * visible.height);
    for y in visible.y..visible.y + visible.height {
        let start = first.checked_add_signed(y as isize * stride)?.checked_add(visible.x * 4)?;
        bgra.extend_from_slice(bytes.get(start..start.checked_add(row_bytes)?)?);
    }
    Some(DecodedFrame {
        width: visible.width as u32,
        height: visible.height as u32,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::{Detail, Visible, bgra_frame, first_row, manifest_url, variant};

    #[test]
    fn a_card_takes_the_smallest_loop_and_a_large_cover_the_sharpest() {
        let master = manifest_url("https://mvod.itunes.apple.com/a/master.m3u8").unwrap();
        let stream = |size: &str, rate: u32, codec: &str, name: &str| {
            format!("#EXT-X-STREAM-INF:BANDWIDTH={rate},CODECS=\"{codec}\",RESOLUTION={size}\n{name}.m3u8\n")
        };
        let text = [
            stream("360x360", 900, "avc1.64001e", "small-fine"),
            stream("360x360", 500, "avc1.64001e", "small"),
            stream("1080x1080", 6000, "avc1.640028", "large"),
            stream("1080x1080", 9000, "avc1.640028", "large-fine"),
            stream("2160x2160", 20000, "hvc1.2.4", "hevc"),
        ]
        .concat();
        let picked = |detail| variant(&master, &text, detail).unwrap().path().to_owned();
        assert_eq!(picked(Detail::Card), "/a/small.m3u8");
        assert_eq!(picked(Detail::Large), "/a/large-fine.m3u8");
        let full = stream("1440x1440", 12000, "avc1.640032", "full");
        let bad = stream("4294967295x4294967295", 50000, "avc1.640032", "overflow")
            + &stream("1441x1440", 15000, "avc1.640032", "oversize");
        assert!(variant(&master, &bad, Detail::Large).is_none());
        assert!(variant(&master, &full, Detail::Card).is_none());
        assert_eq!(variant(&master, &(text + &bad + &full), Detail::Large).unwrap().path(), "/a/full.m3u8");
    }

    #[cfg(windows)]
    #[test]
    fn padded_rows_follow_the_reported_scanline_and_pitch() {
        assert_eq!(super::linear_stride(310, 414, 1240, 532480), 1280);
        assert_eq!(super::linear_stride(360, 360, -1440, 541696), -1472);
        assert_eq!(super::linear_stride(310, 414, 1240, 1240 * 414), 1240);
    }

    #[test]
    fn a_bottom_up_frame_reads_from_its_last_row() {
        let bgra = [3, 2, 1, 255, 0, 0, 0, 0, 6, 5, 4, 255, 0, 0, 0, 0];
        let frame = bgra_frame(&bgra, Visible::whole(1, 2), first_row(bgra.len(), 8, 2, -8), -8).unwrap();
        assert_eq!((frame.width, frame.height), (1, 2));
        assert_eq!(frame.bgra, [6, 5, 4, 255, 3, 2, 1, 255]);
        assert!(bgra_frame(&bgra, Visible::whole(1, 3), 8, -8).is_none());
    }

    /// A 2-row picture the decoder padded to 4 rows, stored bottom-up: rows of the buffer
    /// are, from its start, two padding rows, then the bottom row (b), then the top (t).
    /// Only the picture's rows come out, top first, and no padding.
    #[test]
    fn padding_rows_never_reach_the_picture() {
        let (p, b, t) = ([9_u8, 9, 9, 9], [2_u8, 2, 2, 2], [1_u8, 1, 1, 1]);
        let bytes: Vec<u8> = [p, p, b, t].concat();
        let visible = Visible::within((0, 0, 1, 2), 1, 4).unwrap();
        let frame = bgra_frame(&bytes, visible, first_row(bytes.len(), 4, 4, -4), -4).unwrap();
        assert_eq!(frame.bgra, [t, b].concat());
        // The frame size counted the picture only, the buffer held the padding too.
        let frame = bgra_frame(&bytes, Visible::whole(1, 2), first_row(bytes.len(), 4, 2, -4), -4).unwrap();
        assert_eq!(frame.bgra, [t, b].concat());
        // Top-down, the padding follows the picture.
        let bytes: Vec<u8> = [t, b, p, p].concat();
        let frame = bgra_frame(&bytes, visible, first_row(bytes.len(), 4, 4, 4), 4).unwrap();
        assert_eq!(frame.bgra, [t, b].concat());
    }

    #[test]
    fn an_aperture_outside_the_frame_is_ignored() {
        assert_eq!(Visible::within((0, 0, 500, 500), 512, 512), Some(Visible { x: 0, y: 0, width: 500, height: 500 }));
        assert_eq!(Visible::within((0, 0, 600, 500), 512, 512), None);
        assert_eq!(Visible::within((-1, 0, 10, 10), 512, 512), None);
    }
}
