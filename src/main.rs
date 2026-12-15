//! kubeterm: a kubectl client for a Windows Server 2016 jump host.
//!
//! The window loop is ours (winit + egui-winit + softbuffer), the terminal grid is
//! painted on its own canvas, and egui only draws the chrome above it. That split is
//! what spike P3 measured: a full egui paint of a terminal grid costs an order of
//! magnitude more than the canvas.
//!
//! Multiple windows share one event loop. Tabs live inside a window; dragging one
//! across a tab bar or out of every window moves the session between windows (design
//! D6, section 7.4). The pointer is polled globally on Windows because a release
//! outside every window never reaches the window that started the drag.

mod canvas;
mod clipboard;
mod config;
mod drag;
mod icons;
mod layout;
mod logs;
mod pointer;
mod pty;
mod schemes;
mod session;
mod single;
mod term;
mod theme;
mod window;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use canvas::Canvas;
use drag::{DropTarget, Point};
use session::Session;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{CursorIcon, Window, WindowId};

use window::{Ghost, WindowAction, WindowState, BAR_HEIGHT};

const DEFAULT_WINDOW: (f64, f64) = (1280.0, 800.0);

/// Messages sent by a second launch through the single-instance pipe (D7).
#[derive(Debug, Clone)]
enum InstanceMessage {
    Activate,
    OpenConnection(String),
}

/// A tab being dragged: where it came from, which tab, and the latest pointer.
struct Drag {
    source: WindowId,
    tab_id: u64,
    title: String,
    pointer: Point,
}

struct App {
    windows: HashMap<WindowId, WindowState>,
    /// Window order, bottom-to-top (the last entry receives overlapping drops).
    order: Vec<WindowId>,
    next_window_id: u64,
    font: Option<Arc<fontdue::Font>>,
    cjk: Option<Arc<Vec<u8>>>,
    drag: Option<Drag>,
    layout_dirty: bool,
}

impl App {
    fn new() -> App {
        App {
            windows: HashMap::new(),
            order: Vec::new(),
            next_window_id: 1,
            font: None,
            cjk: None,
            drag: None,
            layout_dirty: false,
        }
    }

