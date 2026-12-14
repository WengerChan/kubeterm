//! P3: can this machine draw a terminal fast enough, over RDP?
//!
//! It is a real window (the same toolkit the client will use) painting a 200x50
//! monospace grid through three five-second phases that mirror real use:
//!
//!   idle   -- nothing changes but the caret
//!   typing -- one line appended every 200 ms
//!   flood  -- one line appended every frame, like `kubectl logs -f`
//!
//! Every frame records its wall time and the process CPU time; the run writes a
//! report to %TEMP%\kubeterm-render-probe.txt and closes itself, so nobody has to
//! sit in front of it. Run it inside the RDP session -- a service/session-0 context
//! has no desktop and cannot show the window at all.
//!
//!   render_probe.exe                 # wgpu (D3D12, possibly WARP)
//!   render_probe.exe --backend glow  # OpenGL, for comparison

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self,
    text::{LayoutJob, TextFormat},
};

const COLS: usize = 200;
const ROWS: usize = 50;
const FONT_SIZE: f32 = 13.0;
const PHASE: Duration = Duration::from_secs(5);

/// Thresholds agreed in docs/design.md before the first measurement.
const P95_MS: f32 = 25.0;
const SLOW_FRAME_PCT: f32 = 1.0;
const CPU_PCT: f32 = 50.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Typing,
    Flood,
    Done,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Typing => "typing",
            Phase::Flood => "flood",
            Phase::Done => "done",
        }
    }
}

struct Stats {
    name: &'static str,
    frames: u32,
    dt_ms: Vec<f32>,
    cpu: Duration,
    wall: Duration,
}

impl Stats {
    fn new(name: &'static str) -> Stats {
        Stats {
            name,
            frames: 0,
            dt_ms: Vec::new(),
            cpu: Duration::ZERO,
            wall: Duration::ZERO,
        }
    }

    fn pct(&self, p: f32) -> f32 {
        if self.dt_ms.is_empty() {
            return 0.0;
        }
        let mut sorted = self.dt_ms.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let index = ((sorted.len() - 1) as f32 * p).round() as usize;
        sorted[index]
    }

    fn share_over(&self, ms: f32) -> f32 {
        if self.dt_ms.is_empty() {
            return 0.0;
        }
        let over = self.dt_ms.iter().filter(|dt| **dt > ms).count();
        over as f32 * 100.0 / self.dt_ms.len() as f32
    }

    fn cpu_pct(&self) -> f32 {
        if self.wall.as_secs_f32() <= 0.0 {
            return 0.0;
        }
        self.cpu.as_secs_f32() * 100.0 / self.wall.as_secs_f32()
    }

    fn max(&self) -> f32 {
        self.dt_ms.iter().copied().fold(0.0, f32::max)
    }
}

struct Probe {
    backend: String,
    adapter: Option<String>,
    phase: Phase,
    phase_start: Instant,
    started: Instant,
    lines: Vec<String>,
    galleys: Vec<Option<Arc<egui::Galley>>>,
    dirty: bool,
    last_frame: Instant,
    last_cpu: Duration,
    stats: Vec<Stats>,
    current: Stats,
    reported: bool,
}

impl Probe {
    fn new(cc: &eframe::CreationContext<'_>, backend: String) -> Probe {
        let adapter = cc
            .wgpu_render_state
            .as_ref()
            .map(|state| state.adapter.get_info().name.clone());
        Probe {
            backend,
            adapter,
            phase: Phase::Idle,
            phase_start: Instant::now(),
            started: Instant::now(),
            lines: (0..ROWS).map(|row| synthetic_line(row, 0)).collect(),
            galleys: vec![None; ROWS],
            dirty: true,
            last_frame: Instant::now(),
            last_cpu: read_cpu_time(),
            stats: Vec::new(),
            current: Stats::new("idle"),
            reported: false,
        }
    }

    fn advance(&mut self, tick: u64) {
        match self.phase {
            Phase::Idle => {}
            Phase::Typing => {
                if tick % 12 == 0 {
                    self.push_line();
                }
            }
            Phase::Flood => self.push_line(),
            Phase::Done => {}
        }
    }

    fn push_line(&mut self) {
        let seq = self.started.elapsed().as_millis() as u64;
        self.lines.remove(0);
        self.lines.push(synthetic_line(ROWS, seq));
        self.dirty = true;
    }

    fn finish_phase(&mut self, next: Phase) {
        let cpu = read_cpu_time();
        let mut done = std::mem::replace(&mut self.current, Stats::new(next.name()));
        done.cpu = cpu.saturating_sub(self.last_cpu);
        done.wall = self.phase_start.elapsed();
        self.last_cpu = cpu;
        self.stats.push(done);
        self.phase = next;
        self.phase_start = Instant::now();
    }

