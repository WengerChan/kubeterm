//! Clipboard access for copy/paste.
//!
//! winit has no clipboard API, so the Windows backend calls the Win32 clipboard
//! directly (CF_UNICODETEXT). Other platforms get no-op stubs so the app still
//! compiles and the logic can be unit-tested on macOS.

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::ptr;
    use std::thread::sleep;
    use std::time::Duration;

    type Handle = *mut c_void;

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    unsafe extern "system" {
        fn OpenClipboard(owner: Handle) -> i32;
        fn EmptyClipboard() -> i32;
        fn CloseClipboard() -> i32;
        fn SetClipboardData(format: u32, memory: Handle) -> Handle;
        fn GetClipboardData(format: u32) -> Handle;
        fn GlobalAlloc(flags: u32, bytes: usize) -> Handle;
        fn GlobalLock(memory: Handle) -> *mut c_void;
        fn GlobalUnlock(memory: Handle) -> i32;
        fn GlobalFree(memory: Handle) -> Handle;
    }

    fn open() -> bool {
        // Another process may hold the clipboard for a moment during a copy.
        for _ in 0..10 {
            let opened = unsafe { OpenClipboard(ptr::null_mut()) };
            if opened != 0 {
                return true;
            }
            sleep(Duration::from_millis(10));
        }
        false
    }

    pub fn set_text(text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        unsafe {
            if !open() {
                return false;
            }
            let _ = EmptyClipboard();
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if memory.is_null() {
                CloseClipboard();
                return false;
            }
            let dst = GlobalLock(memory) as *mut u16;
            if dst.is_null() {
                GlobalUnlock(memory);
                GlobalFree(memory);
                CloseClipboard();
                return false;
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            GlobalUnlock(memory);
            let ok = !SetClipboardData(CF_UNICODETEXT, memory).is_null();
            if !ok {
                GlobalFree(memory);
            }
            CloseClipboard();
            ok
        }
    }

    pub fn get_text() -> Option<String> {
        unsafe {
            if !open() {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                CloseClipboard();
                return None;
            }
            let data = GlobalLock(handle) as *const u16;
            if data.is_null() {
                CloseClipboard();
                return None;
            }
            let mut len = 0usize;
            while *data.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(data, len));
            GlobalUnlock(handle);
            CloseClipboard();
            Some(text)
        }
    }
}

#[cfg(windows)]
pub use platform::{get_text, set_text};

/// No clipboard on non-Windows builds (the product only ships for Windows).
#[cfg(not(windows))]
pub fn set_text(_text: &str) -> bool {
    false
}

#[cfg(not(windows))]
pub fn get_text() -> Option<String> {
    None
}
