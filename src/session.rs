//! One open session: a pty, a terminal model, and the thread that moves bytes
//! between them.
//!
//! The trait is the seam: `pty` hides winpty/ConPTY, `term` hides escape sequences.
//! A session owns both and exposes only what a tab needs: feed it user input, drain
//! its output, resize it, close it.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::config;
use crate::logs;
use crate::pty::{self, Control, Pty};
use crate::term::{CellData, Terminal};

/// What a tab shows in its title and status bar (design D16).
#[derive(Debug, Clone)]
pub struct Identity {
    pub name: String,
    pub context: Option<String>,
    pub namespace: Option<String>,
    pub kubectl: Option<String>,
    /// Tab colour bar from connection.toml (`#rrggbb` or a basic colour name).
    pub color: Option<String>,
}

impl Identity {
    pub fn local() -> Identity {
        Identity {
            name: "local".into(),
            context: None,
            namespace: None,
            kubectl: None,
            color: None,
        }
    }

    /// Tab title = connection name + namespace (design D16).
    #[allow(dead_code)]
    pub fn tab_label(&self) -> String {
        match self.namespace.as_deref() {
            Some(namespace) => format!("{} · {namespace}", self.name),
            None => self.name.clone(),
        }
    }

    /// Pane status bar: connection · context · namespace · kubectl version (D16).
    #[allow(dead_code)]
    pub fn status_line(&self) -> String {
        let mut parts = vec![self.name.clone()];
        if let Some(context) = &self.context {
            parts.push(format!("ctx={context}"));
        }
        if let Some(namespace) = &self.namespace {
            parts.push(format!("ns={namespace}"));
        }
        if let Some(kubectl) = &self.kubectl {
            parts.push(format!("kubectl {kubectl}"));
        }
        parts.join(" · ")
    }
}

pub struct Session {
    pub identity: Identity,
    pub terminal: Terminal,
    pub cols: usize,
    pub rows: usize,
    control: Sender<Control>,
    output: Receiver<Vec<u8>>,
    alive: Receiver<()>,
    /// Latched once the io thread has reported the process gone. `alive` must
    /// stay false after the message has been consumed once.
    dead: bool,
}

impl Session {
    /// A shell with no cluster: the local tab.
    pub fn local(cols: usize, rows: usize) -> io::Result<Session> {
        let busybox = config::busybox();
        let home = config::home();
        Self::spawn(
            Identity::local(),
            &busybox,
            &["sh", "-i"],
            {
                let kubectl = config::kubectl_for(None);
                config::session_env(None, Some(&kubectl))
            },
            home.as_deref(),
            cols,
            rows,
        )
    }

    /// A cluster tab: a shell whose KUBECONFIG pins this connection's context and
    /// namespace (design D19). The shell is the bundled BusyBox (design D4).
    pub fn connection(
        connection: &config::Connection,
        cols: usize,
        rows: usize,
    ) -> io::Result<Session> {
        let derived = config::derive_kubeconfig(connection)?;
        let (context, namespace) = config::kubeconfig_context_namespace(connection);
        let kubectl_path = config::kubectl_for(connection.file.kubectl.as_deref());
        let kubectl =
            config::kubectl_version(&kubectl_path).or_else(|| connection.file.kubectl.clone());
        let identity = Identity {
            name: connection.file.name.clone(),
            context,
            namespace: namespace.or_else(|| Some("default".into())),
            kubectl,
            color: connection.file.color.clone(),
        };
        let mut env = config::session_env(Some(&derived), Some(&kubectl_path));
        // Design prompt prefix: a diamond marker + the pinned context/namespace in
        // accent_prompt (#58A6FF), then the working directory in the default colour.
        // BusyBox ash expands $PWD in PS1 (it does not understand \w); the colour
        // is a literal ESC sequence in the environment value.
        let context_text = identity
            .context
            .clone()
            .unwrap_or_else(|| identity.name.clone());
        let namespace_text = identity.namespace.clone().unwrap_or_default();
        env.push((
            "PS1".to_string(),
            format!("\x1b[38;2;88;166;255m◆ {context_text} ({namespace_text})\x1b[0m $PWD # "),
        ));
        let busybox = config::busybox();
        let home = config::home();
        Self::spawn(
            identity,
            &busybox,
            &["sh", "-i"],
            env,
            home.as_deref(),
            cols,
            rows,
        )
    }

    fn spawn(
        identity: Identity,
        program: &PathBuf,
        args: &[&str],
        env: Vec<(String, String)>,
        cwd: Option<&str>,
        cols: usize,
        rows: usize,
    ) -> io::Result<Session> {
        let dll = config::winpty_dll();
        let shell = pty::spawn(
            &program.to_string_lossy(),
            args,
            cwd,
            &env,
            cols as u16,
            rows as u16,
            &dll.to_string_lossy(),
        )?;
        let (control, control_rx) = channel::<Control>();
        let (output, output_rx) = channel::<Vec<u8>>();
        let (replies, replies_rx) = channel::<Vec<u8>>();
        let (alive_tx, alive_rx) = channel::<()>();
        let terminal = Terminal::new(cols, rows, replies);
        thread::Builder::new()
            .name("kubeterm-pty".into())
            .spawn(move || io_loop(shell.pty, control_rx, replies_rx, output, alive_tx))
            .map_err(io::Error::other)?;
        Ok(Session {
            identity,
            terminal,
            cols,
            rows,
            control,
            output: output_rx,
            alive: alive_rx,
            dead: false,
        })
    }

