//! P3: the CPU rasteriser, this time with a window loop of our own.
//!
//! The first CPU probe used `egui_software_backend`'s winit runner and measured 99%
//! CPU in every phase, idle included: that runner calls `request_redraw()` as soon as
//! it sees a `request_repaint_after`, without waiting for the deadline, so idle spun at
//! 121 fps. The window loop below honours the deadline, and adds the other half of the
//! optimisation: the flood phase runs once uncapped and once capped at 30 fps, so the
//! report shows what the cap buys.
//!
//! Four five-second phases: idle, typing, flood (uncapped), flood30 (cap).
//! The rasteriser is egui_software_backend 0.0.3 (MIT OR Apache-2.0), used as a
//! library; winit, egui-winit and softbuffer are wired together here.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextFormat};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

const COLS: usize = 200;
const ROWS: usize = 50;
const FONT_SIZE: f32 = 13.0;
const PHASE: Duration = Duration::from_secs(5);
const FLOOD_CAP: Duration = Duration::from_millis(33);

const P95_MS: f32 = 25.0;
const SLOW_FRAME_PCT: f32 = 1.0;
const CPU_PCT: f32 = 50.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Typing,
    Flood,
    Flood30,
    Done,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Typing => "typing",
            Phase::Flood => "flood",
            Phase::Flood30 => "flood30",
            Phase::Done => "done",
        }
    }

    fn next(self) -> Phase {
        match self {
            Phase::Idle => Phase::Typing,
            Phase::Typing => Phase::Flood,
            Phase::Flood => Phase::Flood30,
            Phase::Flood30 => Phase::Done,
            Phase::Done => Phase::Done,
        }
    }
}

struct Stats {
    name: &'static str,
    frames: u32,
    dt_ms: Vec<f32>,
    /// Milliseconds spent laying out the visible rows (text shaping).
    layout_ms: Vec<f32>,
    /// Milliseconds spent in egui's pass and tessellation.
    ui_ms: Vec<f32>,
    /// Milliseconds spent rasterising and presenting.
    raster_ms: Vec<f32>,
    cpu: Duration,
    wall: Duration,
}

impl Stats {
    fn new(name: &'static str) -> Stats {
        Stats {
            name,
            frames: 0,
            dt_ms: Vec::new(),
            layout_ms: Vec::new(),
            ui_ms: Vec::new(),
            raster_ms: Vec::new(),
            cpu: Duration::ZERO,
            wall: Duration::ZERO,
        }
    }

    fn pct(&self, p: f32) -> f32 {
        pct_of(&self.dt_ms, p)
    }