    /// Creates an empty window (no tabs yet) and returns its winit id.
    fn create_window_shell(
        &mut self,
        event_loop: &ActiveEventLoop,
        position: Option<PhysicalPosition<i32>>,
        centered: bool,
        size: Option<(u32, u32)>,
    ) -> Result<WindowId, String> {
        // Centre on the primary monitor for the first window: Windows picks an
        // arbitrary spot otherwise, and on a 1440x900 RDP desktop that can put the
        // window off-screen.
        let mut attributes = Window::default_attributes()
            .with_title("kubeterm")
            .with_decorations(false)
            .with_inner_size(LogicalSize::new(DEFAULT_WINDOW.0, DEFAULT_WINDOW.1));
        // The title bar is drawn inside the client area; ask DWM for a drop
        // shadow so the borderless window still reads as a window.
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attributes = attributes.with_undecorated_shadow(true);
        }
        if let Some((width, height)) = size {
            attributes =
                attributes.with_inner_size(PhysicalSize::new(width.max(320), height.max(200)));
        }
        if let Some(position) = position {
            attributes = attributes.with_position(position);
        } else if centered {
            if let Some(monitor) = event_loop.primary_monitor() {
                let size = monitor.size();
                let origin = monitor.position();
                let scale = window_scale(event_loop);
                let width = (DEFAULT_WINDOW.0 * scale) as i32;
                let height = (DEFAULT_WINDOW.1 * scale) as i32;
                let x = origin.x + (size.width as i32 - width).max(0) / 2;
                let y = origin.y + (size.height as i32 - height).max(0) / 2;
                attributes = attributes.with_position(PhysicalPosition::new(x, y));
            }
        }
        let window = event_loop
            .create_window(attributes)
            .map_err(|error| format!("could not create the window: {error}"))?;
        fit_window_to_work_area(&window);
        let window_id = window.id();
        let num_id = self.next_window_id;
        self.next_window_id += 1;
        let font = self
            .font
            .clone()
            .ok_or_else(|| "terminal font is not loaded".to_string())?;
        let state = WindowState::new(window, num_id, font, self.cjk.clone())?;
        self.windows.insert(window_id, state);
        self.order.push(window_id);
        Ok(window_id)
    }

    fn raise(&mut self, window_id: WindowId) {
        self.order.retain(|id| *id != window_id);
        self.order.push(window_id);
    }

    fn window_by_num(&self, num_id: u64) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|(_, win)| win.num_id == num_id)
            .map(|(id, _)| *id)
    }

    /// The drag label for whichever window is under the pointer (topmost only).
    fn ghost_for(&self, window_id: WindowId) -> Option<Ghost> {
        let drag = self.drag.as_ref()?;
        let top = self
            .order
            .iter()
            .rev()
            .find(|id| {
                self.windows
                    .get(id)
                    .and_then(|win| win.area())
                    .map(|area| area.rect.contains(drag.pointer))
                    .unwrap_or(false)
            })?
            .to_owned();
        if top != window_id {
            return None;
        }
        let win = self.windows.get(&window_id)?;
        let origin = win.window.inner_position().ok()?;
        let scale = win.window.scale_factor() as f32;
        Some(Ghost {
            title: drag.title.clone(),
            pos: egui::pos2(
                (drag.pointer.x - origin.x) as f32 / scale + 10.0,
                (drag.pointer.y - origin.y) as f32 / scale + 10.0,
            ),
        })
    }

    fn handle_action(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        action: WindowAction,
    ) {
        match action {
            WindowAction::StartDrag {
                tab_id,
                title,
                local,
            } => {
                let pointer = {
                    let Some(win) = self.windows.get_mut(&window_id) else {
                        return;
                    };
                    if let Some(index) = win.tabs.iter().position(|tab| tab.id == tab_id) {
                        win.active = index;
                        win.refresh_title();
                        win.redraw_active();
                    }
                    match pointer::global_pointer() {
                        Some((x, y, _)) => Point { x, y },
                        None => {
                            let origin = win
                                .window
                                .inner_position()
                                .ok()
                                .unwrap_or(PhysicalPosition::new(0, 0));
                            let scale = win.window.scale_factor() as f32;
                            Point {
                                x: origin.x + (local.0 * scale) as i32,
                                y: origin.y + (local.1 * scale) as i32,
                            }
                        }
                    }
                };
                self.drag = Some(Drag {
                    source: window_id,
                    tab_id,
                    title,
                    pointer,
                });
                for win in self.windows.values() {
                    win.window.set_cursor(CursorIcon::Grabbing);
                    win.window.request_redraw();
                }
            }
            WindowAction::StartWindowDrag => {
                if let Some(win) = self.windows.get(&window_id) {
                    let _ = win.window.drag_window();
                }
            }
            WindowAction::Close => {
                self.close_window(event_loop, window_id);
            }
        }
    }

    /// Ends a drag at `pointer`: merge into a tab bar, make a new window, or return
    /// the tab to where it was.
    fn finish_drag(&mut self, event_loop: &ActiveEventLoop, pointer: Point) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        for win in self.windows.values() {
            win.window.set_cursor(CursorIcon::Default);
        }
        let Some(source_num) = self.windows.get(&drag.source).map(|win| win.num_id) else {
            return;
        };
        let mut areas = Vec::new();
        for id in &self.order {
            if let Some(win) = self.windows.get(id) {
                if let Some(area) = win.area() {
                    areas.push(area);
                }
            }
        }
        let target = drag::hit_test(pointer, source_num, &areas);
        if target != DropTarget::Stay {
            if let Some(win) = self.windows.get_mut(&drag.source) {
                win.cancel_egui_pointer();
            }
        }
        match target {
            DropTarget::Stay => {}
            DropTarget::Merge(target_num) => {
                self.merge_tab(event_loop, drag.source, drag.tab_id, target_num)
            }
            DropTarget::NewWindow => {
                self.spawn_window_with_tab(event_loop, drag.source, drag.tab_id, pointer)
            }
        }
    }

    fn merge_tab(
        &mut self,
        event_loop: &ActiveEventLoop,
        source: WindowId,
        tab_id: u64,
        target_num: u64,
    ) {
        let Some(target_id) = self.window_by_num(target_num) else {
            return;
        };
        if target_id == source {
            return;
        }
        let Some(tab) = self
            .windows
            .get_mut(&source)
            .and_then(|win| win.take_tab(tab_id))
        else {
            return;
        };
        let source_empty = self
            .windows
            .get(&source)
            .map(|win| win.tabs.is_empty())
            .unwrap_or(true);
        if let Some(target) = self.windows.get_mut(&target_id) {
            target.add_tab(tab);
            target.update_layout();
            target.redraw_active();
            target.refresh_title();
            target.window.focus_window();
        }
        if source_empty {
            self.close_window(event_loop, source);
        } else if let Some(win) = self.windows.get_mut(&source) {
            win.update_layout();
            win.redraw_active();
            win.refresh_title();
        }
        self.layout_dirty = true;
        self.raise(target_id);
    }

    /// Gives a dragged tab a window of its own at the pointer. If there is nothing
    /// to move (the tab vanished), the new window is closed again.
    fn spawn_window_with_tab(
        &mut self,
        event_loop: &ActiveEventLoop,
        source: WindowId,
        tab_id: u64,
        pointer: Point,
    ) {
        let scale = self
            .windows
            .get(&source)
            .map(|win| win.window.scale_factor())
            .unwrap_or(1.0);
        let x = pointer.x - (120.0 * scale) as i32;
        let y = pointer.y - (BAR_HEIGHT * 0.5 * scale as f32) as i32;
        let new_id = match self.create_window_shell(
            event_loop,
            Some(PhysicalPosition::new(x, y)),
            false,
            None,
        ) {
            Ok(id) => id,
            Err(error) => {
                eprintln!("kubeterm: {error}");
                return;
            }
        };
        let tab = self
            .windows
            .get_mut(&source)
            .and_then(|win| win.take_tab(tab_id));
        let Some(tab) = tab else {
            self.close_window(event_loop, new_id);
            return;
        };
        let source_empty = self
            .windows
            .get(&source)
            .map(|win| win.tabs.is_empty())
            .unwrap_or(true);
        if let Some(new_win) = self.windows.get_mut(&new_id) {
            new_win.add_tab(tab);
            new_win.update_layout();
            new_win.redraw_active();
            new_win.refresh_title();
            new_win.window.focus_window();
        }
        if source_empty {
            self.close_window(event_loop, source);
        } else if let Some(win) = self.windows.get_mut(&source) {
            win.update_layout();
            win.redraw_active();
            win.refresh_title();
        }
        self.layout_dirty = true;
        self.raise(new_id);
    }

    /// Kills every session in the window and drops it. The event loop ends when the
    /// last window is gone.
    fn close_window(&mut self, event_loop: &ActiveEventLoop, window_id: WindowId) {
        if self.windows.len() == 1 {
            if let Some(win) = self.windows.get(&window_id) {
                let saved = config::SavedLayout {
                    windows: vec![win.saved_window()],
                };
                if let Err(error) = config::save_layout(&saved) {
                    eprintln!("kubeterm: could not save layout: {error}");
                }
            }
        }
        let Some(win) = self.windows.remove(&window_id) else {
            return;
        };
        win.kill_all();
        self.order.retain(|id| *id != window_id);
        if self
            .drag
            .as_ref()
            .map(|drag| drag.source == window_id)
            .unwrap_or(false)
        {
            self.drag = None;
            for other in self.windows.values() {
                other.window.set_cursor(CursorIcon::Default);
            }
        }
        if self.windows.is_empty() {
            event_loop.exit();
        } else {
            self.layout_dirty = true;
        }
    }
}

