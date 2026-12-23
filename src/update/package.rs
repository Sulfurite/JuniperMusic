//! Stage only Juniper's known runtime files. Settings, downloads and sessions can
//! live beside the EXE or even under native-core, so never replace a whole folder.

use super::UpdateError;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Cursor, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const APP: &str = "Juniper Music.exe";
const CORE: &str = "native-core/amcore-juniper.exe";
const MAX_EXPANDED: u64 = 512 * 1024 * 1024;
const MAX_FILE: u64 = 192 * 1024 * 1024;

fn runtime_file(name: &str) -> bool {
    matches!(
        name,
        CORE | "native-core/amcore.exe"
            | "native-core/libgcc_s_seh-1.dll"
            | "native-core/libstdc++-6.dll"
            | "native-core/libwinpthread-1.dll"
            | "native-core/build-info.json"
            | "native-core/juniper-core-source.zip"
            | "native-core/corresponding-source.tar.gz"
    ) || matches!(
        name.strip_prefix("native-core/native/windows-amd64/"),
        Some(
            "libdrm_client.dll"
                | "libgcc_s_seh-1.dll"
                | "libhybris-core.dll"
                | "libstdc++-6.dll"
                | "libwinpthread-1.dll"
                | "manifest.json"
                | "native-helper.exe"
                | "hybris-linker/q.so"
                | "rootfs/system/lib64/libandroid.so"
                | "rootfs/system/lib64/libdl.so"
                | "rootfs/system/lib64/libOpenSLES.so"
        )
    )
}

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

fn valid_executable(path: &Path) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut machine = [0; 6];
    file.read_exact(&mut machine)?;
    if &dos[..2] != b"MZ" || &machine != b"PE\0\0\x64\x86" {
        return Err(invalid());
    }
    Ok(())
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes directory junctions.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