    fn pct_samples(&self, samples: &[f32], p: f32) -> f32 {
        pct_of(samples, p)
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

    /// One frame's total cost: what the three stages took together.
    fn work_ms(&self) -> Vec<f32> {
        (0..self.raster_ms.len())
            .map(|i| {
                self.raster_ms.get(i).copied().unwrap_or(0.0)
                    + self.ui_ms.get(i).copied().unwrap_or(0.0)
                    + self.layout_ms.get(i).copied().unwrap_or(0.0)
            })
            .collect()
    }

    fn max(&self) -> f32 {
        self.dt_ms.iter().copied().fold(0.0, f32::max)
    }
}

struct Probe {
    phase: Phase,
    phase_start: Instant,
    started: Instant,
    lines: Vec<String>,
    galleys: Vec<Option<Arc<egui::Galley>>>,
    dirty: bool,
    /// Time spent rebuilding the galleys during the frame being drawn, if any.
    pending_layout_ms: f32,
    last_frame: Instant,
    last_cpu: Duration,
    stats: Vec<Stats>,
    current: Stats,
    reported: bool,
}

impl Probe {
    fn new() -> Probe {
        Probe {
            phase: Phase::Idle,
            phase_start: Instant::now(),
            started: Instant::now(),
            lines: (0..ROWS).map(|row| synthetic_line(row, 0)).collect(),
            galleys: vec![None; ROWS],
            dirty: true,
            pending_layout_ms: 0.0,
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
            Phase::Flood | Phase::Flood30 => self.push_line(),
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

    /// Called once per frame, before drawing. Advances the phase clock and records
    /// the frame time of the frame just drawn.
    fn tick(&mut self, now: Instant) {
        let dt = now.duration_since(self.last_frame).as_secs_f32() * 1000.0;
        self.last_frame = now;

        if self.phase != Phase::Done && self.phase_start.elapsed() >= PHASE {
            self.finish_phase(self.phase.next());
        } else if self.phase != Phase::Done {
            self.current.frames += 1;
            self.current.dt_ms.push(dt);
        }

        let elapsed_ms = self.started.elapsed().as_millis() as u64;
        self.advance(elapsed_ms / 16);
    }

    /// Records what one frame cost, split into the three stages.
    fn record_work(&mut self, layout_ms: f32, ui_ms: f32, raster_ms: f32) {
        if self.phase == Phase::Done {
            return;
        }
        self.current.layout_ms.push(layout_ms);
        self.current.ui_ms.push(ui_ms);
        self.current.raster_ms.push(raster_ms);
    }

    /// The repaint cadence this phase asks for.
    fn repaint_after(&self) -> Duration {
        match self.phase {
            // A blinking caret is the only thing that changes; one frame a second is
            // plenty and is what keeps idle near zero.
            Phase::Idle => Duration::from_millis(500),
            // A keypress must be painted now; 60 Hz is the ceiling.
            Phase::Typing => Duration::from_millis(16),
            // As fast as a frame can be drawn.
            Phase::Flood => Duration::ZERO,
            // The optimisation under test: at most 30 frames a second.
            Phase::Flood30 => FLOOD_CAP,
            Phase::Done => Duration::from_secs(3600),
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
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
        let caret_x = origin.x + 6.0 + (COLS as f32 * 7.8);
        if (self.started.elapsed().as_millis() / 500) % 2 == 0 {
            let y = origin.y + (ROWS - 1) as f32 * row_height;
            ui.painter().rect_filled(
                egui::Rect::from_min_size(egui::pos2(caret_x, y), egui::vec2(7.0, row_height)),
                0.0,
                egui::Color32::from_rgb(220, 220, 220),
            );
        }
        let _ = ctx;
    }

    fn rebuild_galleys(&mut self, ctx: &egui::Context) {
        self.pending_layout_ms = 0.0;
        self.galleys.clear();
        let font = egui::FontId::monospace(FONT_SIZE);
        let dim = egui::Color32::from_rgb(120, 120, 130);
        let info = egui::Color32::from_rgb(140, 200, 255);
        let warn = egui::Color32::from_rgb(240, 200, 120);
        let error = egui::Color32::from_rgb(240, 130, 130);
        let text = egui::Color32::from_rgb(210, 210, 210);
        for line in &self.lines {
            let layout_started = Instant::now();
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
            self.pending_layout_ms += layout_started.elapsed().as_secs_f32() * 1000.0;
            self.galleys.push(Some(galley));
        }
    }

    fn report(&mut self) -> String {
        let mut out = String::new();
        out.push_str("kubeterm render probe (cpu rasteriser, our own window loop)\n");
        out.push_str("backend   : egui_software_backend 0.0.3 rasteriser + softbuffer (GDI)\n");
        out.push_str("cadence   : deadline honoured; flood uncapped vs capped at 30 fps\n");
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
            out.push_str(&format!(
                "         work ms p50: layout {:>5.1}  ui {:>5.1}  raster {:>5.1} | work p95: raster {:>5.1}\n",
                stats.pct_samples(&stats.layout_ms, 0.5),
                stats.pct_samples(&stats.ui_ms, 0.5),
                stats.pct_samples(&stats.raster_ms, 0.5),
                stats.pct_samples(&stats.raster_ms, 0.95),
            ));
            if stats.name == "flood" || stats.name == "flood30" || stats.name == "typing" {
                // A capped phase's interval is the cap, so only what a frame costs
                // says whether the window kept up.
                let work = stats.work_ms();
                let work_p95 = pct_of(&work, 0.95);
                if work_p95 > P95_MS {
                    failed.push(format!(
                        "{} work p95 {:.1}ms > {P95_MS}ms",
                        stats.name, work_p95
                    ));
                }
                let over = work.iter().filter(|ms| **ms > 33.3).count() as f32;
                let over_pct = over * 100.0 / work.len().max(1) as f32;
                if over_pct > SLOW_FRAME_PCT {
                    failed.push(format!(
                        "{} {:.1}% of frames cost > 33ms (limit {SLOW_FRAME_PCT}%)",
                        stats.name, over_pct
                    ));
                }
                if stats.cpu_pct() > CPU_PCT {
                    failed.push(format!(
                        "{} cpu {:.0}% > {CPU_PCT}%",
                        stats.name,
                        stats.cpu_pct()
                    ));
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

fn pct_of(samples: &[f32], p: f32) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let index = ((sorted.len() - 1) as f32 * p).round() as usize;
    sorted[index]
}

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

fn byte_at_char(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map(|(at, _)| at)
        .unwrap_or(text.len())
}

/// The window, its egui state, and the frame buffer. Created in `resumed`.
struct Running {
    window: Arc<Window>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    render: EguiSoftwareRender,
    probe: Probe,
    next_frame: Instant,
}

struct Loop {
    running: Option<Running>,
}

impl Running {
    fn paint(&mut self) {
        // The cadence is measured from the start of this frame, not from the end: with
        // `now + delay` a 33 ms cap plus ~18 ms of work becomes a 51 ms interval.
        let frame_started = Instant::now();
        let size = self.window.inner_size();
        let width = NonZeroU32::new(size.width).unwrap_or(NonZeroU32::new(1).unwrap());
        let height = NonZeroU32::new(size.height).unwrap_or(NonZeroU32::new(1).unwrap());
        if self.surface.resize(width, height).is_err() {
            return;
        }
        let Ok(mut buffer) = self.surface.buffer_mut() else {
            return;
        };
        let (w, h) = (width.get() as usize, height.get() as usize);

        let ui_started = Instant::now();
        let raw_input = self.egui_state.take_egui_input(&self.window);
        let full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            self.probe.draw(ui);
        });
        self.egui_state
            .handle_platform_output(&self.window, full_output.platform_output);
        let paint_jobs = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        let ui_ms = ui_started.elapsed().as_secs_f32() * 1000.0;
        let layout_ms = self.probe.pending_layout_ms;

        let raster_started = Instant::now();
        let bytes: &mut [[u8; 4]] = bytemuck::cast_slice_mut(&mut buffer);
        let mut buffer_ref = BufferMutRef::new(bytes, w, h);
        self.render.render(
            &mut buffer_ref,
            &paint_jobs,
            &full_output.textures_delta,
            full_output.pixels_per_point,
        );
        let _ = buffer.present();
        let raster_ms = raster_started.elapsed().as_secs_f32() * 1000.0;
        self.probe.record_work(layout_ms, ui_ms, raster_ms);

        // The next frame is due when egui says, or when this phase's own cadence says,
        // whichever is earlier. This is the whole point of owning the loop.
        let egui_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|output| output.repaint_delay)
            .unwrap_or(Duration::from_secs(1));
        let delay = egui_delay.min(self.probe.repaint_after());
        self.next_frame = frame_started + delay;
        if delay.is_zero() {
            self.window.request_redraw();
        }
    }
}

impl ApplicationHandler for Loop {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("kubeterm render probe (cpu)")
            .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 800.0));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                let report = format!(
                    "kubeterm render probe (cpu rasteriser)\nverdict: FAIL (window did not open: {error})\n"
                );
                eprintln!("{report}");
                let path = std::env::temp_dir().join("kubeterm-render-probe-cpu.txt");
                let _ = std::fs::write(&path, &report);
                event_loop.exit();
                return;
            }
        };
        let context = match softbuffer::Context::new(window.clone()) {
            Ok(context) => context,
            Err(error) => {
                eprintln!("softbuffer context failed: {error}");
                event_loop.exit();
                return;
            }
        };
        let surface = match softbuffer::Surface::new(&context, window.clone()) {
            Ok(surface) => surface,
            Err(error) => {
                eprintln!("softbuffer surface failed: {error}");
                event_loop.exit();
                return;
            }
        };
        let egui_ctx = egui::Context::default();
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            None,
            None,
            None,
        );
        let render = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        let probe = Probe::new();
        self.running = Some(Running {
            window,
            surface,
            egui_ctx,
            egui_state,
            render,
            probe,
            next_frame: Instant::now(),
        });
        if let Some(running) = &self.running {
            running.window.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(running) = self.running.as_mut() else {
            return;
        };
        if running.window.id() != window_id {
            return;
        }
        if matches!(event, WindowEvent::RedrawRequested) {
            running.probe.tick(Instant::now());
            running.paint();
            if running.probe.phase == Phase::Done && !running.probe.reported {
                running.probe.reported = true;
                let report = running.probe.report();
                let path = std::env::temp_dir().join("kubeterm-render-probe-cpu.txt");
                let _ = std::fs::write(&path, &report);
                print!("{report}");
                use std::io::Write as _;
                let _ = std::io::stdout().flush();
                println!("report written to {}", path.display());
                event_loop.exit();
            }
            return;
        }
        if matches!(event, WindowEvent::CloseRequested) {
            event_loop.exit();
            return;
        }
        let response = running.egui_state.on_window_event(&running.window, &event);
        if response.repaint {
            running.window.request_redraw();
        }
        let _ = event_loop;
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(running) = self.running.as_mut() else {
            return;
        };
        if running.probe.phase == Phase::Done {
            if !running.probe.reported {
                running.probe.reported = true;
                let report = running.probe.report();
                let path = std::env::temp_dir().join("kubeterm-render-probe-cpu.txt");
                let _ = std::fs::write(&path, &report);
                print!("{report}");
                println!("report written to {}", path.display());
            }
            event_loop.exit();
            return;
        }
        if Instant::now() >= running.next_frame {
            running.window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(running.next_frame));
    }
}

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
        let mut created = FileTime { low: 0, high: 0 };
        let mut exited = FileTime { low: 0, high: 0 };
        let mut kernel = FileTime { low: 0, high: 0 };
        let mut user = FileTime { low: 0, high: 0 };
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

#[cfg(windows)]
fn raise_timer_resolution() {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(period: u32) -> u32;
    }
    // Without this Windows rounds a 16 ms or 33 ms wait to the next 15.6 ms tick, so a
    // 30 fps cap became 16 fps and 60 became 30. Restored by the process exiting.
    unsafe { timeBeginPeriod(1) };
}

#[cfg(not(windows))]
fn raise_timer_resolution() {}

fn main() {
    raise_timer_resolution();
    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("event loop failed: {error}");
            std::process::exit(1);
        }
    };
    let mut app = Loop { running: None };
    if let Err(error) = event_loop.run_app(&mut app) {
        eprintln!("event loop failed: {error}");
        std::process::exit(1);
    }
}
