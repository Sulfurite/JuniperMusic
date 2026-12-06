//! The Juniper ABI (docs/plugins.md, "Events and logic"). Built for anything but WebAssembly
//! (the native tests), the calls do nothing.

#[cfg(target_arch = "wasm32")]
mod imports {
    #[link(wasm_import_module = "juniper")]
    unsafe extern "C" {
        pub fn log(ptr: *const u8, len: usize) -> i32;
        pub fn notify(ptr: *const u8, len: usize) -> i32;
        pub fn set_view(ptr: *const u8, len: usize) -> i32;
        pub fn storage_get(key: *const u8, key_len: usize, out: *mut u8, out_cap: usize) -> i32;
        pub fn storage_set(key: *const u8, key_len: usize, value: *const u8, value_len: usize) -> i32;
        pub fn http(req: *const u8, req_len: usize, out: *mut u8, out_cap: usize) -> i32;
        pub fn open_url(ptr: *const u8, len: usize) -> i32;
        pub fn now() -> i64;
    }
}

#[cfg(target_arch = "wasm32")]
mod calls {
    use super::imports;

    /// Calls `call` with a buffer, growing it to the length the host asks for.
    fn read(mut call: impl FnMut(*mut u8, usize) -> i32) -> Option<String> {
        let mut buffer = vec![0u8; 4096];
        loop {
            let length = call(buffer.as_mut_ptr(), buffer.len());
            if length < 0 {
                return None;
            }
            let length = length as usize;
            if length <= buffer.len() {
                buffer.truncate(length);
                return String::from_utf8(buffer).ok();
            }
            buffer.resize(length, 0);
        }
    }

    pub fn log(text: &str) {
        unsafe { imports::log(text.as_ptr(), text.len()) };
    }

    pub fn notify(text: &str) {
        unsafe { imports::notify(text.as_ptr(), text.len()) };
    }

    pub fn set_view(json: &str) -> bool {
        unsafe { imports::set_view(json.as_ptr(), json.len()) == 0 }
    }

    pub fn storage_get(key: &str) -> Option<String> {
        read(|out, cap| unsafe { imports::storage_get(key.as_ptr(), key.len(), out, cap) })
    }

    pub fn storage_set(key: &str, json: &str) -> bool {
        unsafe { imports::storage_set(key.as_ptr(), key.len(), json.as_ptr(), json.len()) == 0 }
    }

    pub fn http(request: &str) -> Option<String> {
        read(|out, cap| unsafe { imports::http(request.as_ptr(), request.len(), out, cap) })
    }

    pub fn open_url(url: &str) -> bool {
        unsafe { imports::open_url(url.as_ptr(), url.len()) == 0 }
    }

    pub fn now() -> i64 {
        unsafe { imports::now() }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod calls {
    pub fn log(_: &str) {}
    pub fn notify(_: &str) {}
    pub fn set_view(_: &str) -> bool {
        true
    }
    pub fn storage_get(_: &str) -> Option<String> {
        None
    }
    pub fn storage_set(_: &str, _: &str) -> bool {
        true
    }
    pub fn http(_: &str) -> Option<String> {
        None
    }
    pub fn open_url(_: &str) -> bool {
        false
    }
    pub fn now() -> i64 {
        0
    }
}

pub use calls::*;
