#![cfg(windows)]

//! A minimal winpty client, isolated behind `#[cfg(windows)]`.
//!
//! Server 2016 has no ConPTY, and every modern stack assumes it does: `alacritty_terminal`
//! only spawns a pty through ConPTY, `node-pty` dropped winpty. winpty (MIT) is the one
//! library that still produces a real TTY on pre-1809 Windows, and it is what this module
//! wraps. It is the only part of the spike that cannot be exercised on the machine the
//! rest was written on, so it is kept small and deliberately boring:
//!
//!   load `winpty.dll` at run time (a missing DLL is an error, not a crash at start-up),
//!   open a session, spawn a child with an environment block, hand back two pipes,
//!   resize, wait, close.
//!
//! The two pipes are the same shape the term module wants: `conout` is the byte stream
//! the VT parser consumes, `conin` is where encoded key sequences go. That is the whole
//! seam, which is why the renderer never learns whether it is on ConPTY or winpty.

use std::ffi::{OsStr, c_void};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};

type Handle = *mut c_void;
type ErrorPtr = *mut *mut c_void;

/// Pass the child's console colours through as SGR escapes instead of stripping them.
/// Without this winpty flattens output to plain text and the renderer has no colours.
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
    fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
    fn PeekNamedPipe(
        handle: Handle,
        buffer: *mut u8,
        len: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetLastError() -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

fn last_error(what: &str) -> io::Error {
    let code = unsafe { GetLastError() };
    io::Error::new(
        io::ErrorKind::Other,
        format!("{what}: windows error {code}"),
    )
}

/// The winpty entry points, resolved once from `winpty.dll`.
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
        // One macro per entry point keeps the names visible and the types checked at
        // the single place they are used.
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

/// One live winpty session: a child process, and the two pipes attached to it.
pub struct WinPty {
    api: Api,
    pty: *mut c_void,
    conin: Handle,
    conout: Handle,
    process: Handle,
    cols: i32,
    rows: i32,
}

impl WinPty {
    /// Opens a session and spawns `program` with `args`, `cwd` and `env`.
    ///
    /// `env` is a list of pairs; pass an empty slice to inherit the parent's block.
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

        // The command line Windows will parse, and the program it names. Quoting the
        // path handles the spaces in "C:\Program Files\...".
        let command_line = std::iter::once(format!("\"{program}\""))
            .chain(args.iter().map(|arg| format!(" {arg}")))
            .collect::<String>();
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

        // winpty hands out named pipes, not handles: open them the way mintty does.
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

    /// The byte stream the child produces: feed it to the VT parser unchanged.
    pub fn reader(&self) -> impl Read + '_ {
        // The handle is owned by `WinPty`; the adapter must not close it, so the
        // stream borrows a *copy* of the raw handle and `Drop` is skipped.
        BorrowedHandle {
            handle: self.conout,
        }
    }

    /// Where encoded key sequences go.
    pub fn writer(&self) -> impl Write + '_ {
        BorrowedHandle { handle: self.conin }
    }

    pub fn resize(&mut self, cols: i32, rows: i32) -> io::Result<()> {
        let mut err: *mut c_void = std::ptr::null_mut();
        let ok = unsafe { (self.api.set_size)(self.pty, cols, rows, &mut err) };
        if ok == 0 {
            return Err(winpty_error(&self.api, err, "winpty_set_size"));
        }
        self.cols = cols;
        self.rows = rows;
        Ok(())
    }

    pub fn size(&self) -> (i32, i32) {
        (self.cols, self.rows)
    }

    /// Bytes waiting in the conout pipe. Reading only when this is non-zero is what
    /// keeps the probe from blocking forever: winpty's pipe does not reach EOF just
    /// because the child exited, so a plain `read` would hang with no output.
    pub fn available(&self) -> io::Result<u32> {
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
            return Err(last_error("PeekNamedPipe on conout"));
        }
        Ok(available)
    }

    /// Reads what `available` promised, without blocking.
    pub fn read_available(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut read = 0u32;
        let len = buffer.len().min(self.available()? as usize) as u32;
        if len == 0 {
            return Ok(0);
        }
        let ok = unsafe {
            ReadFile(
                self.conout,
                buffer.as_mut_ptr(),
                len,
                &mut read,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(last_error("ReadFile on conout"));
        }
        Ok(read as usize)
    }

    /// The exit code if the child has already ended.
    pub fn try_wait(&self) -> Option<u32> {
        if unsafe { WaitForSingleObject(self.process, 0) } != 0 {
            return None;
        }
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.process, &mut code) };
        Some(code)
    }

    /// Waits for the child and returns its exit code. `None` on timeout.
    pub fn wait(&self, millis: u32) -> Option<u32> {
        let millis = if millis == 0 { INFINITE } else { millis };
        if unsafe { WaitForSingleObject(self.process, millis) } != 0 {
            return None;
        }
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.process, &mut code) };
        Some(code)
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

