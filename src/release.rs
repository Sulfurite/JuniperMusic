use crate::{
    catalog::{http_client, limited_body},
    core::CoreError,
};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Cursor},
    path::PathBuf,
};

const RELEASE: &str = "https://github.com/InkCitrus/apple-music-native-core/releases/download/v0.2.0/amcore-0.2.0-windows-amd64.zip";
const SHA256: &str = "aeb540d2b98093cb967b8285249c16448f67a3978d263bb5c84b2830a494f8ab";

pub async fn install(destination: PathBuf) -> Result<(), CoreError> {
    let client = http_client().map_err(|_| CoreError::Download)?;
    let first = client
        .get(RELEASE)
        .send()
        .await
        .map_err(|_| CoreError::Download)?;
    let response = if first.status().is_redirection() {
        let next = first
            .headers()
            .get("Location")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| reqwest::Url::parse(v).ok())
            .filter(|v| {
                v.scheme() == "https"
                    && v.host_str() == Some("release-assets.githubusercontent.com")
            })
            .ok_or(CoreError::Download)?;
        client
            .get(next)
            .send()
            .await
            .map_err(|_| CoreError::Download)?
    } else {
        first
    };
    let response = response
        .error_for_status()
        .map_err(|_| CoreError::Download)?;
    let bytes = limited_body(response, 96 * 1024 * 1024)
        .await
        .map_err(|_| CoreError::Download)?;
    tokio::task::spawn_blocking(move || {
        if format!("{:x}", Sha256::digest(&bytes)) != SHA256 {
            return Err(CoreError::Integrity);
        }
        unpack(bytes, destination).map_err(|_| CoreError::Setup)
    })
    .await
    .map_err(|_| CoreError::Setup)?
}

fn unpack(bytes: Vec<u8>, destination: PathBuf) -> io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("Core directory"))?;
    std::fs::create_dir_all(parent)?;
    let staging = tempfile::tempdir_in(parent)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    archive.extract(staging.path())?;
    let entries = std::fs::read_dir(staging.path())?.collect::<io::Result<Vec<_>>>()?;
    let root = if staging.path().join("amcore.exe").is_file() {
        staging.path().to_owned()
    } else if let [entry] = entries.as_slice() {
        entry.path()
    } else {
        return Err(io::Error::other("Native Core archive layout"));
    };
    if !root.join("amcore.exe").is_file() || !root.join("native/windows-amd64").is_dir() {
        return Err(io::Error::other("Native Core incomplete"));
    }
    std::fs::rename(root, destination)?;
    Ok(())
}
