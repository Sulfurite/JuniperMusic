//! Native file open dialogs (Win32 `comdlg32` `GetOpenFileNameW`, zero extra dependencies).

use std::path::PathBuf;

/// A native dialog can outlive its Dioxus scope. Tokio waits for every
/// spawn_blocking task on exit, even if its JoinHandle was dropped. Keep
/// interactive waits off that pool and allow only one pending dialog.
pub(crate) async fn modal<T: Send + 'static>(
    show: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<T> {
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = SLOT.try_acquire().map_err(|_| std::io::ErrorKind::WouldBlock)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new().name("native-dialog".into()).spawn(move || {
        let result = show();
        drop(permit);
        let _ = tx.send(result);
    })?;
    rx.await.map_err(std::io::Error::other)
}

pub fn pick_ttml_file(title: &str) -> Option<PathBuf> {
    pick_files(title, &[("TTML (*.ttml;*.xml)", "*.ttml;*.xml")], false).into_iter().next()
}

/// Opens a native file dialog to pick a single image file (JPEG, PNG, WebP).
pub fn pick_image_file(title: &str) -> Option<PathBuf> {
    pick_files(
        title,
        &[
            ("Images (*.jpg;*.jpeg;*.png;*.webp)", "*.jpg;*.jpeg;*.png;*.webp"),
            ("All Files (*.*)", "*.*"),
        ],
        false,
    )
    .into_iter()
    .next()
}

/// Opens a native file dialog to pick one or more local audio files.
#[allow(dead_code)]
pub fn pick_audio_files(title: &str) -> Vec<PathBuf> {
    pick_files(
        title,
        &[
            (
                "Audio (*.mp3;*.m4a;*.aac;*.flac;*.wav;*.ogg;*.opus)",
                "*.mp3;*.m4a;*.aac;*.flac;*.wav;*.ogg;*.opus",
            ),
            ("All Files (*.*)", "*.*"),
        ],
        true,
    )
}

#[cfg(all(windows, not(test)))]
fn pick_files(title: &str, filters: &[(&str, &str)], multi: bool) -> Vec<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut core::ffi::c_void,
        h_instance: *mut core::ffi::c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: *const core::ffi::c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut core::ffi::c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }

    const OFN_ALLOWMULTISELECT: u32 = 0x0000_0200;
    const OFN_EXPLORER: u32 = 0x0008_0000;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    let mut filter_buf: Vec<u16> = Vec::new();
    for (desc, pattern) in filters {
        filter_buf.extend(std::ffi::OsStr::new(desc).encode_wide());
        filter_buf.push(0);
        filter_buf.extend(std::ffi::OsStr::new(pattern).encode_wide());
        filter_buf.push(0);
    }
    filter_buf.push(0);

    let mut title_buf: Vec<u16> = std::ffi::OsStr::new(title).encode_wide().collect();
    title_buf.push(0);

    // 64 KiB wide buffer handles large multi-file selections cleanly.
    let mut file_buf = vec![0u16; 32_768];
    let mut flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if multi {
        flags |= OFN_ALLOWMULTISELECT;
    }

    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: core::ptr::null_mut(),
        h_instance: core::ptr::null_mut(),
        lpstr_filter: filter_buf.as_ptr(),
        lpstr_custom_filter: core::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: file_buf.len() as u32,
        lpstr_file_title: core::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: core::ptr::null(),
        lpstr_title: title_buf.as_ptr(),
        flags,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: core::ptr::null(),
        l_cust_data: 0,
        lpfn_hook: core::ptr::null(),
        lp_template_name: core::ptr::null(),
        pv_reserved: core::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };

    // SAFETY: All pointers in `ofn` reference live stack/heap buffers for the duration of the call.
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return Vec::new();
    }
    parse_win32_file_buffer(&file_buf, multi)
        .into_iter()
        .map(|w| OsString::from_wide(&w))
        .map(PathBuf::from)
        .collect()
}

#[cfg(any(not(windows), test))]
fn pick_files(_title: &str, _filters: &[(&str, &str)], _multi: bool) -> Vec<PathBuf> {
    Vec::new()
}

/// Parses the double-NUL-terminated buffer returned by `GetOpenFileNameW`.
/// For multi-select, the first segment is the directory and subsequent segments are file names.
fn parse_win32_file_buffer(buf: &[u16], multi: bool) -> Vec<Vec<u16>> {
    let mut parts: Vec<&[u16]> = Vec::new();
    let mut start = 0;
    while start < buf.len() {
        let Some(rel) = buf[start..].iter().position(|&c| c == 0) else {
            break;
        };
        if rel == 0 {
            break;
        }
        parts.push(&buf[start..start + rel]);
        start += rel + 1;
    }
    if parts.is_empty() {
        return Vec::new();
    }
    if !multi || parts.len() == 1 {
        return vec![parts[0].to_vec()];
    }
    let dir = parts[0];
    let needs_sep = dir.last().copied().is_some_and(|c| c != b'\\' as u16 && c != b'/' as u16);
    parts[1..]
        .iter()
        .map(|name| {
            let mut full = Vec::with_capacity(dir.len() + usize::from(needs_sep) + name.len());
            full.extend_from_slice(dir);
            if needs_sep {
                full.push(b'\\' as u16);
            }
            full.extend_from_slice(name);
            full
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::parse_win32_file_buffer;

    #[test]
    fn cancelled_picker_does_not_hold_runtime_shutdown() {
        use std::{sync::mpsc, time::Duration};
        let (ready, opened) = tokio::sync::oneshot::channel();
        let (release, closed) = mpsc::channel();
        let (done, shutdown) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            rt.block_on(async {
                let task = tokio::spawn(super::modal(move || {
                    ready.send(()).unwrap();
                    closed.recv().unwrap();
                }));
                opened.await.unwrap();
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            });
            drop(rt);
            done.send(()).unwrap();
        });
        let exited = shutdown.recv_timeout(Duration::from_secs(3));
        release.send(()).unwrap();
        thread.join().unwrap();
        exited.unwrap();
        assert!(super::pick_audio_files("cancel").is_empty());
        assert!(super::pick_image_file("cancel").is_none());
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn text(w: &[u16]) -> String {
        String::from_utf16_lossy(w)
    }

    #[test]
    fn parses_single_and_multi_select_win32_buffers() {
        let mut single = wide(r"C:\Music\cover.jpg");
        single.extend([0, 0]);
        let parsed = parse_win32_file_buffer(&single, false);
        assert_eq!(parsed.len(), 1);
        assert_eq!(text(&parsed[0]), r"C:\Music\cover.jpg");

        let mut multi = wide(r"C:\Music");
        multi.push(0);
        multi.extend(wide("a.flac"));
        multi.push(0);
        multi.extend(wide("b.mp3"));
        multi.extend([0, 0]);
        let parsed = parse_win32_file_buffer(&multi, true);
        let strings: Vec<String> = parsed.iter().map(|w| text(w)).collect();
        assert_eq!(strings, [r"C:\Music\a.flac", r"C:\Music\b.mp3"]);
    }
}