/// A handle borrowed from `WinPty`, which owns it. `WinPty` itself is dropped after
/// the streams, so this is only used inside a scope that holds the `WinPty` alive.
struct BorrowedHandle {
    handle: Handle,
}

impl Read for BorrowedHandle {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(
                self.handle,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut read,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(last_error("ReadFile on conout"));
        }
        Ok(read as usize)
    }
}

impl Write for BorrowedHandle {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                self.handle,
                buffer.as_ptr(),
                buffer.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(last_error("WriteFile on conin"));
        }
        Ok(written as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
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
    // INVALID_HANDLE_VALUE is all ones.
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
        return io::Error::new(io::ErrorKind::Other, format!("{call} failed"));
    }
    let code = unsafe { (api.error_code)(err) };
    let message = unsafe { c_string((api.error_msg)(err)) };
    unsafe { (api.error_free)(err) };
    io::Error::new(
        io::ErrorKind::Other,
        format!("{call}: {message} (code {code})"),
    )
}

/// `K=V\0K=V\0\0`, UTF-16, as `CreateProcess` wants it.
///
/// The block *replaces* the child's environment, it does not merge into it, so it must
/// start from the parent's. A block holding only KUBECONFIG takes away SystemRoot and
/// PATH, and a console host started without them misbehaves -- the child exits without
/// printing anything.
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

/// Proves a PTY-backed child really is a TTY: `kubectl exec -it` refuses to run
/// without one, so this is the check that matters for the product.
///
/// It starts `exe` with `--tty-check` inside the session, injects a KUBECONFIG the
/// child can read back, and returns whatever the child printed.
///
/// Reading polls the pipe instead of waiting for EOF: winpty does not close conout
/// when the child exits, so `read` to EOF hangs forever with the window open and
/// nothing printed -- the first version of this probe did exactly that.
pub fn is_tty_probe(dll_path: &str, exe: &str) -> io::Result<String> {
    // The child leaves its report here as well as on the pipe: a missing file means it
    // never ran, a file means it ran and the pipe is the problem.
    let report_path = std::env::temp_dir().join("kubeterm-tty-check.txt");
    let _ = std::fs::remove_file(&report_path);
    let pty = WinPty::spawn(
        dll_path,
        exe,
        &["--tty-check"],
        None,
        &[
            (
                "KUBECONFIG".into(),
                r"C:\kubeterm\clusters\prod\kubeconfig.yaml".into(),
            ),
            (
                "KUBETERM_PROBE_OUT".into(),
                report_path.to_string_lossy().into_owned(),
            ),
        ],
        100,
        30,
    )?;
    let started = std::time::Instant::now();
    let mut buffer = vec![0u8; 4096];
    let mut out = Vec::new();
    let mut code = None;
    let mut quiet_since = started;

    loop {
        if code.is_none() {
            code = pty.try_wait();
        }
        match pty.read_available(&mut buffer) {
            Ok(0) => {}
            Ok(n) => {
                out.extend_from_slice(&buffer[..n]);
                print!("{}", String::from_utf8_lossy(&buffer[..n]));
                quiet_since = std::time::Instant::now();
            }
            Err(error) => {
                eprintln!("read from conout failed: {error}");
                break;
            }
        }
        // Ended, and nothing new for a moment: the rest of the drain is over.
        if code.is_some() && quiet_since.elapsed() > std::time::Duration::from_millis(150) {
            break;
        }
        if started.elapsed() > std::time::Duration::from_secs(15) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let text = String::from_utf8_lossy(&out).to_string();
    let on_disk =
        std::fs::read_to_string(&report_path).unwrap_or_else(|_| "<no report file>".into());
    Ok(format!(
        "exit={code:?}\n--- through the winpty pipe ---\n{text}\n--- written by the child ---\n{on_disk}"
    ))
}

// `FromRawHandle` is imported so the adapter above can be replaced by `File` if a
// future winpty build hands out real handles instead of pipe names.
const _: fn(RawHandle) -> std::fs::File =
    |handle| unsafe { std::fs::File::from_raw_handle(handle) };