    fn report(&mut self) -> String {
        let mut out = String::new();
        out.push_str("kubeterm render probe\n");
        out.push_str(&format!("backend   : {}\n", self.backend));
        out.push_str(&format!(
            "adapter   : {}\n",
            self.adapter
                .as_deref()
                .unwrap_or(if self.backend == "wgpu" {
                    "<none>"
                } else {
                    "<glow has no adapter>"
                })
        ));
        out.push_str(&format!(
            "grid      : {COLS}x{ROWS} @ {FONT_SIZE}px monospace\n"
        ));
        out.push_str(&format!(
            "elapsed   : {:.1}s\n\n",
            self.started.elapsed().as_secs_f32()
        ));
        out.push_str(&format!(
            "{:<8} {:>6} {:>7} {:>7} {:>7} {:>7} {:>9} {:>7} {:>7}\n",
            "phase", "frames", "p50", "p95", "p99", "max", ">16.7ms", ">33ms", "cpu"
        ));
        let mut failed = Vec::new();
        for stats in &self.stats {
            out.push_str(&format!(
                "{:<8} {:>6} {:>7.1} {:>7.1} {:>7.1} {:>7.1} {:>8.1}% {:>6.1}% {:>6.0}%\n",
                stats.name,
                stats.frames,
                stats.pct(0.5),
                stats.pct(0.95),
                stats.pct(0.99),
                stats.max(),
                stats.share_over(16.7),
                stats.share_over(33.3),
                stats.cpu_pct(),
            ));
            if stats.name == "flood" {
                if stats.pct(0.95) > P95_MS {
                    failed.push(format!("p95 {:.1}ms > {P95_MS}ms", stats.pct(0.95)));
                }
                if stats.share_over(33.3) > SLOW_FRAME_PCT {
                    failed.push(format!(
                        "{:.1}% of frames > 33ms (limit {SLOW_FRAME_PCT}%)",
                        stats.share_over(33.3)
                    ));
                }
                if stats.cpu_pct() > CPU_PCT {
                    failed.push(format!("cpu {:.0}% > {CPU_PCT}%", stats.cpu_pct()));
                }
            }
        }
        out.push('\n');
        if failed.is_empty() {
            out.push_str("verdict: PASS\n");
        } else {
            out.push_str(&format!("verdict: FAIL ({})\n", failed.join("; ")));
        }
        out
    }
}

/// One log line: a dim timestamp, a coloured level, then the message, padded to COLS.
fn synthetic_line(row: usize, seq: u64) -> String {
    let level = match row % 3 {
        0 => "INFO ",
        1 => "WARN ",
        _ => "ERROR",
    };
    let mut line = format!("{seq:08} {level} ");
    while line.chars().count() < COLS {
        line.push_str("the quick brown fox jumps over the lazy dog 0123456789 ");
    }
    line.truncate(byte_at_char(&line, COLS));
    line
}

/// Truncating a String by characters, not bytes.
fn byte_at_char(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map(|(at, _)| at)
        .unwrap_or(text.len())
}

impl eframe::App for Probe {
    /// eframe 0.38 hands the app a root `Ui` instead of a `Context`; the Ui has no
    /// margin or background, so the probe paints its own.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32() * 1000.0;
        self.last_frame = now;

        // Phase clock. The first frame of each phase is not counted: it carries the
        // window's own setup work and would skew the tail.
        let in_phase = self.phase_start.elapsed();
        if self.phase != Phase::Done && in_phase >= PHASE {
            let next = match self.phase {
                Phase::Idle => Phase::Typing,
                Phase::Typing => Phase::Flood,
                Phase::Flood => Phase::Done,
                Phase::Done => Phase::Done,
            };
            self.finish_phase(next);
        } else if self.phase != Phase::Done {
            // Every frame but the one that closed the previous phase: the probe used to
            // require `frames > 0` here, which meant it counted nothing at all.
            self.current.frames += 1;
            self.current.dt_ms.push(dt);
        }

        let tick = (self.started.elapsed().as_millis() / 16) as u64;
        self.advance(tick);