impl ApplicationHandler<InstanceMessage> for App {
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: InstanceMessage) {
        match event {
            InstanceMessage::Activate => {
                if let Some(id) = self.order.last().copied() {
                    if let Some(win) = self.windows.get(&id) {
                        win.window.set_minimized(false);
                        win.window.focus_window();
                        win.window.request_redraw();
                    }
                }
            }
            InstanceMessage::OpenConnection(slug) => {
                let connection = config::load_connections()
                    .into_iter()
                    .find(|connection| connection.slug == slug);
                if let Some(connection) = connection {
                    if let Some(id) = self.order.last().copied() {
                        if let Some(win) = self.windows.get_mut(&id) {
                            win.open_connection(connection);
                            win.window.set_minimized(false);
                            win.window.focus_window();
                        }
                    }
                } else {
                    eprintln!("kubeterm: no connection with slug {slug}");
                }
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if !self.windows.is_empty() {
            return;
        }
        // The terminal uses the bundled monospace CJK font (2:1 advances); egui
        // chrome keeps its own Latin font and gets the bundled CJK as fallback.
        // Parse the terminal font once and share it with every pane/window.
        let font_bytes = config::terminal_font();
        let parsed = Canvas::parse_font(&font_bytes)
            .or_else(|| Canvas::parse_font(config::bundled_font()))
            .expect("embedded font");
        self.font = Some(Arc::new(parsed));
        self.cjk = config::cjk_font().map(Arc::new);
        // Restore the last tab/pane structure (design D13). Sessions are fresh; the
        // saved layout only knows connections, splits and ratios.
        let saved = config::load_layout();
        let connections = config::load_connections();
        let mut restored_any = false;
        for (index, saved_window) in saved.windows.iter().enumerate() {
            let position = saved_window_position(event_loop, saved_window, index);
            let centered = position.is_none();
            let saved_size = match (saved_window.width, saved_window.height) {
                (Some(width), Some(height)) => Some((width, height)),
                _ => None,
            };
            match self.create_window_shell(event_loop, position, centered, saved_size) {
                Ok(window_id) => {
                    restored_any = true;
                    if let Some(win) = self.windows.get_mut(&window_id) {
                        win.restore_tabs(saved_window, &connections);
                        if win.tabs.is_empty() {
                            win.open_first_tab();
                        }
                        win.window.request_redraw();
                    }
                }
                Err(error) => eprintln!("kubeterm: {error}"),
            }
        }
        if !restored_any {
            let window_id = match self.create_window_shell(event_loop, None, true, None) {
                Ok(id) => id,
                Err(error) => {
                    eprintln!("kubeterm: {error}");
                    event_loop.exit();
                    return;
                }
            };
            if let Some(win) = self.windows.get_mut(&window_id) {
                win.open_first_tab();
                win.window.request_redraw();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if !self.windows.contains_key(&window_id) {
            return;
        }
        match &event {
            WindowEvent::RedrawRequested => {
                let ghost = self.ghost_for(window_id);
                let action = self
                    .windows
                    .get_mut(&window_id)
                    .and_then(|win| win.paint(ghost));
                if let Some(action) = action {
                    self.handle_action(event_loop, window_id, action);
                }
                if let Some(win) = self.windows.get(&window_id) {
                    if Instant::now() >= win.next_frame {
                        win.window.request_redraw();
                    }
                }
                return;
            }
            WindowEvent::CloseRequested => {
                self.close_window(event_loop, window_id);
                return;
            }
            WindowEvent::Focused(true) => {
                self.raise(window_id);
            }
            WindowEvent::Resized(_) => {
                if let Some(win) = self.windows.get_mut(&window_id) {
                    win.next_frame = Instant::now();
                }
                self.layout_dirty = true;
            }
            WindowEvent::Moved(_) => {
                if let Some(win) = self.windows.get_mut(&window_id) {
                    win.next_frame = Instant::now();
                }
                self.layout_dirty = true;
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                if let Some(win) = self.windows.get_mut(&window_id) {
                    win.modifiers = modifiers.state();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // Wheel belongs to the terminal when the pointer is below the tab bar.
                let lines = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => *y as f32 * 3.0,
                    winit::event::MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 20.0,
                };
                if lines != 0.0 {
                    if let Some(win) = self.windows.get_mut(&window_id) {
                        win.scroll_at_pointer(lines.round() as isize);
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let Some(win) = self.windows.get_mut(&window_id) {
                    win.key(event);
                    win.next_frame = Instant::now();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(win) = self.windows.get_mut(&window_id) {
                    win.cursor_moved((position.x, position.y));
                }
                // Fallback for platforms without a global pointer: a move over any
                // window gives the pointer in that window local physical pixels.
                if self.drag.is_some() {
                    if let Some(win) = self.windows.get(&window_id) {
                        if let Ok(origin) = win.window.inner_position() {
                            if let Some(drag) = self.drag.as_mut() {
                                drag.pointer = Point {
                                    x: origin.x + position.x as i32,
                                    y: origin.y + position.y as i32,
                                };
                            }
                        }
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if self.drag.is_none() {
                    if let Some(win) = self.windows.get_mut(&window_id) {
                        win.mouse_pressed();
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(win) = self.windows.get_mut(&window_id) {
                    win.mouse_released();
                }
                if self.drag.is_some() {
                    let pointer = pointer::global_pointer()
                        .map(|(x, y, _)| Point { x, y })
                        .or_else(|| self.drag.as_ref().map(|drag| drag.pointer));
                    if let Some(pointer) = pointer {
                        self.finish_drag(event_loop, pointer);
                    }
                }
            }
            _ => {}
        }
        if let Some(win) = self.windows.get_mut(&window_id) {
            let response = win.egui_state.on_window_event(&win.window, &event);
            if response.repaint {
                win.window.request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        // While a tab or divider is dragged, poll the real pointer: releases over
        // another window or outside every window never reach the source window.
        let splitting = self.windows.values().any(|win| win.pointer_dragging());
        if self.drag.is_some() || splitting {
            if let Some((x, y, down)) = pointer::global_pointer() {
                let screen = Point { x, y };
                if self.drag.is_some() {
                    let mut moved = false;
                    if let Some(drag) = self.drag.as_mut() {
                        if drag.pointer != screen {
                            drag.pointer = screen;
                            moved = true;
                        }
                    }
                    if moved {
                        for win in self.windows.values() {
                            win.window.request_redraw();
                        }
                    }
                    if !down {
                        self.finish_drag(event_loop, screen);
                        if self.windows.is_empty() {
                            return;
                        }
                    }
                }
                let splitting = self.windows.values().any(|win| win.pointer_dragging());
                if splitting {
                    for win in self.windows.values_mut() {
                        if win.pointer_dragging() {
                            let changed = win.drag_pointer_to(screen);
                            if changed {
                                win.window.request_redraw();
                            }
                            if !down {
                                win.end_pointer_drag();
                                win.window.request_redraw();
                            }
                        }
                    }
                }
            }
        }
        if self.windows.is_empty() {
            event_loop.exit();
            return;
        }
        if self.layout_dirty || self.windows.values().any(|win| win.layout_dirty) {
            let saved = config::SavedLayout {
                windows: self
                    .order
                    .iter()
                    .filter_map(|id| self.windows.get(id).map(|win| win.saved_window()))
                    .collect(),
            };
            if let Err(error) = config::save_layout(&saved) {
                eprintln!("kubeterm: could not save layout: {error}");
            }
            self.layout_dirty = false;
            for win in self.windows.values_mut() {
                win.layout_dirty = false;
            }
        }
        // Drain every window's ptys even when no frame is due; a window whose active
        // terminal produced output asks for a repaint. The 16 ms base wake is the pty
        // poll interval, not a repaint cadence: pumping without painting is cheap, and
        // it keeps background windows alive without each window repainting at 60 fps.
        let mut wake = now + Duration::from_millis(16);
        for win in self.windows.values_mut() {
            if win.pump() {
                win.window.request_redraw();
                win.next_frame = Instant::now();
            }
            if win.next_frame <= now {
                win.window.request_redraw();
            }
            wake = wake.min(win.next_frame);
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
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

/// Restores the saved outer window position if its top-left corner still lies on
/// an available monitor; otherwise falls back to the old centered/cascade layout.
fn saved_window_position(
    event_loop: &ActiveEventLoop,
    saved: &config::SavedWindow,
    index: usize,
) -> Option<PhysicalPosition<i32>> {
    if let (Some(x), Some(y)) = (saved.x, saved.y) {
        let on_monitor = event_loop.available_monitors().any(|monitor| {
            let origin = monitor.position();
            let size = monitor.size();
            x >= origin.x
                && y >= origin.y
                && x < origin.x + size.width as i32
                && y < origin.y + size.height as i32
        });
        if on_monitor {
            return Some(PhysicalPosition::new(x, y));
        }
    }
    if index == 0 {
        None
    } else {
        event_loop.primary_monitor().map(|monitor| {
            let scale = monitor.scale_factor();
            let origin = monitor.position();
            let x = origin.x + ((80.0 + index as f64 * 30.0) * scale) as i32;
            let y = origin.y + ((60.0 + index as f64 * 30.0) * scale) as i32;
            PhysicalPosition::new(x, y)
        })
    }
}

/// The primary screen's work area (the monitor minus the taskbar / dock), in
/// physical pixels. Windows only gives this through SystemParametersInfo.
#[cfg(windows)]
fn screen_work_area() -> Option<(i32, i32, i32, i32)> {
    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    unsafe extern "system" {
        fn SystemParametersInfoW(
            action: u32,
            param: u32,
            out: *mut std::ffi::c_void,
            win_ini: u32,
        ) -> i32;
    }
    const SPI_GETWORKAREA: u32 = 0x0030;
    let mut rect = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: SPI_GETWORKAREA fills the caller's RECT in physical pixels; 0 = read.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut rect as *mut Rect as *mut std::ffi::c_void,
            0,
        )
    };
    if ok == 0 {
        return None;
    }
    Some((
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    ))
}

#[cfg(not(windows))]
fn screen_work_area() -> Option<(i32, i32, i32, i32)> {
    None
}

/// Keeps a freshly created/restored window inside the working area. Centering on
/// the full monitor put a 1280x800 window's bottom edge behind the 40 px taskbar
/// (the pane status strip at the bottom was then invisible). Only windows whose
/// centre is on the primary monitor are clamped; SPI_GETWORKAREA is per-primary.
fn fit_window_to_work_area(window: &Window) {
    let Some((wx, wy, ww, wh)) = screen_work_area() else {
        return;
    };
    let Ok(pos) = window.outer_position() else {
        return;
    };
    let size = window.outer_size();
    let (ow, oh) = (size.width as i32, size.height as i32);
    let (cx, cy) = (pos.x + ow / 2, pos.y + oh / 2);
    if cx < wx || cx >= wx + ww || cy < wy || cy >= wy + wh {
        return;
    }
    let x = pos.x.min(wx + ww - ow).max(wx);
    let y = pos.y.min(wy + wh - oh).max(wy);
    if (x, y) != (pos.x, pos.y) {
        let _ = window.set_outer_position(PhysicalPosition::new(x, y));
    }
}

/// The monitor scale factor, used to place the window in physical pixels.
fn window_scale(event_loop: &ActiveEventLoop) -> f64 {
    // winit replaces primary_monitor().scale_factor() with the monitor scale; it
    // is only needed before a window exists, so a plain 1.0 fallback is fine.
    event_loop
        .primary_monitor()
        .map(|monitor| monitor.scale_factor())
        .unwrap_or(1.0)
}

/// The exe is a console-subsystem binary so `--smoke` can print to a pipe; a normal
/// GUI launch would also open a console window behind the app. Hide it.
#[cfg(windows)]
fn hide_console_window() {
    unsafe extern "system" {
        fn GetConsoleWindow() -> *mut std::ffi::c_void;
        fn ShowWindow(window: *mut std::ffi::c_void, command: i32) -> i32;
    }
    // SAFETY: plain Win32 handle call; SW_HIDE = 0. No-op without a console.
    unsafe {
        let console = GetConsoleWindow();
        if !console.is_null() {
            ShowWindow(console, 0);
        }
    }
}

#[cfg(not(windows))]
fn hide_console_window() {}

fn main() {
    if std::env::args().any(|arg| arg == "--smoke") {
        std::process::exit(smoke());
    }
    hide_console_window();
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let open_slug = args
        .iter()
        .position(|arg| arg == "--open")
        .and_then(|index| args.get(index + 1))
        .cloned();
    let intent = match &open_slug {
        Some(slug) => format!("open:{slug}"),
        None => "activate".into(),
    };
    if single::forward(&intent) {
        return;
    }
    let event_loop = match EventLoop::<InstanceMessage>::with_user_event().build() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("kubeterm: event loop: {error}");
            std::process::exit(1);
        }
    };
    let proxy = event_loop.create_proxy();
    single::start_server(move |message| {
        if let Some(slug) = message.strip_prefix("open:") {
            let _ = proxy.send_event(InstanceMessage::OpenConnection(slug.to_string()));
        } else if message.is_empty() || message == "activate" {
            let _ = proxy.send_event(InstanceMessage::Activate);
        }
    });
    let mut app = App::new();
    if let Err(error) = event_loop.run_app(&mut app) {
        eprintln!("kubeterm: {error}");
        std::process::exit(1);
    }
}