/// Never follow a user-created junction or symlink out of the installation.
fn destination(base: &Path, relative: &str) -> io::Result<PathBuf> {
    let mut path = base.to_owned();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let directory = parts.peek().is_some();
        match fs::symlink_metadata(&path) {
            Ok(meta) if !is_link(&meta) && meta.is_dir() == directory => (),
            Ok(_) => return Err(invalid()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if directory {
                    fs::create_dir(&path)?;
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(path)
}

struct Replacement {
    new: PathBuf,
    target: PathBuf,
    backup: Option<PathBuf>,
}

pub(super) struct Plan {
    staging: TempDir,
    files: Vec<Replacement>,
}

pub(super) enum Outcome {
    Installed,
    Restored,
    Recovery(PathBuf),
}

impl Plan {
    pub fn stage(
        app: &Path,
        bytes: Vec<u8>,
        digest: &str,
        name: &str,
    ) -> Result<Self, UpdateError> {
        if format!("{:x}", Sha256::digest(&bytes)) != digest {
            return Err(UpdateError::Integrity);
        }
        let base = app.parent().ok_or(UpdateError::Setup)?;
        let staging = tempfile::Builder::new()
            .prefix(".juniper-stage-")
            .tempdir_in(base)
            .map_err(|_| UpdateError::Setup)?;
        let mut archive =
            zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| UpdateError::Integrity)?;
        if archive.len() > 2048 {
            return Err(UpdateError::Integrity);
        }
        let mut total = 0u64;
        let mut files = Vec::<Replacement>::new();
        let mut has_core = false;
        let mut has_core_exe = false;
        for index in 0..archive.len() {
            let entry = archive
                .by_index(index)
                .map_err(|_| UpdateError::Integrity)?;
            let path = entry.name().replace('\\', "/");
            let size = entry.size();
            total = total.saturating_add(size);
            let Some((root, relative)) = path.split_once('/') else {
                return Err(UpdateError::Integrity);
            };
            if (root != "Juniper Music" && Some(root) != name.strip_suffix(".zip"))
                || entry.is_symlink()
                || path.contains([':', '\0'])
                || path
                    .trim_end_matches('/')
                    .split('/')
                    .any(|p| matches!(p, "." | ".." | ""))
                || size > MAX_FILE
                || total > MAX_EXPANDED
            {
                return Err(UpdateError::Integrity);
            }
            if entry.is_dir() {
                continue;
            }
            has_core |= relative.starts_with("native-core/");
            has_core_exe |= relative == CORE;
            let target = if relative == APP {
                app.to_owned()
            } else if runtime_file(relative) {
                destination(base, relative).map_err(|_| UpdateError::Setup)?
            } else {
                continue;
            };
            if size == 0 || files.iter().any(|file| file.target == target) {
                return Err(UpdateError::Integrity);
            }
            let new = staging.path().join(format!("new-{index}"));
            let mut output = File::create_new(&new).map_err(|_| UpdateError::Setup)?;
            let written = io::copy(&mut entry.take(size + 1), &mut output)
                .map_err(|_| UpdateError::Integrity)?;
            if written != size {
                return Err(UpdateError::Integrity);
            }
            output.sync_all().map_err(|_| UpdateError::Setup)?;
            drop(output);
            if relative.ends_with(".exe") {
                valid_executable(&new).map_err(|_| UpdateError::Integrity)?;
            }
            let backup = match fs::symlink_metadata(&target) {
                Ok(meta) if meta.is_file() && !is_link(&meta) => {
                    let old = staging.path().join(format!("old-{index}"));
                    fs::copy(&target, &old).map_err(|_| UpdateError::Setup)?;
                    Some(old)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound && target != app => None,
                _ => return Err(UpdateError::Setup),
            };
            files.push(Replacement {
                new,
                target,
                backup,
            });
        }
        if (has_core && !has_core_exe) || !files.iter().any(|file| file.target == app) {
            return Err(UpdateError::Integrity);
        }
        // The player goes last so that a locked audio library leaves the old EXE in place.
        files.sort_by_key(|file| file.target == app);
        Ok(Self { staging, files })
    }

    /// Each rename replaces an individual file on the same volume. Keep the originals
    /// until all files have been replaced and the new process has actually started.
    pub fn apply(self, restart: impl FnOnce() -> io::Result<()>) -> Outcome {
        let mut changed = 0;
        for file in &self.files {
            if fs::rename(&file.new, &file.target).is_err() {
                break;
            }
            changed += 1;
        }
        if changed == self.files.len() && restart().is_ok() {
            return Outcome::Installed;
        }
        let mut failed = false;
        for file in self.files[..changed].iter().rev() {
            let restore = match &file.backup {
                Some(backup) => fs::rename(backup, &file.target),
                None => fs::remove_file(&file.target),
            };
            failed |= restore.is_err();
        }
        if failed {
            Outcome::Recovery(self.staging.keep())
        } else {
            Outcome::Restored
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn image() -> Vec<u8> {
        let mut bytes = vec![0; 128];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 64;
        bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        bytes
    }

    fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn stage(app: &Path, bytes: Vec<u8>) -> Result<Plan, UpdateError> {
        let digest = format!("{:x}", Sha256::digest(&bytes));
        Plan::stage(app, bytes, &digest, "JuniperMusic-v1.2.3-windows-x64.zip")
    }

    #[test]
    fn the_workflow_package_preserves_portable_settings_and_the_installed_core() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("juniper-music.exe");
        let core = dir.path().join(CORE);
        let settings = dir.path().join("juniper-settings.json");
        fs::create_dir(dir.path().join("native-core")).unwrap();
        fs::write(&app, b"old").unwrap();
        fs::write(&settings, b"settings").unwrap();
        fs::write(&core, b"core").unwrap();
        let bytes = zip(&[
            (
                "JuniperMusic-v1.2.3-windows-x64/Juniper Music.exe",
                &image(),
            ),
            (
                "JuniperMusic-v1.2.3-windows-x64/juniper-settings.json",
                b"unexpected",
            ),
        ]);
        let plan = stage(&app, bytes).unwrap();
        assert_eq!(fs::read(&app).unwrap(), b"old");
        assert!(matches!(plan.apply(|| Ok(())), Outcome::Installed));
        assert_eq!(fs::read(&app).unwrap(), image());
        assert_eq!(fs::read(&core).unwrap(), b"core");
        assert_eq!(fs::read(&settings).unwrap(), b"settings");
    }

    #[test]
    fn full_update_rolls_back_even_new_files_when_restart_fails() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join(APP);
        let core = dir.path().join(CORE);
        let dll = dir.path().join("native-core/libwinpthread-1.dll");
        let session = dir.path().join("native-core/check-data/session");
        fs::create_dir_all(&session).unwrap();
        fs::write(session.join("data"), b"keep").unwrap();
        fs::write(&app, b"old").unwrap();
        fs::write(&core, b"old-core").unwrap();
        let bytes = zip(&[
            ("Juniper Music/Juniper Music.exe", &image()),
            ("Juniper Music/native-core/amcore-juniper.exe", &image()),
            ("Juniper Music/native-core/libwinpthread-1.dll", b"file"),
            (
                "Juniper Music/native-core/check-data/session/data",
                b"unexpected",
            ),
        ]);
        let plan = stage(&app, bytes).unwrap();
        let outcome = plan.apply(|| {
            assert_eq!(fs::read(&app).unwrap(), image());
            assert_eq!(fs::read(&core).unwrap(), image());
            assert!(dll.exists());
            Err(io::Error::other("failed to start"))
        });
        assert!(matches!(outcome, Outcome::Restored));
        assert_eq!(fs::read(&app).unwrap(), b"old");
        assert_eq!(fs::read(&core).unwrap(), b"old-core");
        assert_eq!(fs::read(session.join("data")).unwrap(), b"keep");
        assert!(!dll.exists());
    }

    #[test]
    fn refuse_corrupt_binaries_bad_hashes_and_traversal_before_any_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join(APP);
        fs::write(&app, b"old").unwrap();
        let valid = zip(&[("Juniper Music/Juniper Music.exe", &image())]);
        assert!(matches!(
            Plan::stage(&app, valid, "bad", "anything"),
            Err(UpdateError::Integrity)
        ));
        for path in [
            "../Juniper Music.exe",
            "Juniper Music/../outside",
            "Juniper Music/..\\outside",
            "Juniper Music/C:/evil.exe",
            "Juniper Music/Juniper Music.exe:stream",
        ] {
            let bytes = zip(&[
                ("Juniper Music/Juniper Music.exe", &image()),
                (path, b"bad"),
            ]);
            assert!(
                matches!(stage(&app, bytes), Err(UpdateError::Integrity)),
                "{path}"
            );
        }
        assert!(matches!(
            stage(&app, zip(&[("Juniper Music/Juniper Music.exe", b"not PE")])),
            Err(UpdateError::Integrity)
        ));
        assert_eq!(fs::read(&app).unwrap(), b"old");
    }
}
