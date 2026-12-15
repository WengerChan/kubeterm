//! kubeterm: a kubectl client for a Windows Server 2016 jump host.
//!
//! The window loop is ours (winit + egui-winit + softbuffer), the terminal grid is
//! painted on its own canvas, and egui only draws the chrome above it. That split is
//! what spike P3 measured: a full egui paint of a terminal grid costs an order of
//! magnitude more than the canvas.

mod canvas;
mod config;
mod logs;
mod pty;
mod session;
mod term;

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use canvas::Canvas;
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use session::Session;
use term::CellData;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

/// Height of the tab bar in logical pixels.
const BAR_HEIGHT: f32 = 30.0;
const FONT_SIZE: f32 = 14.0;

struct Running {
    window: Arc<Window>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    render: EguiSoftwareRender,
    sessions: Vec<Session>,
    active: usize,
    canvas: Option<Canvas>,
    font: Vec<u8>,
    screen: Vec<Vec<CellData>>,
    previous_screen: Option<Vec<Vec<CellData>>>,
    next_frame: Instant,
    last_size: (usize, usize),
    modifiers: ModifiersState,
    import: Option<ImportDialog>,
    logs: Option<LogDialog>,
    new_tab: bool,
}

struct LogDialog {
    namespace: String,
    pod: String,
    error: Option<String>,
}

impl LogDialog {
    fn new() -> LogDialog {
        LogDialog {
            namespace: "default".into(),
            pod: String::new(),
            error: None,
        }
    }
}

struct ImportDialog {
    name: String,
    path: String,
    context: String,
    namespace: String,
    error: Option<String>,
}

impl ImportDialog {
    fn new() -> ImportDialog {
        ImportDialog {
            name: String::new(),
            path: String::new(),
            context: String::new(),
            namespace: String::new(),
            error: None,
        }
    }
}

struct App {
    running: Option<Running>,
}

impl Running {
    /// Opens the first tab: the first configured connection, or a local shell when
    /// there is none yet.
    fn open_tab(&mut self, which: Open) {
        let (cols, rows) = self.grid_size();
        let result = match which {
            Open::Local => Session::local(cols, rows),
            Open::Connection(index) => {
                let connections = config::load_connections();
                match connections.get(index) {
                    Some(connection) => Session::connection(connection, cols, rows),
                    None => Session::local(cols, rows),
                }
            }
        };
        match result {
            Ok(session) => {
                self.sessions.push(session);
                self.active = self.sessions.len() - 1;
            }
            Err(error) => eprintln!("kubeterm: could not open a session: {error}"),
        }
        self.refresh_title();
    }

    /// How many cells fit under the tab bar.
    fn grid_size(&self) -> (usize, usize) {
        let size = self.window.inner_size();
        let ppp = self.window.scale_factor() as f32;
        let width = size.width as usize;
        let height = (size.height as f32 - BAR_HEIGHT * ppp).max(1.0) as usize;
        let (cell_w, cell_h) = self.font_cell();
        ((width / cell_w).max(8), (height / cell_h).max(2))
    }

    fn font_cell(&self) -> (usize, usize) {
        // Matches Canvas::new: the advance of 'M' and the line height at FONT_SIZE.
        let px = FONT_SIZE;
        match self.canvas.as_ref() {
            Some(canvas) => (canvas.cell_w, canvas.cell_h),
            None => ((px * 0.6) as usize, (px * 1.2) as usize),
        }
    }

    fn ensure_canvas(&mut self) {
        let size = self.window.inner_size();
        let ppp = self.window.scale_factor() as f32;
        let width = size.width as usize;
        let height = (size.height as f32 - BAR_HEIGHT * ppp).max(1.0) as usize;
        let needs_new = match &self.canvas {
            Some(canvas) => canvas.width != width || canvas.height != height,
            None => true,
        };
        if needs_new {
            let cjk = config::cjk_font();
            let canvas = Canvas::new(width, height, &self.font, cjk.as_deref(), FONT_SIZE);
            self.canvas = Some(canvas);
            self.last_size = (width, height);
        }
        let (cols, rows) = self.grid_size();
        for (index, session) in self.sessions.iter_mut().enumerate() {
            if index == self.active {
                session.resize(cols, rows);
            }
        }
    }

