//! Runs on the Windows Server only. It answers one question: does winpty hand a child
//! a real TTY, with our environment injected, on a machine that has no ConPTY?
//!
//! Two halves in one binary:
//!
//!   `winpty_probe.exe`               -- starts itself inside a winpty session and prints
//!                                       what came out of the pipe;
//!   `winpty_probe.exe --tty-check`   -- the child: asks Windows whether its stdin is a
//!                                       console, prints the size, its KUBECONFIG and a
//!                                       CJK string.
//!
//! Build: `cargo build --release --bin winpty_probe`. Run next to `winpty.dll`,
//! `winpty-agent.exe` and `busybox.exe`.

// The probe exercises a fraction of the session surface the client will use.
#![allow(dead_code)]

#[cfg(windows)]
#[path = "../winpty.rs"]
mod winpty;

#[cfg(windows)]
mod windows_side {
    #![allow(dead_code)]

    use std::ffi::c_void;

    type Handle = *mut c_void;

    const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6;
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;

    #[repr(C)]
    struct Coord {
        x: i16,
        y: i16,
    }

    #[repr(C)]
    struct SmallRect {
        left: i16,
        top: i16,
        right: i16,
        bottom: i16,
    }

    // wincon.h order: size, cursor, attributes, window, maximum window size.
    #[repr(C)]
    struct ConsoleScreenBufferInfo {
        size: Coord,
        cursor: Coord,
        attributes: u16,
        window: SmallRect,
        maximum_window_size: Coord,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleMode(handle: Handle, mode: *mut u32) -> i32;
        fn GetConsoleScreenBufferInfo(handle: Handle, info: *mut ConsoleScreenBufferInfo) -> i32;
        fn GetStdHandle(which: u32) -> Handle;
    }

    /// The child's report. `kubectl` decides whether it can allocate a TTY with exactly
    /// this question (`GetConsoleMode` on stdin), so this is the same test it applies.
    pub fn tty_report() -> String {
        let mut mode = 0u32;
        let stdin_is_console =
            unsafe { GetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), &mut mode) } != 0;
        let mut info = ConsoleScreenBufferInfo {
            size: Coord { x: 0, y: 0 },
            cursor: Coord { x: 0, y: 0 },
            attributes: 0,
            window: SmallRect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            maximum_window_size: Coord { x: 0, y: 0 },
        };
        let have_info =
            unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) } != 0;
        let size = if have_info {
            let cols = info.window.right - info.window.left + 1;
            let rows = info.window.bottom - info.window.top + 1;
            format!("{cols}x{rows}")
        } else {
            "unknown".to_string()
        };
        let kubeconfig = std::env::var("KUBECONFIG").unwrap_or_else(|_| "<unset>".to_string());
        format!(
            "stdin_is_console={stdin_is_console} mode=0x{mode:04x} size={size} kubeconfig={kubeconfig}\n\
             colors=\x1b[32mgreen\x1b[0m cn=中文\n"
        )
    }
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--tty-check") {
        let report = windows_side::tty_report();
        print!("{report}");
        // The pipe back to the parent is exactly what is under test, so the child also
        // leaves its report on disk: if this file exists the child ran, and it says
        // whether winpty gave it a console even when the pipe delivers nothing.
        if let Ok(path) = std::env::var("KUBETERM_PROBE_OUT") {
            let _ = std::fs::write(path, &report);
        }
        // winpty's agent converts the hidden console's screen into escape sequences on
        // its own cadence; a child that prints and exits in the same millisecond leaves
        // the last frame unflushed. Real sessions keep producing output, so this only
        // matters for the probe -- but without the pause the pipe looks empty.
        std::thread::sleep(std::time::Duration::from_secs(1));
        return;
    }

    let dll = args
        .first()
        .cloned()
        .unwrap_or_else(|| "winpty.dll".to_string());
    let exe = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "winpty_probe.exe".to_string());
    match winpty::is_tty_probe(&dll, &exe) {
        Ok(report) => println!("{report}"),
        Err(error) => {
            eprintln!("winpty probe failed: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    println!(
        "winpty_probe is a Windows-only probe: it needs winpty.dll and a Server 2016 host.\n\
         Run it there, next to winpty.dll, winpty-agent.exe and busybox.exe."
    );
}
