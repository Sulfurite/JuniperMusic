//! Local audio analysis, tag/cover extraction, AAC transcoding and Apple cloud hashing.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Apple iCloud Music Library upload limits.
pub const MAX_UPLOAD_BYTES: u64 = 200 * 1024 * 1024; // 200 MB
pub const MAX_UPLOAD_DURATION_MS: u64 = 2 * 3600 * 1000; // 2 hours

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioFormatKind {
    Mp3,
    AacM4a,
    AlacM4a,
    Flac,
    Wav,
    Ogg,
    Opus,
}

impl AudioFormatKind {
    /// MP3 and AAC-in-M4A can be uploaded directly without re-encoding.
    pub fn passthrough(self) -> bool {
        matches!(self, Self::Mp3 | Self::AacM4a)
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::AacM4a | Self::AlacM4a => "m4a",
            Self::Flac => "flac",
            Self::Wav => "wav",
            Self::Ogg => "ogg",
            Self::Opus => "opus",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalTrackMeta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: Option<u16>,
    pub track_number: Option<u16>,
    pub track_count: Option<u16>,
    pub disc_number: Option<u16>,
    pub duration_ms: Option<u64>,
    pub sample_rate: Option<u32>,
    pub bitrate_kbps: Option<u32>,
    pub cover: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepareError {
    UnsupportedFormat,
    TooLarge,
    TooLong,
    Io(String),
    TranscodeUnavailable,
    TranscodeFailed(String),
}

impl PrepareError {
    pub fn message(&self) -> &'static str {
        use crate::i18n::t;
        match self {
            Self::UnsupportedFormat => {
                t("Формат файла не поддерживается. Поддерживаются MP3, AAC/M4A, FLAC, ALAC, WAV, OGG и Opus.")
            }
            Self::TooLarge => t("Файл превышает ограничение Apple Music (200 МБ)."),
            Self::TooLong => t("Длительность трека превышает ограничение Apple Music (2 часа)."),
            Self::TranscodeUnavailable => {
                t("Для конвертации FLAC/ALAC/WAV/OGG/Opus в AAC требуется установленный ffmpeg.")
            }
            Self::TranscodeFailed(_) => t("Не удалось сконвертировать аудиофайл в AAC."),
            Self::Io(_) => t("Не удалось прочитать выбранный аудиофайл."),
        }
    }
}

/// Prepared audio file ready for iCloud Music Library upload.
#[derive(Clone, Debug)]
pub struct PreparedUpload {
    pub format: AudioFormatKind,
    pub bytes: Vec<u8>,
    pub meta: LocalTrackMeta,
    pub sha256: [u8; 32],
    pub md5: [u8; 16],
    pub transcoded: bool,
}

/// Detects the audio container/codec from magic bytes and file extension.
pub fn detect_format(bytes: &[u8], path: &Path) -> Option<AudioFormatKind> {
    if bytes.len() >= 4 && &bytes[0..4] == b"fLaC" {
        return Some(AudioFormatKind::Flac);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some(AudioFormatKind::Wav);
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"OggS" {
        if bytes.windows(8).take(128).any(|w| w == b"OpusHead") {
            return Some(AudioFormatKind::Opus);
        }
        return Some(AudioFormatKind::Ogg);
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        // Distinguish ALAC vs AAC inside MP4/M4A by scanning for sample entry FourCCs.
        if bytes.windows(4).any(|w| w == b"alac") {
            return Some(AudioFormatKind::AlacM4a);
        }
        return Some(AudioFormatKind::AacM4a);
    }
    if bytes.len() >= 3 && &bytes[0..3] == b"ID3" {
        return Some(AudioFormatKind::Mp3);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0 {
        return Some(AudioFormatKind::Mp3);
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp3") => Some(AudioFormatKind::Mp3),
        Some("m4a" | "aac") => Some(AudioFormatKind::AacM4a),
        Some("flac") => Some(AudioFormatKind::Flac),
        Some("wav") => Some(AudioFormatKind::Wav),
        Some("ogg") => Some(AudioFormatKind::Ogg),
        Some("opus") => Some(AudioFormatKind::Opus),
        _ => None,
    }
}

/// Extracts metadata tags and embedded cover artwork from MP3 (ID3v2), M4A (`ilst`), or FLAC.
pub fn extract_metadata(bytes: &[u8], format: AudioFormatKind, path: &Path) -> LocalTrackMeta {
    let mut meta = match format {
        AudioFormatKind::Mp3 => parse_id3v2(bytes),
        AudioFormatKind::AacM4a | AudioFormatKind::AlacM4a => parse_mp4_ilst(bytes),
        AudioFormatKind::Flac => parse_flac_metadata(bytes),
        _ => LocalTrackMeta::default(),
    };
    if meta.title.trim().is_empty() {
        meta.title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled")
            .to_owned();
    }
    meta
}

/// Prepares a local audio file for iCloud Music Library upload:
/// - Validates size (`<= 200 MB`) and duration (`<= 2 hours`).
/// - Passes MP3 / AAC-in-M4A through untouched.
/// - Transcodes FLAC / ALAC / WAV / OGG / Opus into 256 kbps AAC `.m4a` preserving tags and cover.
/// - Computes exact Apple cloud hashes (whole-file SHA-256 for MP3, `mdat`-payload SHA-256 for M4A, and MD5).
pub fn prepare_upload_file(path: &Path) -> Result<PreparedUpload, PrepareError> {
    let fs_meta = std::fs::metadata(path).map_err(|e| PrepareError::Io(e.to_string()))?;
    if fs_meta.len() == 0 {
        return Err(PrepareError::UnsupportedFormat);
    }
    let raw = std::fs::read(path).map_err(|e| PrepareError::Io(e.to_string()))?;
    let format = detect_format(&raw, path).ok_or(PrepareError::UnsupportedFormat)?;
    let meta = extract_metadata(&raw, format, path);
    if meta
        .duration_ms
        .is_some_and(|dur| dur > MAX_UPLOAD_DURATION_MS)
    {
        return Err(PrepareError::TooLong);
    }

    let (final_format, final_bytes, transcoded) = if format.passthrough() {
        if raw.len() as u64 > MAX_UPLOAD_BYTES {
            return Err(PrepareError::TooLarge);
        }
        (format, raw, false)
    } else {
        let converted = transcode_to_aac_m4a(path)?;
        if converted.len() as u64 > MAX_UPLOAD_BYTES {
            return Err(PrepareError::TooLarge);
        }
        (AudioFormatKind::AacM4a, converted, true)
    };

    let sha256 = compute_track_sha256(&final_bytes, final_format);
    let md5 = md5_digest(&final_bytes);
    Ok(PreparedUpload {
        format: final_format,
        bytes: final_bytes,
        meta,
        sha256,
        md5,
        transcoded,
    })
}

fn find_ffmpeg() -> Option<PathBuf> {
    let candidates = [
        crate::model::exe_dir().join("ffmpeg.exe"),
        crate::model::exe_dir().join("ffmpeg"),
        PathBuf::from("ffmpeg"),
    ];
    candidates.into_iter().find(|candidate| {
        Command::new(candidate)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

fn transcode_to_aac_m4a(input: &Path) -> Result<Vec<u8>, PrepareError> {
    let ffmpeg = find_ffmpeg().ok_or(PrepareError::TranscodeUnavailable)?;
    let dir = tempfile::tempdir().map_err(|e| PrepareError::Io(e.to_string()))?;
    let output = dir.path().join("upload.m4a");
    let status = Command::new(ffmpeg)
        .args(["-y", "-v", "error", "-i"])
        .arg(input)
        .args([
            "-map",
            "0:a:0",
            "-map",
            "0:v?",
            "-c:a",
            "aac",
            "-b:a",
            "256k",
            "-c:v",
            "copy",
            "-map_metadata",
            "0",
            "-movflags",
            "+faststart",
        ])
        .arg(&output)
        .status()
        .map_err(|e| PrepareError::TranscodeFailed(e.to_string()))?;
    if !status.success() {
        return Err(PrepareError::TranscodeFailed(format!(
            "ffmpeg exited with {status}"
        )));
    }
    std::fs::read(&output).map_err(|e| PrepareError::Io(e.to_string()))
}

/// Computes Apple iCloud Music Library's track SHA-256:
/// - For MP3: SHA-256 of the entire file.
/// - For M4A/MP4: SHA-256 of the `mdat` box payload only (excluding box header).
pub fn compute_track_sha256(bytes: &[u8], format: AudioFormatKind) -> [u8; 32] {
    if matches!(format, AudioFormatKind::AacM4a | AudioFormatKind::AlacM4a)
        && let Some(payload) = find_mp4_mdat_payload(bytes)
    {
        return Sha256::digest(payload).into();
    }
    Sha256::digest(bytes).into()
}

/// Walks top-level ISO BMFF boxes and returns the raw payload slice of the `mdat` box.
pub fn find_mp4_mdat_payload(bytes: &[u8]) -> Option<&[u8]> {
    let mut offset = 0usize;
    while offset + 8 <= bytes.len() {
        let size32 = u32::from_be_bytes(bytes[offset..offset + 4].try_into().ok()?) as usize;
        let kind = &bytes[offset + 4..offset + 8];
        let (box_size, header_len) = if size32 == 1 {
            if offset + 16 > bytes.len() {
                return None;
            }
            let large = u64::from_be_bytes(bytes[offset + 8..offset + 16].try_into().ok()?);
            (usize::try_from(large).ok()?, 16usize)
        } else if size32 == 0 {
            (bytes.len() - offset, 8usize)
        } else {
            (size32, 8usize)
        };
        if box_size < header_len || offset + box_size > bytes.len() {
            return None;
        }
        if kind == b"mdat" {
            return Some(&bytes[offset + header_len..offset + box_size]);
        }
        offset += box_size;
    }
    None
}

// --- Pure-Rust ID3v2 / MP4 ilst / FLAC metadata readers ---

fn syncsafe_u32(b: &[u8]) -> u32 {
    ((u32::from(b[0] & 0x7F)) << 21)
        | ((u32::from(b[1] & 0x7F)) << 14)
        | ((u32::from(b[2] & 0x7F)) << 7)
        | u32::from(b[3] & 0x7F)
}

fn decode_id3_text(frame: &[u8]) -> String {
    if frame.is_empty() {
        return String::new();
    }
    let enc = frame[0];
    let body = &frame[1..];
    let raw = match enc {
        0 => body.iter().map(|&b| char::from(b)).collect::<String>(),
        1 | 2 => {
            let (le, data) = if body.starts_with(&[0xFF, 0xFE]) {
                (true, &body[2..])
            } else if body.starts_with(&[0xFE, 0xFF]) {
                (false, &body[2..])
            } else {
                (false, body)
            };
            let u16s: Vec<u16> = data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| if le { u16::from_le_bytes(*c) } else { u16::from_be_bytes(*c) })
                .collect();
            String::from_utf16_lossy(&u16s)
        }
        _ => String::from_utf8_lossy(body).into_owned(),
    };
    raw.trim_end_matches('\0').trim().to_owned()
}

fn parse_id3v2(bytes: &[u8]) -> LocalTrackMeta {
    let mut meta = LocalTrackMeta::default();
    if bytes.len() < 10 || &bytes[0..3] != b"ID3" {
        return meta;
    }
    let version = bytes[3];
    let tag_size = syncsafe_u32(&bytes[6..10]) as usize;
    let end = (10 + tag_size).min(bytes.len());
    let mut pos = 10usize;
    while pos + 10 <= end {
        let id = &bytes[pos..pos + 4];
        if id[0] == 0 {
            break;
        }
        let size = if version >= 4 {
            syncsafe_u32(&bytes[pos + 4..pos + 8]) as usize
        } else {
            u32::from_be_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize
        };
        pos += 10;
        if size == 0 || pos + size > end {
            break;
        }
        let body = &bytes[pos..pos + size];
        pos += size;
        match id {
            b"TIT2" => meta.title = decode_id3_text(body),
            b"TPE1" => meta.artist = decode_id3_text(body),
            b"TALB" => meta.album = decode_id3_text(body),
            b"TPE2" => meta.album_artist = decode_id3_text(body),
            b"TCON" => meta.genre = decode_id3_text(body),
            b"TYER" | b"TDRC" => {
                let s = decode_id3_text(body);
                meta.year = s.get(..4).and_then(|y| y.parse::<u16>().ok());
            }
            b"TRCK" => {
                let s = decode_id3_text(body);
                let mut parts = s.split('/');
                meta.track_number = parts.next().and_then(|n| n.trim().parse().ok());
                meta.track_count = parts.next().and_then(|n| n.trim().parse().ok());
            }
            b"TPOS" => {
                let s = decode_id3_text(body);
                meta.disc_number = s.split('/').next().and_then(|n| n.trim().parse().ok());
            }
            b"APIC" if meta.cover.is_none() && body.len() > 4 => {
                // encoding(1) + mime\0 + pictureType(1) + desc\0 + imageData
                let enc = body[0];
                if let Some(mime_end) = body[1..].iter().position(|&b| b == 0) {
                    let after_type = 1 + mime_end + 1 + 1;
                    if after_type < body.len() {
                        let rest = &body[after_type..];
                        let img_start = if enc == 1 || enc == 2 {
                            rest.as_chunks::<2>()
                                .0
                                .iter()
                                .position(|c| *c == [0, 0])
                                .map(|i| (i + 1) * 2)
                        } else {
                            rest.iter().position(|&b| b == 0).map(|i| i + 1)
                        };
                        if let Some(off) = img_start && off < rest.len() {
                            meta.cover = Some(rest[off..].to_vec());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    meta
}

fn parse_mp4_ilst(bytes: &[u8]) -> LocalTrackMeta {
    let mut meta = LocalTrackMeta::default();
    if let Some(ilst) = find_nested_mp4_box(bytes, &[b"moov", b"udta", b"meta", b"ilst"]) {
        let mut pos = 0usize;
        while pos + 8 <= ilst.len() {
            let size = u32::from_be_bytes(ilst[pos..pos + 4].try_into().unwrap()) as usize;
            let atom = &ilst[pos + 4..pos + 8];
            if size < 8 || pos + size > ilst.len() {
                break;
            }
            let body = &ilst[pos + 8..pos + size];
            pos += size;
            if let Some(data_payload) = find_mp4_data_atom(body) {
                match atom {
                    b"\xA9nam" => meta.title = String::from_utf8_lossy(data_payload).trim().to_owned(),
                    b"\xA9ART" => meta.artist = String::from_utf8_lossy(data_payload).trim().to_owned(),
                    b"\xA9alb" => meta.album = String::from_utf8_lossy(data_payload).trim().to_owned(),
                    b"aART" => meta.album_artist = String::from_utf8_lossy(data_payload).trim().to_owned(),
                    b"\xA9gen" => meta.genre = String::from_utf8_lossy(data_payload).trim().to_owned(),
                    b"\xA9day" => {
                        let s = String::from_utf8_lossy(data_payload);
                        meta.year = s.trim().get(..4).and_then(|y| y.parse().ok());
                    }
                    b"trkn" if data_payload.len() >= 6 => {
                        meta.track_number = Some(u16::from_be_bytes([data_payload[2], data_payload[3]]));
                        let total = u16::from_be_bytes([data_payload[4], data_payload[5]]);
                        if total > 0 {
                            meta.track_count = Some(total);
                        }
                    }
                    b"disk" if data_payload.len() >= 4 => {
                        meta.disc_number = Some(u16::from_be_bytes([data_payload[2], data_payload[3]]));
                    }
                    b"covr" if meta.cover.is_none() && !data_payload.is_empty() => {
                        meta.cover = Some(data_payload.to_vec());
                    }
                    _ => {}
                }
            }
        }
    }
    meta
}

fn find_nested_mp4_box<'a>(mut slice: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    for &target in path {
        let mut pos = 0usize;
        let mut found = None;
        while pos + 8 <= slice.len() {
            let size = u32::from_be_bytes(slice[pos..pos + 4].try_into().ok()?) as usize;
            let kind = &slice[pos + 4..pos + 8];
            if size < 8 || pos + size > slice.len() {
                break;
            }
            if kind == target {
                let mut start = pos + 8;
                // `meta` is a FullBox (4 bytes of version+flags before children).
                if target == b"meta" && start + 4 <= pos + size {
                    start += 4;
                }
                found = Some(&slice[start..pos + size]);
                break;
            }
            pos += size;
        }
        slice = found?;
    }
    Some(slice)
}

fn find_mp4_data_atom(slice: &[u8]) -> Option<&[u8]> {
    let mut pos = 0usize;
    while pos + 16 <= slice.len() {
        let size = u32::from_be_bytes(slice[pos..pos + 4].try_into().ok()?) as usize;
        if size < 16 || pos + size > slice.len() {
            break;
        }
        if &slice[pos + 4..pos + 8] == b"data" {
            // Skip 8-byte header + 4-byte type + 4-byte locale.
            return Some(&slice[pos + 16..pos + size]);
        }
        pos += size;
    }
    None
}

fn parse_flac_metadata(bytes: &[u8]) -> LocalTrackMeta {
    let mut meta = LocalTrackMeta::default();
    if bytes.len() < 8 || &bytes[0..4] != b"fLaC" {
        return meta;
    }
    let mut pos = 4usize;
    while pos + 4 <= bytes.len() {
        let header = bytes[pos];
        let is_last = (header & 0x80) != 0;
        let block_type = header & 0x7F;
        let len = ((bytes[pos + 1] as usize) << 16)
            | ((bytes[pos + 2] as usize) << 8)
            | (bytes[pos + 3] as usize);
        pos += 4;
        if pos + len > bytes.len() {
            break;
        }
        let block = &bytes[pos..pos + len];
        pos += len;
        match block_type {
            0 if block.len() >= 18 => {
                // STREAMINFO: sample rate (20 bits) + channels (3) + bps (5) + total samples (36)
                let sr = ((u32::from(block[10])) << 12)
                    | ((u32::from(block[11])) << 4)
                    | ((u32::from(block[12])) >> 4);
                let samples = ((u64::from(block[13] & 0x0F)) << 32)
                    | ((u64::from(block[14])) << 24)
                    | ((u64::from(block[15])) << 16)
                    | ((u64::from(block[16])) << 8)
                    | u64::from(block[17]);
                if sr > 0 {
                    meta.sample_rate = Some(sr);
                    if samples > 0 {
                        meta.duration_ms = Some(samples.saturating_mul(1000) / u64::from(sr));
                    }
                }
            }
            4 => parse_vorbis_comments(block, &mut meta),
            6 if meta.cover.is_none() => {
                if let Some(pic) = parse_flac_picture(block) {
                    meta.cover = Some(pic);
                }
            }
            _ => {}
        }
        if is_last {
            break;
        }
    }
    meta
}

fn parse_vorbis_comments(block: &[u8], meta: &mut LocalTrackMeta) {
    if block.len() < 8 {
        return;
    }
    let vendor_len = u32::from_le_bytes(block[0..4].try_into().unwrap()) as usize;
    let mut pos = 4 + vendor_len;
    if pos + 4 > block.len() {
        return;
    }
    let count = u32::from_le_bytes(block[pos..pos + 4].try_into().unwrap()) as usize;
    pos += 4;
    for _ in 0..count.min(256) {
        if pos + 4 > block.len() {
            break;
        }
        let len = u32::from_le_bytes(block[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        if pos + len > block.len() {
            break;
        }
        let comment = String::from_utf8_lossy(&block[pos..pos + len]);
        pos += len;
        if let Some((k, v)) = comment.split_once('=') {
            let val = v.trim();
            match k.to_ascii_uppercase().as_str() {
                "TITLE" => meta.title = val.to_owned(),
                "ARTIST" => meta.artist = val.to_owned(),
                "ALBUM" => meta.album = val.to_owned(),
                "ALBUMARTIST" => meta.album_artist = val.to_owned(),
                "GENRE" => meta.genre = val.to_owned(),
                "DATE" | "YEAR" => meta.year = val.get(..4).and_then(|y| y.parse().ok()),
                "TRACKNUMBER" => meta.track_number = val.split('/').next().and_then(|n| n.parse().ok()),
                "TRACKTOTAL" | "TOTALTRACKS" => meta.track_count = val.parse().ok(),
                "DISCNUMBER" => meta.disc_number = val.split('/').next().and_then(|n| n.parse().ok()),
                _ => {}
            }
        }
    }
}

fn parse_flac_picture(block: &[u8]) -> Option<Vec<u8>> {
    if block.len() < 32 {
        return None;
    }
    let mime_len = u32::from_be_bytes(block[4..8].try_into().ok()?) as usize;
    let mut pos = 8 + mime_len;
    if pos + 4 > block.len() {
        return None;
    }
    let desc_len = u32::from_be_bytes(block[pos..pos + 4].try_into().ok()?) as usize;
    pos += 4 + desc_len + 16; // width, height, depth, indexed colors
    if pos + 4 > block.len() {
        return None;
    }
    let data_len = u32::from_be_bytes(block[pos..pos + 4].try_into().ok()?) as usize;
    pos += 4;
    if data_len == 0 || pos + data_len > block.len() {
        return None;
    }
    Some(block[pos..pos + data_len].to_vec())
}

/// Pure-Rust RFC 1321 MD5 (used solely for Apple cloud `prepare-track` file checksums).
pub fn md5_digest(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rfc1321_vectors() {
        assert_eq!(hex_lower(&md5_digest(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex_lower(&md5_digest(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            hex_lower(&md5_digest(b"message digest")),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn mp4_sha256_hashes_mdat_payload_only_while_mp3_hashes_whole_file() {
        let mut m4a = Vec::new();
        // ftyp box (16 bytes)
        m4a.extend_from_slice(&16u32.to_be_bytes());
        m4a.extend_from_slice(b"ftypM4A \0\0\0\0");
        // mdat box with payload b"AUDIO_DATA"
        let payload = b"AUDIO_DATA";
        m4a.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        m4a.extend_from_slice(b"mdat");
        m4a.extend_from_slice(payload);

        let want_m4a: [u8; 32] = Sha256::digest(payload).into();
        assert_eq!(compute_track_sha256(&m4a, AudioFormatKind::AacM4a), want_m4a);

        let mp3 = b"ID3\x03\x00\x00\x00\x00\x00\x00RAW_MP3";
        let want_mp3: [u8; 32] = Sha256::digest(mp3).into();
        assert_eq!(compute_track_sha256(mp3, AudioFormatKind::Mp3), want_mp3);
    }

    #[test]
    fn detects_formats_and_parses_id3v2_and_flac_tags() {
        assert_eq!(
            detect_format(b"fLaC\x00\x00\x00\x00", Path::new("a.flac")),
            Some(AudioFormatKind::Flac)
        );
        assert_eq!(
            detect_format(b"RIFF\x00\x00\x00\x00WAVEfmt ", Path::new("a.wav")),
            Some(AudioFormatKind::Wav)
        );
        assert_eq!(
            detect_format(b"OggS....OpusHead", Path::new("a.opus")),
            Some(AudioFormatKind::Opus)
        );
        assert!(AudioFormatKind::Mp3.passthrough());
        assert!(AudioFormatKind::AacM4a.passthrough());
        assert!(!AudioFormatKind::Flac.passthrough());

        // Minimal ID3v2.3 tag with TIT2 and TPE1.
        let mut id3 = Vec::new();
        let mut frames = Vec::new();
        for (id, val) in [(b"TIT2", "Starlight"), (b"TPE1", "Muse")] {
            let mut body = vec![3u8]; // UTF-8
            body.extend_from_slice(val.as_bytes());
            frames.extend_from_slice(id);
            frames.extend_from_slice(&(body.len() as u32).to_be_bytes());
            frames.extend_from_slice(&[0, 0]);
            frames.extend_from_slice(&body);
        }
        id3.extend_from_slice(b"ID3\x03\x00\x00");
        let sz = frames.len() as u32;
        id3.push(((sz >> 21) & 0x7F) as u8);
        id3.push(((sz >> 14) & 0x7F) as u8);
        id3.push(((sz >> 7) & 0x7F) as u8);
        id3.push((sz & 0x7F) as u8);
        id3.extend_from_slice(&frames);

        let meta = extract_metadata(&id3, AudioFormatKind::Mp3, Path::new("fallback.mp3"));
        assert_eq!(meta.title, "Starlight");
        assert_eq!(meta.artist, "Muse");
    }
}
