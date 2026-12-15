//! One OS window and its tabs.
//!
//! The window loop lives in `main`; this module owns everything that is per-window:
//! the softbuffer surface, its egui context, the terminal canvas, the tab list, and
//! the dialogs. Tabs (sessions) move between windows on drag, so a window just owns
//! a `Vec<Tab>`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::Window;

use crate::canvas::Canvas;
use crate::config;
use crate::drag::WindowArea;
use crate::session::Session;
use crate::term::CellData;

/// Height of the tab bar in logical pixels.
pub(crate) const BAR_HEIGHT: f32 = 30.0;
const FONT_SIZE: f32 = 14.0;

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

/// A session plus the stable id a drag can refer to while the tab list changes.
pub(crate) struct Tab {
    pub(crate) id: u64,
    pub(crate) session: Session,
}

/// The label that follows the pointer while a tab is being dragged.
pub(crate) struct Ghost {
    pub(crate) title: String,
    pub(crate) pos: egui::Pos2,
}

/// Something the window needs the application to do because it reaches across
/// windows.
pub(crate) enum WindowAction {
    StartDrag {
        tab_id: u64,
        title: String,
        /// Pointer position inside the client area, in egui points.
        local: (f32, f32),
    },
}

pub(crate) enum Open {
    Local,
    Connection(usize),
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

pub(crate) struct WindowState {
    /// The app-owned number used by the drag hit test (winit WindowId is opaque).
    pub(crate) num_id: u64,
    pub(crate) window: Arc<Window>,
    pub(crate) egui_state: egui_winit::State,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active: usize,
    pub(crate) next_frame: Instant,
    pub(crate) modifiers: ModifiersState,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    egui_ctx: egui::Context,
    render: EguiSoftwareRender,
    canvas: Option<Canvas>,
    font: Arc<Vec<u8>>,
    cjk: Option<Arc<Vec<u8>>>,
    screen: Vec<Vec<CellData>>,
    previous_screen: Option<Vec<Vec<CellData>>>,
    last_size: (usize, usize),
    import: Option<ImportDialog>,
    logs: Option<LogDialog>,
    new_tab: bool,
    /// The drop happened in another window, so egui never saw the button release.
    cancel_pointer: bool,
    /// Output arrived since the last paint: the visible screen must be redrawn.
    terminal_dirty: bool,
}

impl WindowState {
    pub(crate) fn new(
        window: Window,
        num_id: u64,
        font: Arc<Vec<u8>>,
        cjk: Option<Arc<Vec<u8>>>,
    ) -> Result<WindowState, String> {
        let window = Arc::new(window);
        let context = softbuffer::Context::new(window.clone())
            .map_err(|error| format!("softbuffer: {error}"))?;
        let surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|error| format!("softbuffer surface: {error}"))?;
        let egui_ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        if let Some(cjk) = cjk.as_ref() {
            fonts.font_data.insert(
                "cjk".into(),
                Arc::new(egui::FontData::from_owned((**cjk).clone())),
            );
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push("cjk".into());
            }
        }
        egui_ctx.set_fonts(fonts);
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            None,
            None,
            None,
        );
        let mut state = WindowState {
            num_id,
            window,
            egui_state,
            tabs: Vec::new(),
            active: 0,
            next_frame: Instant::now(),
            modifiers: ModifiersState::empty(),
            surface,
            egui_ctx,
            render: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
            canvas: None,
            font,
            cjk,
            screen: Vec::new(),
            previous_screen: None,
            last_size: (0, 0),
            import: None,
            logs: None,
            new_tab: false,
            cancel_pointer: false,
            terminal_dirty: false,
        };
        state.ensure_canvas();
        Ok(state)
    }

    /// The client area and tab-bar height in physical pixels, for drag hit testing.
    pub(crate) fn area(&self) -> Option<WindowArea> {
        let origin = self.window.inner_position().ok()?;
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        Some(WindowArea {
            id: self.num_id,
            rect: crate::drag::Rect {
                x: origin.x,
                y: origin.y,
                width: size.width as i32,
                height: size.height as i32,
            },
            tab_bar_px: (BAR_HEIGHT * scale).round() as i32,
        })
    }

    /// How many cells fit under the tab bar.
    pub(crate) fn grid_size(&self) -> (usize, usize) {
        let size = self.window.inner_size();
        let ppp = self.window.scale_factor() as f32;
        let width = size.width as usize;
        let height = (size.height as f32 - BAR_HEIGHT * ppp).max(1.0) as usize;
        let (cell_w, cell_h) = self.font_cell();
        ((width / cell_w).max(8), (height / cell_h).max(2))
    }

    fn font_cell(&self) -> (usize, usize) {
        // Matches Canvas::new: the advance of M and the line height at FONT_SIZE.
        let px = FONT_SIZE;
        match self.canvas.as_ref() {
            Some(canvas) => (canvas.cell_w, canvas.cell_h),
            None => ((px * 0.6) as usize, (px * 1.2) as usize),
        }
    }

    pub(crate) fn ensure_canvas(&mut self) {
        let size = self.window.inner_size();
        let ppp = self.window.scale_factor() as f32;
        let width = size.width as usize;
        let height = (size.height as f32 - BAR_HEIGHT * ppp).max(1.0) as usize;
        let needs_new = match &self.canvas {
            Some(canvas) => canvas.width != width || canvas.height != height,
            None => true,
        };
        if needs_new {
            let canvas = Canvas::new(
                width,
                height,
                &self.font,
                self.cjk.as_ref().map(|bytes| bytes.as_slice()),
                FONT_SIZE,
            );
            self.canvas = Some(canvas);
            self.last_size = (width, height);
        }
        // Every tab follows the window size, not only the visible one: a tab moved
        // to a differently sized window must redraw correctly when it is activated.
        let (cols, rows) = self.grid_size();
        for tab in self.tabs.iter_mut() {
            tab.session.resize(cols, rows);
        }
    }

    fn push_session(&mut self, session: Session) {
        let id = NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed);
        self.tabs.push(Tab { id, session });
        self.active = self.tabs.len() - 1;
    }

    /// Adds a tab that already exists (a dragged tab, or a fresh session).
    pub(crate) fn add_tab(&mut self, tab: Tab) {
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    /// Removes a tab by its stable id, keeping `active` on a valid tab.
    pub(crate) fn take_tab(&mut self, tab_id: u64) -> Option<Tab> {
        let index = self.tabs.iter().position(|tab| tab.id == tab_id)?;
        let tab = self.tabs.remove(index);
        self.active = active_after_removal(self.active, index, self.tabs.len());
        Some(tab)
    }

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
            Ok(session) => self.push_session(session),
            Err(error) => eprintln!("kubeterm: could not open a session: {error}"),
        }
        self.refresh_title();
    }

    /// What a brand-new window starts with.
    pub(crate) fn open_first_tab(&mut self) {
        let (cols, rows) = self.grid_size();
        if let Some(first) = config::load_connections().first() {
            match Session::connection(first, cols, rows) {
                Ok(session) => self.push_session(session),
                Err(error) => eprintln!("kubeterm: could not open {}: {error}", first.file.name),
            }
        }
        if self.tabs.is_empty() {
            self.open_tab(Open::Local);
        }
        self.ensure_canvas();
        self.redraw_active();
        self.refresh_title();
    }

    /// Drains every session's pty: a log pane in the background must keep reading or
    /// its child blocks on a full pipe. Returns true when the active tab got output
    /// (the caller then wants a repaint).
    pub(crate) fn pump(&mut self) -> bool {
        let mut active_got_output = false;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let got = tab.session.pump();
            if got && index == self.active {
                active_got_output = true;
            }
        }
        if active_got_output {
            self.terminal_dirty = true;
        }
        active_got_output
    }

    /// Paints one frame, handles the UI inside it, and reports actions that reach
    /// across windows (starting a tab drag).
    pub(crate) fn paint(&mut self, ghost: Option<Ghost>) -> Option<WindowAction> {
        self.ensure_canvas();
        self.pump();
        let dirty = self.terminal_dirty;
        self.terminal_dirty = false;
        if dirty {
            if let Some(tab) = self.tabs.get(self.active) {
                tab.session.snapshot(&mut self.screen);
                let cursor = tab.session.terminal.cursor();
                if let Some(canvas) = self.canvas.as_mut() {
                    canvas.draw_screen(&self.screen, self.previous_screen.as_deref());
                    canvas.draw_cursor(cursor.0, cursor.1, false);
                }
                self.previous_screen = Some(self.screen.clone());
            }
        }

        let size = self.window.inner_size();
        let width =
            std::num::NonZeroU32::new(size.width).unwrap_or(std::num::NonZeroU32::new(1).unwrap());
        let height =
            std::num::NonZeroU32::new(size.height).unwrap_or(std::num::NonZeroU32::new(1).unwrap());
        if self.surface.resize(width, height).is_err() {
            return None;
        }
        let Ok(mut buffer) = self.surface.buffer_mut() else {
            return None;
        };
        let (w, h) = (width.get() as usize, height.get() as usize);

        // egui paints the tab bar only.
        let mut raw_input = self.egui_state.take_egui_input(&self.window);
        if self.cancel_pointer {
            self.cancel_pointer = false;
            // The drag ended over another window (or outside every window), so this
            // window never received the release. Clear egui's pointer state.
            raw_input.events.push(egui::Event::PointerGone);
        }
        let titles: Vec<(u64, String)> = self
            .tabs
            .iter()
            .map(|tab| (tab.id, tab.session.identity.name.clone()))
            .collect();
        let active = self.active;
        let mut switched: Option<usize> = None;
        let mut drag_start: Option<(u64, String, (f32, f32))> = None;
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
                        for (index, (tab_id, title)) in titles.iter().enumerate() {
                            let label = egui::Button::new(title.as_str())
                                .selected(index == active)
                                .sense(egui::Sense::click_and_drag());
                            let response = ui.add(label);
                            if response.clicked() {
                                switched = Some(index);
                            }
                            if response.drag_started_by(egui::PointerButton::Primary) {
                                let local = response
                                    .interact_pointer_pos()
                                    .map(|pos| (pos.x, pos.y))
                                    .unwrap_or((0.0, 0.0));
                                drag_start = Some((*tab_id, title.clone(), local));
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
            if let Some(ghost) = ghost.as_ref() {
                egui::Area::new(egui::Id::new("drag-ghost"))
                    .order(egui::Order::Tooltip)
                    .fixed_pos(ghost.pos)
                    .interactable(false)
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.label(ghost.title.as_str());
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
        // the terminal pixels.
        let ppp = self.window.scale_factor() as f32;
        let bar_px = (BAR_HEIGHT * ppp).round() as usize;
        // softbuffer hands back the previous frame's pixels and the egui software
        // renderer only blends non-transparent shapes, so nothing else clears the tab
        // bar. Without this, removed tabs and the drag ghost stay painted there.
        let clear = bar_px.min(h) * w;
        bytes[..clear].fill([12, 12, 14, 255]);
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
            if let Some(tab) = self.tabs.get(self.active) {
                tab.session.snapshot(&mut self.screen);
                let cursor = tab.session.terminal.cursor();
                if let Some(canvas) = self.canvas.as_mut() {
                    canvas.draw_screen(&self.screen, self.previous_screen.as_deref());
                    canvas.draw_cursor(cursor.0, cursor.1, false);
                }
                self.previous_screen = Some(self.screen.clone());
            }
            self.terminal_dirty = false;
            self.refresh_title();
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
                if let Some(dialog) = self.logs.as_mut() {
                    dialog.pod = pod;
                }
                self.next_frame = Instant::now();
                return None;
            };
            let (cols, rows) = self.grid_size();
            match Session::logs(connection, namespace.trim(), pod.trim(), cols, rows) {
                Ok(session) => {
                    self.push_session(session);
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
                            self.push_session(session);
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
        if let Some(index) = close_tab {
            if index < self.tabs.len() {
                self.tabs[index].session.kill();
                self.tabs.remove(index);
                if self.active >= self.tabs.len() {
                    self.active = self.tabs.len().saturating_sub(1);
                }
                if self.tabs.is_empty() {
                    self.open_tab(Open::Local);
                }
                self.refresh_title();
            }
        }

        // Terminal output wakes the window through `pump` in the event loop, so this
        // frame only needs to honour egui's own animation/repaint request. Without
        // this cap an idle window would repaint at 60 fps just because a shell is
        // alive, and every extra window would add that cost over RDP.
        let egui_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|output| output.repaint_delay)
            .unwrap_or(Duration::from_secs(1));
        self.next_frame = Instant::now() + egui_delay.min(Duration::from_millis(200));

        if let Some((tab_id, title, local)) = drag_start {
            self.next_frame = Instant::now();
            return Some(WindowAction::StartDrag {
                tab_id,
                title,
                local,
            });
        }
        None
    }

    /// The window title names the active tab cluster, so a glance at the taskbar
    /// still says which cluster (design D16).
    pub(crate) fn refresh_title(&self) {
        match self.tabs.get(self.active) {
            Some(tab) => {
                let mut title = tab.session.identity.name.clone();
                if let Some(namespace) = &tab.session.identity.namespace {
                    title.push_str(&format!(" · {namespace}"));
                }
                title.push_str(" — kubeterm");
                self.window.set_title(&title);
            }
            None => self.window.set_title("kubeterm"),
        }
    }

    fn close_active(&mut self) {
        if let Some(tab) = self.tabs.get(self.active) {
            tab.session.kill();
        }
        if self.tabs.is_empty() {
            return;
        }
        self.tabs.remove(self.active);
        self.active = active_after_removal(self.active, self.active, self.tabs.len());
        if self.tabs.is_empty() {
            self.open_tab(Open::Local);
        }
        self.redraw_active();
        self.refresh_title();
    }

    pub(crate) fn redraw_active(&mut self) {
        self.screen.clear();
        if let Some(tab) = self.tabs.get(self.active) {
            tab.session.snapshot(&mut self.screen);
            let cursor = tab.session.terminal.cursor();
            if let Some(canvas) = self.canvas.as_mut() {
                canvas.draw_screen(&self.screen, None);
                canvas.draw_cursor(cursor.0, cursor.1, false);
            }
        }
        self.terminal_dirty = false;
        self.next_frame = Instant::now();
    }

    /// Tells the next frame that egui missed the mouse release while a drag ended
    /// outside this window.
    pub(crate) fn cancel_egui_pointer(&mut self) {
        self.cancel_pointer = true;
    }

    pub(crate) fn key(&mut self, event: &KeyEvent) {
        if event.state != ElementState::Pressed {
            return;
        }
        // App-level chords use Ctrl+Shift, so the plain Ctrl chords stay with the
        // shell (design D15, motty arbitration rule).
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
            if !self.tabs.is_empty() {
                self.active = (self.active + 1) % self.tabs.len();
                self.redraw_active();
                self.refresh_title();
            }
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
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
            tab.session.write(&bytes);
            self.next_frame = Instant::now();
        }
    }
}

/// Where the active index lands after removing `removed` when `remaining` tabs
/// are left: keep the same tab when possible, otherwise move to the last one.
fn active_after_removal(active: usize, removed: usize, remaining: usize) -> usize {
    if remaining == 0 {
        0
    } else if removed < active {
        active - 1
    } else if active >= remaining {
        remaining - 1
    } else {
        active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_tab_before_the_active_one_keeps_the_same_session() {
        assert_eq!(active_after_removal(2, 0, 2), 1);
    }

    #[test]
    fn removing_the_active_last_tab_selects_the_previous_one() {
        assert_eq!(active_after_removal(2, 2, 2), 1);
        assert_eq!(active_after_removal(0, 0, 0), 0);
    }

    #[test]
    fn removing_a_tab_after_the_active_one_keeps_its_index() {
        assert_eq!(active_after_removal(0, 2, 2), 0);
    }
}
