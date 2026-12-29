//! Per-store song overrides. One atomic record keeps the label and TTML together.
use super::{Lyrics, Provider, Track, ttml};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

const MAX_FILE: u64 = 2 * 1024 * 1024;
const MAX_HEADER: u64 = 8192;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct Entry {
    pub id: String,
    pub store: String,
    pub name: String,
}

impl Entry {
    pub fn song(track: &Track) -> Self {
        Self {
            id: track.id.clone(),
            store: track.store.clone(),
            name: format!("{} — {}", track.artist, track.title)
                .chars()
                .take(512)
                .collect(),
        }
    }

    fn path(&self, folder: &Path) -> io::Result<PathBuf> {
        if self.id.is_empty()
            || self.id.len() > 128
            || self.store.len() > 16
            || !self
                .store
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
            || self.id.starts_with('.')
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(folder.join(format!(
            "song-{}-{}.jttml",
            self.store.replace('-', "_"),
            self.id
        )))
    }
}

fn folder() -> PathBuf {
    crate::model::app_data().join("ttml")
}

fn read_text(reader: impl Read) -> io::Result<String> {
    let mut text = String::new();
    reader.take(MAX_FILE + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_FILE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if text.starts_with('\u{feff}') {
        text.remove(0);
    }
    Ok(text)
}

// The streaming lyrics parser can recover useful lines from partial network
// responses. A replacement on disk must be a complete TTML document.
fn complete_document(text: &str) -> bool {
    use quick_xml::events::Event;
    if text.bytes().any(|b| b < 0x20 && !matches!(b, b'\t' | b'\r' | b'\n')) {
        return false;
    }
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().check_comments = true;
    let mut depth = 0usize;
    let mut root = false;
    let mut body = false;
    loop {
        let event = reader.read_event();
        // The streaming reader skips attribute validation until they are read.
        // Reject malformed or duplicate attributes even when the lyrics parser
        // does not use them (e.g. on metadata elements).
        if let Ok(Event::Start(element) | Event::Empty(element)) = &event {
            for attr in element.attributes() {
                let Ok(attr) = attr else { return false };
                if attr.value.contains(&b'<')
                    || attr.normalized_value(quick_xml::XmlVersion::Implicit1_0).is_err()
                {
                    return false;
                }
            }
            if element.local_name().as_ref() == b"body" {
                if body || depth != 1 {
                    return false;
                }
                body = true;
            }
        }
        match event {
            Ok(Event::Start(element)) => {
                if depth == 0 {
                    if root || element.local_name().as_ref() != b"tt" {
                        return false;
                    }
                    root = true;
                }
                depth += 1;
                if depth > 128 {
                    return false;
                }
            }
            Ok(Event::End(_)) if depth > 0 => depth -= 1,
            Ok(Event::Eof) => return root && body && depth == 0,
            Ok(Event::Text(text)) if depth == 0 => {
                if !text.as_ref().iter().all(u8::is_ascii_whitespace) {
                    return false;
                }
            }
            Ok(Event::Empty(_) | Event::CData(_) | Event::GeneralRef(_)) if depth == 0 => {
                return false;
            }
            Ok(Event::GeneralRef(reference)) => {
                if !matches!(reference.resolve_char_ref(), Ok(Some(_)))
                    && !reference.decode().is_ok_and(|name| {
                        quick_xml::escape::resolve_xml_entity(&name).is_some()
                    })
                {
                    return false;
                }
            }
            Ok(Event::DocType(_) | Event::End(_)) | Err(_) => return false,
            _ => {}
        }
    }
}

fn parse(text: &str) -> io::Result<Lyrics> {
    if !complete_document(text) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut lyrics = ttml::parse(Some(text), None).ok_or(io::ErrorKind::InvalidData)?;
    lyrics.credits.provider = Provider::File;
    Ok(lyrics)
}

pub fn import(path: &Path, keep: Option<&Entry>) -> io::Result<Lyrics> {
    import_in(&folder(), path, keep)
}

fn import_in(folder: &Path, path: &Path, keep: Option<&Entry>) -> io::Result<Lyrics> {
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let text = read_text(file)?;
    let lyrics = parse(&text)?;
    if let Some(entry) = keep {
        let target = entry.path(folder)?;
        fs::create_dir_all(folder)?;
        let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
        tmp.write_all(&serde_json::to_vec(entry)?)?;
        tmp.write_all(b"\n")?;
        tmp.write_all(text.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(target)?;
    }
    Ok(lyrics)
}

fn header(path: &Path) -> io::Result<(Entry, BufReader<fs::File>)> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut reader = BufReader::new(fs::File::open(path)?);
    let mut line = Vec::new();
    reader
        .by_ref()
        .take(MAX_HEADER)
        .read_until(b'\n', &mut line)?;
    if !line.ends_with(b"\n") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let entry: Entry = serde_json::from_slice(&line)?;
    if entry.path(path.parent().ok_or(io::ErrorKind::InvalidInput)?)? != path {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((entry, reader))
}

pub fn kept(entry: &Entry) -> Option<Lyrics> {
    load(&folder(), entry).ok()
}

fn load(folder: &Path, entry: &Entry) -> io::Result<Lyrics> {
    let (_, reader) = header(&entry.path(folder)?)?;
    parse(&read_text(reader)?)
}

pub fn list() -> io::Result<Vec<Entry>> {
    list_in(&folder())
}

fn list_in(folder: &Path) -> io::Result<Vec<Entry>> {
    let files = match fs::read_dir(folder) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    let mut entries = Vec::new();
    for file in files {
        let path = file?.path();
        if path.extension().is_some_and(|ext| ext == "jttml")
            && let Ok((entry, _)) = header(&path)
        {
            entries.push(entry);
        }
    }
    entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
    Ok(entries)
}

pub fn forget(entry: &Entry) -> io::Result<()> {
    forget_in(&folder(), entry)
}

fn forget_in(folder: &Path, entry: &Entry) -> io::Result<()> {
    let path = entry.path(folder)?;
    if header(&path)?.0 != *entry {
        return Err(io::ErrorKind::InvalidData.into());
    }
    fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    const TTML: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="1.0" end="2.0">Hello</p></div></body></tt>"#;

    #[test]
    fn custom_files_allow_xml_entities_but_reject_unresolved_references() {
        let valid = "&#1040;&#x41; &amp; &lt; &gt; &quot; &apos;";
        let document = |attr: &str, body: &str| {
            TTML.replace("<body>", &format!("<body label=\"{attr}\">"))
                .replace("Hello", body)
        };
        assert!(parse(&document(valid, valid)).is_ok());
        assert!(parse(&document(valid, "<![CDATA[A & B]]>")).is_ok());
        for invalid in ["&missing;", "&#garbage;", "&#xD800;", "&#0;", "&amp"] {
            assert!(!complete_document(&document(invalid, valid)), "{invalid}");
            assert!(!complete_document(&document(valid, invalid)), "{invalid}");
        }
    }

    #[test]
    fn overrides_are_atomic_bounded_and_store_specific() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let entry = Entry {
            id: "i.123".into(),
            store: "gb".into(),
            name: "Песня 🎵".into(),
        };
        let input = folder.join("песня.ttml");
        fs::write(&input, format!("\u{feff}{TTML}")).unwrap();
        assert!(import_in(folder, &input, None).unwrap().credits.provider == Provider::File);
        assert!(list_in(folder).unwrap().is_empty());
        import_in(folder, &input, Some(&entry)).unwrap();
        assert!(
            load(
                folder,
                &Entry {
                    store: "us".into(),
                    ..entry.clone()
                }
            )
            .is_err()
        );
        for text in [
            "broken".to_owned(),
            TTML.trim_end_matches("</tt>").to_owned(),
            TTML.replace("Hello", "Hi\0"),
            TTML.replace("<body>", "<body broken>"),
            TTML.replace("<p ", "<p begin='0' "),
            TTML.replace("</body>", "</body><body/>"),
            TTML.replace("</div>", "</p>"),
            format!("{TTML}{TTML}"),
            format!("<!DOCTYPE tt>{TTML}"),
            format!("{TTML}trailing"),
            format!("{TTML}{}", " ".repeat(MAX_FILE as usize)),
        ] {
            fs::write(&input, text).unwrap();
            assert!(import_in(folder, &input, Some(&entry)).is_err());
        }
        assert!(
            matches!(load(folder, &entry).unwrap().content, super::super::LyricsContent::Timed(ref lines) if lines[0].text == "Hello")
        );
        for id in ["", "../x", "a/b", "..", ".hidden", "a\\b"] {
            assert!(
                Entry {
                    id: id.into(),
                    ..entry.clone()
                }
                .path(folder)
                .is_err()
            );
        }
        fs::write(folder.join("unrelated.jttml"), b"unrelated").unwrap();
        assert_eq!(
            list_in(folder).unwrap().as_slice(),
            std::slice::from_ref(&entry)
        );
        forget_in(folder, &entry).unwrap();
        assert!(list_in(folder).unwrap().is_empty());
        assert!(input.exists() && folder.join("unrelated.jttml").exists());
    }
}