    fn paint(&mut self) {
        self.ensure_canvas();
        // Every session drains its pty, not only the visible one: a log pane in the
        // background must keep reading or its child blocks on a full pipe. Only the
        // active tab schedules a repaint.
        let mut dirty = false;
        for (index, session) in self.sessions.iter_mut().enumerate() {
            let got = session.pump();
            if got && index == self.active {
                dirty = true;
            }
        }
        if dirty {
            if let Some(session) = self.sessions.get(self.active) {
                session.snapshot(&mut self.screen);
                let cursor = session.terminal.cursor();
                if let Some(canvas) = self.canvas.as_mut() {
                    canvas.draw_screen(&self.screen, self.previous_screen.as_deref());
                    canvas.draw_cursor(cursor.0, cursor.1, false);
                }
                self.previous_screen = Some(self.screen.clone());
            }
        }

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

        // egui paints the tab bar only.
        let raw_input = self.egui_state.take_egui_input(&self.window);
        let titles: Vec<String> = self
            .sessions
            .iter()
            .map(|s| s.identity.name.clone())
            .collect();
        let active = self.active;
        let mut switched: Option<usize> = None;
        let mut add_tab = false;
        let mut close_tab: Option<usize> = None;
        let mut open_import = false;
        let mut open_logs = false;
        let mut open_new_tab = false;
        let mut new_tab_choice: Option<Option<usize>> = None;
        let connections = config::load_connections();
        let mut log_dialog = self.logs.take();
        let mut log_submit: Option<(String, String)> = None;
        let mut log_cancel = false;
        let mut import_dialog = self.import.take();
        let mut import_submit: Option<(String, String, String, String)> = None;
        let mut import_cancel = false;
        let full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            egui::Area::new(egui::Id::new("tab-bar"))
                .fixed_pos(egui::pos2(0.0, 0.0))
                .show(ui.ctx(), |ui| {
                    ui.set_min_size(egui::vec2(ui.available_width(), BAR_HEIGHT));
                    ui.horizontal(|ui| {
                        for (index, title) in titles.iter().enumerate() {
                            let label = egui::Button::new(title).selected(index == active);
                            if ui.add(label).clicked() {
                                switched = Some(index);
                            }
                        }
                        if ui.button("+").clicked() {
                            open_new_tab = true;
                        }
                        if ui.button("x").clicked() {
                            close_tab = Some(active);
                        }
                        if ui.button("导入").clicked() {
                            open_import = true;
                        }
                        if ui.button("日志").clicked() {
                            open_logs = true;
                        }
                    });
                });
            if self.new_tab {
                egui::Window::new("新建标签")
                    .collapsible(false)
                    .show(ui.ctx(), |ui| {
                        if ui.button("本地终端").clicked() {
                            new_tab_choice = Some(None);
                        }
                        for (index, connection) in connections.iter().enumerate() {
                            let label = match connection.file.namespace.as_deref() {
                                Some(namespace) => {
                                    format!("{} · {namespace}", connection.file.name)
                                }
                                None => connection.file.name.clone(),
                            };
                            if ui.button(label).clicked() {
                                new_tab_choice = Some(Some(index));
                            }
                        }
                        if connections.is_empty() {
                            ui.label("还没有连接，先用「导入」加入一个 kubeconfig");
                        }
                    });
            }
            if let Some(dialog) = log_dialog.as_mut() {
                egui::Window::new("日志面板")
                    .collapsible(false)
                    .show(ui.ctx(), |ui| {
                        ui.label("namespace");
                        ui.text_edit_singleline(&mut dialog.namespace);
                        ui.label("pod（跟随它的 workload selector，重建后继续）");
                        ui.text_edit_singleline(&mut dialog.pod);
                        if let Some(error) = &dialog.error {
                            ui.colored_label(egui::Color32::from_rgb(240, 110, 110), error);
                        }
                        ui.horizontal(|ui| {
                            if ui.button("打开").clicked() {
                                log_submit = Some((dialog.namespace.clone(), dialog.pod.clone()));
                            }
                            if ui.button("取消").clicked() {
                                log_cancel = true;
                            }
                        });
                    });
            }
            if let Some(dialog) = import_dialog.as_mut() {
                egui::Window::new("导入 kubeconfig")
                    .collapsible(false)
                    .show(ui.ctx(), |ui| {
                        ui.label("名称（显示在 tab 上）");
                        ui.text_edit_singleline(&mut dialog.name);
                        ui.label("kubeconfig 文件路径");
                        ui.text_edit_singleline(&mut dialog.path);
                        ui.label("context（留空 = 不指定）");
                        ui.text_edit_singleline(&mut dialog.context);
                        ui.label("namespace（留空 = kubeconfig 自带）");
                        ui.text_edit_singleline(&mut dialog.namespace);
                        if let Some(error) = &dialog.error {
                            ui.colored_label(egui::Color32::from_rgb(240, 110, 110), error);
                        }
                        ui.horizontal(|ui| {
                            if ui.button("导入并打开").clicked() {
                                import_submit = Some((
                                    dialog.name.clone(),
                                    dialog.path.clone(),
                                    dialog.context.clone(),
                                    dialog.namespace.clone(),
                                ));
                            }
                            if ui.button("取消").clicked() {
                                import_cancel = true;
                            }
                        });
                    });
            }
        });
        self.egui_state
            .handle_platform_output(&self.window, full_output.platform_output);
        let paint_jobs = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);

        let bytes: &mut [[u8; 4]] = bytemuck::cast_slice_mut(&mut buffer);

        // Terminal canvas first (under the bar), then egui on top of it: the tab bar
        // and every dialog are egui primitives, and a dialog must not be covered by
        // the terminal's own pixels.
        let ppp = self.window.scale_factor() as f32;
        let bar_px = (BAR_HEIGHT * ppp).round() as usize;
        if let Some(canvas) = self.canvas.as_ref() {
            let canvas_w = canvas.width.min(w);
            let rows = canvas.height.min(h.saturating_sub(bar_px));
            for y in 0..rows {
                let dst_start = (y + bar_px) * w;
                let src_start = y * canvas.width;
                let dst = &mut bytes[dst_start..dst_start + canvas_w];
                dst.copy_from_slice(&canvas.pixels()[src_start..src_start + canvas_w]);
            }
        }
        let mut buffer_ref = BufferMutRef::new(bytes, w, h);
        self.render.render(
            &mut buffer_ref,
            &paint_jobs,
            &full_output.textures_delta,
            full_output.pixels_per_point,
        );
        let _ = buffer.present();

        if let Some(index) = switched {
            self.active = index;
            self.screen.clear();
            if let Some(session) = self.sessions.get(self.active) {
                session.snapshot(&mut self.screen);
                let cursor = session.terminal.cursor();
                if let Some(canvas) = self.canvas.as_mut() {
                    canvas.draw_screen(&self.screen, self.previous_screen.as_deref());
                    canvas.draw_cursor(cursor.0, cursor.1, false);
                }
                self.previous_screen = Some(self.screen.clone());
            }
        }
        if open_import {
            self.import = Some(ImportDialog::new());
        } else {
            self.import = import_dialog;
        }
        if open_logs {
            self.logs = Some(LogDialog::new());
        } else {
            self.logs = log_dialog;
        }
        if open_new_tab {
            self.new_tab = true;
        }
        if let Some(choice) = new_tab_choice {
            self.new_tab = false;
            match choice {
                Some(index) => self.open_tab(Open::Connection(index)),
                None => self.open_tab(Open::Local),
            }
        }
        if log_cancel {
            self.logs = None;
        }
        if let Some((namespace, pod)) = log_submit {
            let connections = config::load_connections();
            let Some(connection) = connections.first() else {
                self.logs = Some(LogDialog {
                    error: Some("还没有任何连接，先导入 kubeconfig".into()),
                    ..LogDialog::new()
                });
                self.logs.as_mut().unwrap().pod = pod;
                return;
            };
            let (cols, rows) = self.grid_size();
            match Session::logs(connection, namespace.trim(), pod.trim(), cols, rows) {
                Ok(session) => {
                    self.sessions.push(session);
                    self.active = self.sessions.len() - 1;
                    self.logs = None;
                    self.redraw_active();
                }
                Err(error) => {
                    self.logs = Some(LogDialog {
                        error: Some(format!("打开日志失败: {error}")),
                        namespace,
                        pod,
                    });
                }
            }
        }
        if import_cancel {
            self.import = None;
        }
        if let Some((name, path, context, namespace)) = import_submit {
            let context = (!context.trim().is_empty()).then(|| context.trim().to_string());
            let namespace = (!namespace.trim().is_empty()).then(|| namespace.trim().to_string());
            match config::import_kubeconfig(
                &name,
                std::path::Path::new(&path),
                context.as_deref(),
                namespace.as_deref(),
                None,
            ) {
                Ok(connection) => {
                    let (cols, rows) = self.grid_size();
                    match Session::connection(&connection, cols, rows) {
                        Ok(session) => {
                            self.sessions.push(session);
                            self.active = self.sessions.len() - 1;
                            self.import = None;
                            self.redraw_active();
                        }
                        Err(error) => {
                            self.import = Some(ImportDialog {
                                error: Some(format!("已导入，但打不开: {error}")),
                                ..ImportDialog::new()
                            });
                        }
                    }
                }
                Err(error) => {
                    self.import = Some(ImportDialog {
                        error: Some(format!("导入失败: {error}")),
                        ..ImportDialog::new()
                    });
                }
            }
        }
        if add_tab {
            self.open_tab(Open::Local);
        }
        if let Some(index) = close_tab {
            if index < self.sessions.len() {
                self.sessions[index].kill();
                self.sessions.remove(index);
                if self.active >= self.sessions.len() {
                    self.active = self.sessions.len().saturating_sub(1);
                }
                if self.sessions.is_empty() {
                    self.open_tab(Open::Local);
                }
                self.refresh_title();
            }
        }

        // A terminal that is being written to wants the next frame soon; an idle one
        // can wait. egui asks for a repaint while a pointer is over it.
        let egui_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|output| output.repaint_delay)
            .unwrap_or(Duration::from_secs(1));
        let delay = if self
            .sessions
            .get(self.active)
            .map(|s| s.alive())
            .unwrap_or(false)
        {
            egui_delay.min(Duration::from_millis(16))
        } else {
            egui_delay.min(Duration::from_millis(200))
        };
        self.next_frame = Instant::now() + delay;
    }

    /// The window title names the active tab's cluster, so a glance at the taskbar
    /// still says which cluster (design D16).
    fn refresh_title(&self) {
        match self.sessions.get(self.active) {
            Some(session) => {
                let mut title = session.identity.name.clone();
                if let Some(namespace) = &session.identity.namespace {
                    title.push_str(&format!(" · {namespace}"));
                }
                title.push_str(" — kubeterm");
                self.window.set_title(&title);
            }
            None => self.window.set_title("kubeterm"),
        }
    }

    fn close_active(&mut self) {
        if let Some(session) = self.sessions.get(self.active) {
            session.kill();
        }
        if self.sessions.is_empty() {
            return;
        }
        self.sessions.remove(self.active);
        if self.active >= self.sessions.len() {
            self.active = self.sessions.len().saturating_sub(1);
        }
        if self.sessions.is_empty() {
            self.open_tab(Open::Local);
        }
        self.redraw_active();
    }

    fn redraw_active(&mut self) {
        self.screen.clear();
        if let Some(session) = self.sessions.get(self.active) {
            session.snapshot(&mut self.screen);
            let cursor = session.terminal.cursor();
            if let Some(canvas) = self.canvas.as_mut() {
                canvas.draw_screen(&self.screen, None);
                canvas.draw_cursor(cursor.0, cursor.1, false);
            }
        }
        self.next_frame = Instant::now();
    }

    fn key(&mut self, event: &KeyEvent) {
        if event.state != ElementState::Pressed {
            return;
        }
        // App-level chords use Ctrl+Shift, so the plain Ctrl chords stay with the
        // shell (design D15, motty's arbitration rule).
        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        if ctrl && shift {
            if let Key::Character(text) = &event.logical_key {
                if text.eq_ignore_ascii_case("t") {
                    self.open_tab(Open::Local);
                    return;
                }
                if text.eq_ignore_ascii_case("w") {
                    self.close_active();
                    return;
                }
            }
        }
        if ctrl && matches!(event.logical_key, Key::Named(NamedKey::Tab)) {
            if !self.sessions.is_empty() {
                self.active = (self.active + 1) % self.sessions.len();
                self.redraw_active();
            }
            return;
        }
        let Some(session) = self.sessions.get(self.active) else {
            return;
        };
        let bytes: Option<Vec<u8>> = match &event.logical_key {
            Key::Named(NamedKey::Enter) => Some(b"\r".to_vec()),
            Key::Named(NamedKey::Backspace) => Some(vec![0x7f]),
            // Space arrives as a named key, not a character: without this the
            // terminal dropped every space the user typed.
            Key::Named(NamedKey::Space) => Some(b" ".to_vec()),
            Key::Named(NamedKey::Tab) => Some(b"\t".to_vec()),
            Key::Named(NamedKey::Escape) => Some(vec![0x1b]),
            Key::Named(NamedKey::ArrowUp) => Some(b"\x1b[A".to_vec()),
            Key::Named(NamedKey::ArrowDown) => Some(b"\x1b[B".to_vec()),
            Key::Named(NamedKey::ArrowRight) => Some(b"\x1b[C".to_vec()),
            Key::Named(NamedKey::ArrowLeft) => Some(b"\x1b[D".to_vec()),
            Key::Named(NamedKey::Home) => Some(b"\x1b[H".to_vec()),
            Key::Named(NamedKey::End) => Some(b"\x1b[F".to_vec()),
            Key::Named(NamedKey::PageUp) => Some(b"\x1b[5~".to_vec()),
            Key::Named(NamedKey::PageDown) => Some(b"\x1b[6~".to_vec()),
            Key::Named(NamedKey::Delete) => Some(b"\x1b[3~".to_vec()),
            Key::Character(text) if ctrl => {
                // Ctrl+letter: the byte is the control character.
                match text.chars().next() {
                    Some(ch) => Some(vec![(ch.to_ascii_uppercase() as u8) & 0x1f]),
                    None => None,
                }
            }
            Key::Character(text) => Some(text.as_bytes().to_vec()),
            _ => None,
        };
        if let Some(bytes) = bytes {
            session.write(&bytes);
            self.next_frame = Instant::now();
        }
    }
}