        let rect = ui.max_rect();
        ui.painter()
            .rect_filled(rect, 0.0, egui::Color32::from_rgb(12, 12, 14));
        if self.dirty || self.galleys.iter().any(|galley| galley.is_none()) {
            self.rebuild_galleys(&ctx);
            self.dirty = false;
        }
        let origin = rect.min;
        let row_height = FONT_SIZE * 1.45;
        for (row, galley) in self.galleys.iter().enumerate() {
            if let Some(galley) = galley {
                let y = origin.y + row as f32 * row_height;
                ui.painter().galley(
                    egui::pos2(origin.x + 6.0, y),
                    galley.clone(),
                    egui::Color32::WHITE,
                );
            }
        }
        // A caret, so the idle phase still repaints something that changes.
        let caret_x = origin.x + 6.0 + (COLS as f32 * 7.8);
        if (self.started.elapsed().as_millis() / 500) % 2 == 0 {
            let y = origin.y + (ROWS - 1) as f32 * row_height;
            ui.painter().rect_filled(
                egui::Rect::from_min_size(egui::pos2(caret_x, y), egui::vec2(7.0, row_height)),
                0.0,
                egui::Color32::from_rgb(220, 220, 220),
            );
        }

        // A real client repaints when something changes, not as fast as the CPU allows.
        // Only the flood phase asks for a frame every turn of the loop.
        match self.phase {
            Phase::Idle => ctx.request_repaint_after(Duration::from_millis(100)),
            Phase::Typing => ctx.request_repaint_after(Duration::from_millis(16)),
            Phase::Flood => ctx.request_repaint(),
            Phase::Done => {}
        }

        if self.phase == Phase::Done && !self.reported {
            self.reported = true;
            let report = self.report();
            let path = std::env::temp_dir().join("kubeterm-render-probe.txt");
            let _ = std::fs::write(&path, &report);
            print!("{report}");
            println!("report written to {}", path.display());
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl Probe {
    fn rebuild_galleys(&mut self, ctx: &egui::Context) {
        self.galleys.clear();
        let font = egui::FontId::monospace(FONT_SIZE);
        let dim = egui::Color32::from_rgb(120, 120, 130);
        let info = egui::Color32::from_rgb(140, 200, 255);
        let warn = egui::Color32::from_rgb(240, 200, 120);
        let error = egui::Color32::from_rgb(240, 130, 130);
        let text = egui::Color32::from_rgb(210, 210, 210);
        for line in &self.lines {
            let mut job = LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;
            let split = byte_at_char(line, 9);
            let level_end = byte_at_char(line, 14);
            job.append(
                &line[..split],
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color: dim,
                    ..Default::default()
                },
            );
            let level_color = if level_end > split && line[split..level_end].contains("ERROR") {
                error
            } else if level_end > split && line[split..level_end].contains("WARN") {
                warn
            } else {
                info
            };
            job.append(
                &line[split..level_end],
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color: level_color,
                    ..Default::default()
                },
            );
            job.append(
                &line[level_end..],
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color: text,
                    ..Default::default()
                },
            );
            let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
            self.galleys.push(Some(galley));
        }
    }
}

/// CPU time of this process, from `GetProcessTimes` (100 ns units).
fn read_cpu_time() -> Duration {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        #[repr(C)]
        struct FileTime {
            low: u32,
            high: u32,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn GetProcessTimes(
                process: *mut c_void,
                creation: *mut FileTime,
                exit: *mut FileTime,
                kernel: *mut FileTime,
                user: *mut FileTime,
            ) -> i32;
        }
        let zero = FileTime { low: 0, high: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (
            zero,
            FileTime { low: 0, high: 0 },
            FileTime { low: 0, high: 0 },
            FileTime { low: 0, high: 0 },
        );
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        if ok == 0 {
            return Duration::ZERO;
        }
        let units = |time: &FileTime| ((time.high as u64) << 32) | time.low as u64;
        let total = units(&kernel) + units(&user);
        return Duration::from_nanos(total * 100);
    }
    #[cfg(not(windows))]
    {
        Duration::ZERO
    }
}

fn main() {
    let backend = match std::env::args().nth(1).as_deref() {
        Some("--backend") => std::env::args().nth(2).unwrap_or_default(),
        Some(other) if other.starts_with("--backend=") => {
            other.trim_start_matches("--backend=").to_string()
        }
        _ => "wgpu".to_string(),
    };
    let renderer = if backend == "glow" {
        eframe::Renderer::Glow
    } else {
        eframe::Renderer::Wgpu
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_resizable(false)
            .with_title("kubeterm render probe"),
        renderer,
        ..Default::default()
    };

    let requested = backend.clone();
    let result = eframe::run_native(
        "kubeterm render probe",
        options,
        Box::new(move |cc| Ok(Box::new(Probe::new(cc, requested.clone())))),
    );
    if let Err(error) = result {
        eprintln!("render probe failed to start: {error}");
        let path = std::env::temp_dir().join("kubeterm-render-probe.txt");
        let _ = std::fs::write(
            &path,
            format!(
                "kubeterm render probe\nbackend   : {backend}\nverdict: FAIL (window did not open: {error})\n"
            ),
        );
        std::process::exit(1);
    }
}

// Cache warm-up check: a comment-only change should rebuild one crate, not five hundred.