    /// A log pane (design D12): follows one pod and its workload's selector, so a
    /// rolling update keeps the stream going. It is a session like any other -- the
    /// follower is a shell loop, so it renders and scrolls like a terminal.
    pub fn logs(
        connection: &config::Connection,
        namespace: &str,
        pod: &str,
        container: Option<&str>,
        cols: usize,
        rows: usize,
    ) -> io::Result<Session> {
        let derived = config::derive_kubeconfig(connection)?;
        let kubectl = config::kubectl_for(connection.file.kubectl.as_deref());
        let env = config::session_env(Some(&derived), Some(&kubectl));
        // Blocking on two kubectl calls (pod, owner) is acceptable when a log pane is
        // opened; it is not in the paint path.
        let selector = logs::resolve_selector(&kubectl, &env, namespace, pod)
            .ok()
            .flatten();
        let script = format!(
            "chcp.com 65001 >/dev/null 2>&1; {}",
            logs::follow_script(
                &kubectl.to_string_lossy(),
                namespace,
                selector.as_deref(),
                pod,
                container,
            )
        );
        let (context, _) = config::kubeconfig_context_namespace(connection);
        let kubectl_version =
            config::kubectl_version(&kubectl).or_else(|| connection.file.kubectl.clone());
        let identity = Identity {
            name: format!("logs:{}", pod),
            context,
            namespace: Some(namespace.to_string()),
            kubectl: kubectl_version,
            color: connection.file.color.clone(),
        };
        let busybox = config::busybox();
        let home = config::home();
        Self::spawn(
            identity,
            &busybox,
            &["sh", "-c", &script],
            env,
            home.as_deref(),
            cols,
            rows,
        )
    }

    /// Feeds all pending pty output into the terminal. Returns true if anything
    /// arrived (the caller then repaints).
    pub fn pump(&mut self) -> bool {
        let mut got = false;
        while let Ok(bytes) = self.output.try_recv() {
            self.terminal.feed(&bytes);
            got = true;
        }
        got
    }

    /// Scrolls the view through the scrollback (positive = back in time).
    pub fn scroll(&mut self, lines: isize) {
        self.terminal.scroll(lines);
    }

    pub fn write(&self, bytes: &[u8]) {
        let _ = self.control.send(Control::Write(bytes.to_vec()));
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.terminal.resize(cols, rows);
        let _ = self.control.send(Control::Resize(cols as u16, rows as u16));
    }

    /// True while the child process (and its io thread) is still running.
    ///
    /// The io thread sends one `()` when the shell exits. That message is latched:
    /// after the first read `alive` stays false, otherwise the second call would
    /// see the disconnected channel as an error and claim the dead shell is alive
    /// again.
    pub fn alive(&mut self) -> bool {
        if self.dead {
            return false;
        }
        match self.alive.try_recv() {
            Ok(()) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.dead = true;
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
        }
    }

    pub fn kill(&self) {
        let _ = self.control.send(Control::Kill);
    }

    /// The visible screen, for the canvas.
    pub fn snapshot(&self, out: &mut Vec<Vec<CellData>>) {
        self.terminal.snapshot(out);
    }
}

/// Owns the pty for its whole life. Reads and writes are both here so no lock is
/// needed and a blocked read can never starve a keystroke.
fn io_loop(
    mut shell: Box<dyn Pty>,
    control: Receiver<Control>,
    replies: Receiver<Vec<u8>>,
    output: Sender<Vec<u8>>,
    alive: Sender<()>,
) {
    let mut buffer = vec![0u8; 8192];
    // A divider/window drag emits a resize per frame. Coalesce them and call the
    // backend at most every 40 ms: winpty repaints its console on every set_size,
    // and a burst of them duplicates old output in the terminal grid.
    let mut pending_resize: Option<(u16, u16)> = None;
    let mut last_resize: Option<Instant> = None;
    loop {
        while let Ok(message) = control.try_recv() {
            match message {
                Control::Write(bytes) => {
                    let _ = shell.write(&bytes);
                }
                Control::Resize(cols, rows) => {
                    pending_resize = Some((cols, rows));
                }
                Control::Kill => {
                    shell.kill();
                    let _ = alive.send(());
                    return;
                }
            }
        }
        if let Some((cols, rows)) = pending_resize {
            let due = last_resize
                .map(|at| at.elapsed() >= Duration::from_millis(40))
                .unwrap_or(true);
            if due {
                let _ = shell.resize(cols, rows);
                last_resize = Some(Instant::now());
                pending_resize = None;
            }
        }
        while let Ok(reply) = replies.try_recv() {
            let _ = shell.write(&reply);
        }
        match shell.read(&mut buffer, Duration::from_millis(4)) {
            Ok(n) if n > 0 => {
                if output.send(buffer[..n].to_vec()).is_err() {
                    return;
                }
            }
            Ok(_) => {}
            Err(_) => {
                let _ = alive.send(());
                return;
            }
        }
        if !shell.alive() {
            let _ = alive.send(());
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_formats_tab_label_and_status_line() {
        let identity = Identity {
            name: "demo".into(),
            context: Some("prod".into()),
            namespace: Some("kube-system".into()),
            kubectl: Some("1.34.2".into()),
            color: Some("#ff0000".into()),
        };
        assert_eq!(identity.tab_label(), "demo · kube-system");
        assert_eq!(
            identity.status_line(),
            "demo · ctx=prod · ns=kube-system · kubectl 1.34.2"
        );
        assert_eq!(Identity::local().tab_label(), "local");
        assert_eq!(Identity::local().status_line(), "local");
    }
}