enum Open {
    Local,
    Connection(usize),
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        // Centre on the primary monitor: Windows picks an arbitrary spot otherwise,
        // and on a 1440x900 RDP desktop that can put the window off-screen.
        let mut attributes = Window::default_attributes()
            .with_title("kubeterm")
            .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 800.0));
        if let Some(monitor) = event_loop.primary_monitor() {
            let size = monitor.size();
            let origin = monitor.position();
            let width = (1280.0 * window_scale(event_loop) as f64) as i32;
            let height = (800.0 * window_scale(event_loop) as f64) as i32;
            let x = origin.x + (size.width as i32 - width).max(0) / 2;
            let y = origin.y + (size.height as i32 - height).max(0) / 2;
            attributes = attributes.with_position(winit::dpi::PhysicalPosition::new(x, y));
        }
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                eprintln!("kubeterm: could not create the window: {error}");
                event_loop.exit();
                return;
            }
        };
        let context = match softbuffer::Context::new(window.clone()) {
            Ok(context) => context,
            Err(error) => {
                eprintln!("kubeterm: softbuffer: {error}");
                event_loop.exit();
                return;
            }
        };
        let surface = match softbuffer::Surface::new(&context, window.clone()) {
            Ok(surface) => surface,
            Err(error) => {
                eprintln!("kubeterm: softbuffer surface: {error}");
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
        let mut fonts = egui::FontDefinitions::default();
        let font = fonts
            .font_data
            .get("Hack")
            .expect("egui ships Hack")
            .font
            .to_vec();
        // egui's own fonts have no CJK: the tab bar's Chinese labels were boxes. Add a
        // system CJK font to both families as a fallback.
        let egui_ctx = {
            if let Some(cjk) = config::cjk_font() {
                fonts.font_data.insert(
                    "cjk".into(),
                    std::sync::Arc::new(egui::FontData::from_owned(cjk)),
                );
                for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                    fonts.families.entry(family).or_default().push("cjk".into());
                }
            }
            egui_ctx
        };
        let _ = &egui_ctx;
        egui_ctx.set_fonts(fonts);
        let mut running = Running {
            window,
            surface,
            egui_ctx,
            egui_state,
            render: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
            sessions: Vec::new(),
            active: 0,
            canvas: None,
            font,
            screen: Vec::new(),
            previous_screen: None,
            next_frame: Instant::now(),
            last_size: (0, 0),
            modifiers: ModifiersState::empty(),
            import: None,
            logs: None,
            new_tab: false,
        };
        // A configured connection opens first if there is one.
        if let Some(first) = config::load_connections().first() {
            let (cols, rows) = running.grid_size();
            match Session::connection(first, cols, rows) {
                Ok(session) => {
                    running.sessions.push(session);
                    running.active = 0;
                }
                Err(error) => eprintln!("kubeterm: could not open {}: {error}", first.file.name),
            }
        }
        if running.sessions.is_empty() {
            running.open_tab(Open::Local);
        }
        running.ensure_canvas();
        if let Some(session) = running.sessions.get(running.active) {
            session.snapshot(&mut running.screen);
        }
        running.refresh_title();
        self.running = Some(running);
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
        match &event {
            WindowEvent::RedrawRequested => {
                running.paint();
                if Instant::now() >= running.next_frame {
                    running.window.request_redraw();
                }
                return;
            }
            WindowEvent::CloseRequested => {
                for session in &running.sessions {
                    session.kill();
                }
                event_loop.exit();
                return;
            }
            WindowEvent::Resized(_) => {
                running.next_frame = Instant::now();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                running.modifiers = modifiers.state();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // Wheel belongs to the terminal when the pointer is below the tab bar.
                let lines = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => *y as f32 * 3.0,
                    winit::event::MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 20.0,
                };
                if let Some(session) = running.sessions.get_mut(running.active) {
                    if lines != 0.0 {
                        session.scroll(lines.round() as isize);
                        running.redraw_active();
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                running.key(event);
                running.next_frame = Instant::now();
            }
            _ => {}
        }
        let response = running.egui_state.on_window_event(&running.window, &event);
        if response.repaint {
            running.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(running) = self.running.as_mut() else {
            return;
        };
        if Instant::now() >= running.next_frame {
            running.window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(running.next_frame));
    }
}

/// `kubeterm.exe --smoke`: no window, one local session, print what the terminal
/// screen holds. It exercises the product path (config, winpty, terminal model) on a
/// machine without a desktop -- a service session, a CI runner, a WinRM command.
fn smoke() -> i32 {
    config::ensure_layout();
    let mut session = match Session::local(80, 24) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("smoke: could not open a local session: {error}");
            return 1;
        }
    };
    std::thread::sleep(std::time::Duration::from_millis(600));
    session.write(b"echo KUBETERM-SMOKE; uname -a\r");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while std::time::Instant::now() < deadline {
        session.pump();
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    let mut screen = Vec::new();
    session.snapshot(&mut screen);
    let mut found = false;
    for row in &screen {
        let line: String = row.iter().map(|cell| cell.ch).collect();
        let line = line.trim_end();
        if !line.is_empty() {
            println!("{line}");
        }
        if line.contains("KUBETERM-SMOKE") {
            found = true;
        }
    }
    session.kill();
    if found {
        0
    } else {
        eprintln!("smoke: the shell never echoed the marker");
        1
    }
}

/// The monitor scale factor, used to place the window in physical pixels.
fn window_scale(event_loop: &ActiveEventLoop) -> f64 {
    // winit replaces `primary_monitor().scale_factor()` with the monitor's scale; it
    // is only needed before a window exists, so a plain 1.0 fallback is fine.
    event_loop
        .primary_monitor()
        .map(|monitor| monitor.scale_factor())
        .unwrap_or(1.0)
}

fn main() {
    if std::env::args().any(|arg| arg == "--smoke") {
        std::process::exit(smoke());
    }
    // Windows rounds a 16 ms wait to its 15.6 ms tick without this; spike P3 needed
    // timeBeginPeriod(1) to keep a 60 fps cadence.
    #[cfg(windows)]
    {
        #[link(name = "winmm")]
        unsafe extern "system" {
            fn timeBeginPeriod(period: u32) -> u32;
        }
        unsafe { timeBeginPeriod(1) };
    }
    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("kubeterm: event loop: {error}");
            std::process::exit(1);
        }
    };
    let mut app = App { running: None };
    if let Err(error) = event_loop.run_app(&mut app) {
        eprintln!("kubeterm: {error}");
        std::process::exit(1);
    }
}
