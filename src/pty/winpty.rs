//! The winpty client: the only PTY that works on a Windows Server 2016 host.
//!
//! `winpty.dll` is resolved at run time (a missing DLL is an error, not a crash at
//! start-up). The two handles are named pipes, one per direction; `read` polls them
//! with `PeekNamedPipe` because winpty does not close conout when the child exits --
//! reading to EOF hangs forever (spike P2).
//!
//! This is the code that ran on the target machine in spike P2, with the probe's
//! scaffolding removed.

use std::ffi::{c_void, OsStr};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, Instant};

use super::Pty;

type Handle = *mut c_void;
type ErrorPtr = *mut *mut c_void;

/// Pass the child's console colours through as SGR escapes instead of flattening output.
const WINPTY_FLAG_COLOR_ESCAPES: u64 = 0x4;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const OPEN_EXISTING: u32 = 3;
const INFINITE: u32 = 0xFFFF_FFFF;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> Handle;
    fn GetProcAddress(module: Handle, name: *const u8) -> *mut c_void;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *mut c_void,
        creation: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn ReadFile(
        handle: Handle,
        buffer: *mut u8,
        len: u32,
        read: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn WriteFile(
        handle: Handle,
        buffer: *const u8,
        len: u32,
        written: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn PeekNamedPipe(
        handle: Handle,
        buffer: *mut u8,
        len: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
    fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    fn TerminateProcess(process: Handle, code: u32) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetLastError() -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

fn last_error(what: &str) -> io::Error {
    let code = unsafe { GetLastError() };
    io::Error::other(format!("{what}: windows error {code}"))
}

struct Api {
    config_new: unsafe extern "system" fn(u64, ErrorPtr) -> *mut c_void,
    config_set_size: unsafe extern "system" fn(*mut c_void, i32, i32),
    open: unsafe extern "system" fn(*mut c_void, ErrorPtr) -> *mut c_void,
    conin_name: unsafe extern "system" fn(*mut c_void) -> *const u16,
    conout_name: unsafe extern "system" fn(*mut c_void) -> *const u16,
    spawn_config_new: unsafe extern "system" fn(
        u64,
        *const u16,
        *const u16,
        *const u16,
        *const u16,
        ErrorPtr,
    ) -> *mut c_void,
    spawn: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *mut Handle,
        *mut Handle,
        *mut u32,
        ErrorPtr,
    ) -> i32,
    set_size: unsafe extern "system" fn(*mut c_void, i32, i32, ErrorPtr) -> i32,
    free: unsafe extern "system" fn(*mut c_void),
    error_code: unsafe extern "system" fn(*mut c_void) -> u32,
    error_msg: unsafe extern "system" fn(*mut c_void) -> *const u16,
    error_free: unsafe extern "system" fn(*mut c_void),
}

impl Api {
    fn load(dll_path: &str) -> io::Result<Api> {
        let module = unsafe { LoadLibraryW(wide(dll_path).as_ptr()) };
        if module.is_null() {
            return Err(last_error(&format!("loading {dll_path}")));
        }
        macro_rules! resolve {
            ($name:literal) => {{
                let mut name = $name.to_owned();
                name.push('\0');
                let proc = unsafe { GetProcAddress(module, name.as_ptr()) };
                if proc.is_null() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("winpty.dll has no {}", $name),
                    ));
                }
                unsafe { std::mem::transmute(proc) }
            }};
        }
        Ok(Api {
            config_new: resolve!("winpty_config_new"),
            config_set_size: resolve!("winpty_config_set_initial_size"),
            open: resolve!("winpty_open"),
            conin_name: resolve!("winpty_conin_name"),
            conout_name: resolve!("winpty_conout_name"),
            spawn_config_new: resolve!("winpty_spawn_config_new"),
            spawn: resolve!("winpty_spawn"),
            set_size: resolve!("winpty_set_size"),
            free: resolve!("winpty_free"),
            error_code: resolve!("winpty_error_code"),
            error_msg: resolve!("winpty_error_msg"),
            error_free: resolve!("winpty_error_free"),
        })
    }
}

pub struct WinPty {
    api: Api,
    pty: *mut c_void,
    conin: Handle,
    conout: Handle,
    process: Handle,
    cols: i32,
    rows: i32,
}

/// Quotes one argument the way `CommandLineToArgvW` / MSVC CRT parses it back.
fn quote_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..backslashes * 2 + 1 {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..backslashes * 2 {
        out.push('\\');
    }
    out.push('"');
    out
}

