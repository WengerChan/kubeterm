//! One trait for "a terminal transport", two backends behind it.
//!
//! Server 2016 has no ConPTY, so winpty is the backend the product ships with; it
//! works on every Windows version, so 2019+ uses it too for now. A ConPTY backend
//! can be added later without touching anything above this seam.
//!
//! The trait is deliberately small: bytes in, bytes out, size, and lifecycle. The
//! terminal model (`term`) and the session (`session`) never learn which backend
//! they have.

use std::io;
use std::time::Duration;

#[cfg(windows)]
mod winpty;

#[cfg(windows)]
pub use winpty::WinPty;

/// What a session needs from its terminal transport.
pub trait Pty: Send {
    /// Returns whatever arrived within `wait`, or 0 when nothing did. Zero is not end
    /// of stream here: winpty does not report end of stream at all, so the session
    /// asks `alive` instead.
    fn read(&mut self, buf: &mut [u8], wait: Duration) -> io::Result<usize>;
    /// Writes user input; partial writes are not a thing for a pty.
    fn write(&mut self, data: &[u8]) -> io::Result<()>;
    fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()>;
    /// Asks the child to end, then makes sure it does.
    fn kill(&mut self);
    /// Whether the child is still running.
    fn alive(&mut self) -> bool;
}

/// Messages the UI sends to the thread that owns the pty.
pub enum Control {
    Write(Vec<u8>),
    Resize(u16, u16),
    Kill,
}

/// A running shell, as a session sees it.
pub struct Shell {
    pub pty: Box<dyn Pty>,
}

/// Opens a shell. `program` is the shell executable, `args` its arguments, `env`
/// the variables layered over the parent's, and `cwd` the working directory.
pub fn spawn(
    program: &str,
    args: &[&str],
    cwd: Option<&str>,
    env: &[(String, String)],
    cols: u16,
    rows: u16,
    winpty_dll: &str,
) -> io::Result<Shell> {
    #[cfg(windows)]
    {
        let pty = WinPty::spawn(
            winpty_dll,
            program,
            args,
            cwd,
            env,
            cols as i32,
            rows as i32,
        )?;
        Ok(Shell { pty: Box::new(pty) })
    }
    #[cfg(not(windows))]
    {
        let _ = (program, args, cwd, env, cols, rows, winpty_dll);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "kubeterm runs its sessions on Windows; this build has no pty",
        ))
    }
}
