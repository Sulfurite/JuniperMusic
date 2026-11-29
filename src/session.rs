use std::{io, path::Path};

pub async fn protect(path: &Path) -> io::Result<()> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&path)?;
        encrypt_tree(&path)
    })
    .await
    .map_err(io::Error::other)?
}

#[cfg(windows)]
fn encrypt_tree(path: &Path) -> io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const FILE_IS_ENCRYPTED: u32 = 1;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn EncryptFileW(path: *const u16) -> i32;
        fn FileEncryptionStatusW(path: *const u16, status: *mut u32) -> i32;
    }

    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("The session contains a reparse point"));
    }
    let path_wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut status = 0;
    // Both Win32 calls borrow the NUL-terminated path and do not retain the pointers.
    unsafe {
        if FileEncryptionStatusW(path_wide.as_ptr(), &mut status) == 0 {
            return Err(io::Error::last_os_error());
        }
        if status != FILE_IS_ENCRYPTED {
            if EncryptFileW(path_wide.as_ptr()) == 0
                || FileEncryptionStatusW(path_wide.as_ptr(), &mut status) == 0
            {
                return Err(io::Error::last_os_error());
            }
            if status != FILE_IS_ENCRYPTED {
                return Err(io::Error::other("EFS protection was not applied"));
            }
        }
    }
    if metadata.is_dir() {
        for entry in std::fs::read_dir(path)? {
            encrypt_tree(&entry?.path())?;
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn encrypt_tree(_: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows EFS required",
    ))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::fs::MetadataExt;

    #[tokio::test]
    #[ignore = "requires Windows Pro and an EFS-enabled NTFS volume"]
    async fn newly_created_session_files_inherit_encryption() {
        let temp = tempfile::tempdir().unwrap();
        let session = temp.path().join("profile");
        protect(&session).await.unwrap();
        let file = session.join("test-session");
        std::fs::write(&file, b"test").unwrap();
        assert_ne!(
            std::fs::metadata(file).unwrap().file_attributes() & 0x4000,
            0
        );
    }
}
