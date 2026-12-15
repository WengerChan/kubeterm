//! Single-instance IPC (design D7): a per-user named pipe.
//!
//! The first process creates the pipe and listens in a background thread; later
//! launches connect, send their intent (currently "activate"), and exit. The pipe
//! server forwards each message to the event loop through an `EventLoopProxy`.

#[cfg(windows)]
mod platform {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    type Handle = *mut std::ffi::c_void;

    const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;

    unsafe extern "system" {
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer: u32,
            in_buffer: u32,
            default_timeout: u32,
            security: Handle,
        ) -> Handle;
        fn ConnectNamedPipe(pipe: Handle, overlapped: *mut std::ffi::c_void) -> i32;
        fn DisconnectNamedPipe(pipe: Handle) -> i32;
        fn ReadFile(
            file: Handle,
            buffer: *mut u8,
            bytes: u32,
            read: *mut u32,
            overlapped: *mut std::ffi::c_void,
        ) -> i32;
        fn WriteFile(
            file: Handle,
            buffer: *const u8,
            bytes: u32,
            written: *mut u32,
            overlapped: *mut std::ffi::c_void,
        ) -> i32;
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut std::ffi::c_void,
            creation: u32,
            flags: u32,
            template: Handle,
        ) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetLastError() -> u32;
    }

    fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text).encode_wide().chain(Some(0)).collect()
    }

    fn pipe_name() -> String {
        let user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "user".into());
        let user: String = user
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        format!(r"\\.\pipe\kubeterm-{user}")
    }

    fn invalid(handle: Handle) -> bool {
        handle == (-1isize as Handle)
    }

    pub fn forward(message: &str) -> bool {
        let name = wide(&pipe_name());
        unsafe {
            let handle = CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                0,
                ptr::null_mut(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            );
            if invalid(handle) {
                return false;
            }
            let bytes = message.as_bytes();
            let mut written = 0u32;
            let ok = WriteFile(
                handle,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut written,
                ptr::null_mut(),
            );
            CloseHandle(handle);
            ok != 0 && written as usize == bytes.len()
        }
    }

    pub fn start_server<F: Fn(String) + Send + 'static>(on_message: F) {
        let name = pipe_name();
        let _ = std::thread::Builder::new()
            .name("kubeterm-ipc".into())
            .spawn(move || {
                let wide_name = wide(&name);
                loop {
                    let pipe = unsafe {
                        CreateNamedPipeW(
                            wide_name.as_ptr(),
                            PIPE_ACCESS_INBOUND,
                            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                            PIPE_UNLIMITED_INSTANCES,
                            4096,
                            4096,
                            0,
                            ptr::null_mut(),
                        )
                    };
                    if invalid(pipe) {
                        eprintln!(
                            "kubeterm: could not create the instance pipe: {}",
                            io::Error::last_os_error()
                        );
                        return;
                    }
                    let connected = unsafe { ConnectNamedPipe(pipe, ptr::null_mut()) };
                    // ERROR_PIPE_CONNECTED (183) means the client connected between
                    // CreateNamedPipe and ConnectNamedPipe; that is still a client.
                    let connected = connected != 0 || unsafe { GetLastError() } == 183;
                    if connected {
                        let mut buffer = [0u8; 1024];
                        let mut read = 0u32;
                        let ok = unsafe {
                            ReadFile(
                                pipe,
                                buffer.as_mut_ptr(),
                                buffer.len() as u32,
                                &mut read,
                                ptr::null_mut(),
                            )
                        };
                        if ok != 0 && read > 0 {
                            let message = String::from_utf8_lossy(&buffer[..read as usize])
                                .trim()
                                .to_string();
                            on_message(message);
                        }
                        unsafe { DisconnectNamedPipe(pipe) };
                    }
                    unsafe { CloseHandle(pipe) };
                }
            });
    }
}

#[cfg(windows)]
pub use platform::{forward, start_server};

#[cfg(not(windows))]
pub fn forward(_message: &str) -> bool {
    false
}

#[cfg(not(windows))]
pub fn start_server<F: Fn(String) + Send + 'static>(_on_message: F) {}