impl WinPty {
    pub fn spawn(
        dll_path: &str,
        program: &str,
        args: &[&str],
        cwd: Option<&str>,
        env: &[(String, String)],
        cols: i32,
        rows: i32,
    ) -> io::Result<WinPty> {
        let api = Api::load(dll_path)?;
        let mut err: *mut c_void = std::ptr::null_mut();

        let config = unsafe { (api.config_new)(WINPTY_FLAG_COLOR_ESCAPES, &mut err) };
        if config.is_null() {
            return Err(winpty_error(&api, err, "winpty_config_new"));
        }
        unsafe { (api.config_set_size)(config, cols, rows) };
        let pty = unsafe { (api.open)(config, &mut err) };
        if pty.is_null() {
            return Err(winpty_error(&api, err, "winpty_open"));
        }

        // Every argument must be quoted with the Windows command-line rules: the
        // log follower passes a whole shell script (with spaces and quotes) after
        // `sh -c`, and an unquoted script was split into many argv entries so the
        // shell exited before printing anything.
        let mut command_line = quote_arg(program);
        for arg in args {
            command_line.push(' ');
            command_line.push_str(&quote_arg(arg));
        }
        let env_block = environment_block(env);
        let spawn_config = unsafe {
            (api.spawn_config_new)(
                0,
                wide(program).as_ptr(),
                wide(&command_line).as_ptr(),
                cwd.map(wide)
                    .as_ref()
                    .map_or(std::ptr::null(), |w| w.as_ptr()),
                if env_block.is_empty() {
                    std::ptr::null()
                } else {
                    env_block.as_ptr()
                },
                &mut err,
            )
        };
        if spawn_config.is_null() {
            return Err(winpty_error(&api, err, "winpty_spawn_config_new"));
        }
        let mut process = std::ptr::null_mut();
        let mut thread = std::ptr::null_mut();
        let mut create_error = 0u32;
        let spawned = unsafe {
            (api.spawn)(
                pty,
                spawn_config,
                &mut process,
                &mut thread,
                &mut create_error,
                &mut err,
            )
        };
        if spawned == 0 {
            return Err(winpty_error(&api, err, "winpty_spawn"));
        }
        unsafe { CloseHandle(thread) };

        let conin_name = unsafe { c_string((api.conin_name)(pty)) };
        let conout_name = unsafe { c_string((api.conout_name)(pty)) };
        let conin = unsafe { open_pipe(&conin_name, GENERIC_WRITE) }?;
        let conout = unsafe { open_pipe(&conout_name, GENERIC_READ) }?;

        Ok(WinPty {
            api,
            pty,
            conin,
            conout,
            process,
            cols,
            rows,
        })
    }

    fn available(&self) -> u32 {
        let mut available = 0u32;
        let ok = unsafe {
            PeekNamedPipe(
                self.conout,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            0
        } else {
            available
        }
    }

    fn try_wait(&self) -> Option<u32> {
        if unsafe { WaitForSingleObject(self.process, 0) } != 0 {
            return None;
        }
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.process, &mut code) };
        Some(code)
    }
}

// The handles belong to one session thread and are never shared; the raw pointers
// only make that Send impl non-automatic.
unsafe impl Send for WinPty {}

impl Pty for WinPty {
    fn read(&mut self, buf: &mut [u8], wait: Duration) -> io::Result<usize> {
        // Poll: winpty keeps conout open after the child exits, so a blocking read
        // never returns; `alive` is the end-of-stream signal instead (spike P2).
        let deadline = Instant::now() + wait;
        loop {
            let available = self.available();
            if available > 0 {
                let mut read = 0u32;
                let len = available.min(buf.len() as u32);
                let ok = unsafe {
                    ReadFile(
                        self.conout,
                        buf.as_mut_ptr(),
                        len,
                        &mut read,
                        std::ptr::null_mut(),
                    )
                };
                if ok != 0 && read > 0 {
                    return Ok(read as usize);
                }
            }
            if Instant::now() >= deadline {
                return Ok(0);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                self.conin,
                data.as_ptr(),
                data.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(last_error("WriteFile on conin"));
        }
        Ok(())
    }

    fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        self.cols = cols as i32;
        self.rows = rows as i32;
        let mut err: *mut c_void = std::ptr::null_mut();
        let ok = unsafe { (self.api.set_size)(self.pty, self.cols, self.rows, &mut err) };
        if ok == 0 {
            return Err(winpty_error(&self.api, err, "winpty_set_size"));
        }
        Ok(())
    }

    fn kill(&mut self) {
        unsafe {
            TerminateProcess(self.process, 1);
            WaitForSingleObject(self.process, 2000);
        }
    }

    fn alive(&mut self) -> bool {
        self.try_wait().is_none()
    }
}

impl Drop for WinPty {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.conin);
            CloseHandle(self.conout);
            CloseHandle(self.process);
            (self.api.free)(self.pty);
        }
    }
}

unsafe fn open_pipe(name: &str, access: u32) -> io::Result<Handle> {
    let handle = unsafe {
        CreateFileW(
            wide(name).as_ptr(),
            access,
            0,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle as isize == -1 {
        return Err(last_error(&format!("opening pipe {name}")));
    }
    Ok(handle)
}

unsafe fn c_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0;
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

fn winpty_error(api: &Api, err: *mut c_void, call: &str) -> io::Error {
    if err.is_null() {
        return io::Error::other(format!("{call} failed"));
    }
    let code = unsafe { (api.error_code)(err) };
    let message = unsafe { c_string((api.error_msg)(err)) };
    unsafe { (api.error_free)(err) };
    io::Error::other(format!("{call}: {message} (code {code})"))
}

/// `K=V\0K=V\0\0`, UTF-16, as `CreateProcess` wants it.
///
/// The block replaces the child's environment, so it starts from the parent's: a
/// block holding only KUBECONFIG takes away SystemRoot and PATH and the child exits
/// without doing anything (spike P2).
fn environment_block(overrides: &[(String, String)]) -> Vec<u16> {
    let mut merged: Vec<(String, String)> = std::env::vars()
        .filter(|(key, _)| {
            !overrides
                .iter()
                .any(|(other, _)| other.eq_ignore_ascii_case(key))
        })
        .collect();
    merged.extend(overrides.iter().cloned());
    let mut block = Vec::new();
    for (key, value) in merged {
        block.extend(OsStr::new(&format!("{key}={value}")).encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

// Silence "field is never read" for the fields the session does not query yet.
const _: fn(&WinPty) -> (i32, i32) = |pty| (pty.cols, pty.rows);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_with_spaces_and_quotes_are_quoted() {
        assert_eq!(quote_arg("sh"), "\"sh\"");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(quote_arg("C:\\a b\\"), "\"C:\\a b\\\\\"");
    }
}
