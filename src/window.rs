//! One OS window and its tabs.
//!
//! The window loop lives in `main`; this module owns everything that is per-window:
//! the softbuffer surface, its egui context, the terminal canvases, the tab list and
//! the dialogs. A tab holds a split-pane layout tree and one session per pane; tabs
//! (with all their panes) move between windows on drag, so a window just owns a
//! `Vec<Tab>`.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use fontdue::Font;
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::Window;

use crate::canvas::Canvas;
use crate::config;
use crate::drag::{Point, Rect, WindowArea};
use crate::layout::{self, Direction, Layout, Orientation};
use crate::logs;
use crate::session::{Identity, Session};
use crate::term::CellData;

/// Height of the tab bar in logical pixels.
pub(crate) const BAR_HEIGHT: f32 = 38.0;
const FONT_SIZE: f32 = 14.0;
/// Height of the per-pane status bar in logical pixels (design D16).
const STATUS_HEIGHT: f32 = 18.0;

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_PANE_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_SPLIT_ID: AtomicU64 = AtomicU64::new(1);

/// How a tab was created, so a split can start a second session of the same kind
/// (same connection / same kubeconfig, design D19).
#[derive(Clone)]
enum TabSource {
    Local,
    Connection(config::Connection),
    Logs {
        connection: config::Connection,
        namespace: String,
        pod: String,
        container: Option<String>,
    },
}

impl TabSource {
    fn spawn(&self, cols: usize, rows: usize) -> io::Result<Session> {
        match self {
            TabSource::Local => Session::local(cols, rows),
            TabSource::Connection(connection) => Session::connection(connection, cols, rows),
            TabSource::Logs {
                connection,
                namespace,
                pod,
                container,
            } => Session::logs(connection, namespace, pod, container.as_deref(), cols, rows),
        }
    }

    fn to_saved(&self) -> config::SavedSource {
        match self {
            TabSource::Local => config::SavedSource::Local,
            TabSource::Connection(connection) => config::SavedSource::Connection {
                slug: connection.slug.clone(),
            },
            TabSource::Logs {
                connection,
                namespace,
                pod,
                container,
            } => config::SavedSource::Logs {
                slug: connection.slug.clone(),
                namespace: namespace.clone(),
                pod: pod.clone(),
                container: container.clone(),
            },
        }
    }

    fn from_saved(
        saved: &config::SavedSource,
        connections: &[config::Connection],
    ) -> Option<TabSource> {
        match saved {
            config::SavedSource::Local => Some(TabSource::Local),
            config::SavedSource::Connection { slug } => connections
                .iter()
                .find(|connection| &connection.slug == slug)
                .cloned()
                .map(TabSource::Connection),
            config::SavedSource::Logs {
                slug,
                namespace,
                pod,
                container,
            } => connections
                .iter()
                .find(|connection| &connection.slug == slug)
                .cloned()
                .map(|connection| TabSource::Logs {
                    connection,
                    namespace: namespace.clone(),
                    pod: pod.clone(),
                    container: container.clone(),
                }),
        }
    }
}

fn leaf_index(layout: &Layout, target: u64) -> Option<usize> {
    fn walk(layout: &Layout, next: &mut usize, target: u64) -> Option<usize> {
        match layout {
            Layout::Empty => None,
            Layout::Leaf(id) => {
                if *id == target {
                    Some(*next)
                } else {
                    *next += 1;
                    None
                }
            }
            Layout::Split { first, second, .. } => {
                walk(first, next, target).or_else(|| walk(second, next, target))
            }
        }
    }
    walk(layout, &mut 0, target)
}

fn saved_node(layout: &Layout) -> config::SavedNode {
    match layout {
        Layout::Split {
            orientation,
            ratio,
            first,
            second,
            ..
        } => config::SavedNode::Split {
            orientation: match orientation {
                Orientation::Horizontal => "horizontal".into(),
                Orientation::Vertical => "vertical".into(),
            },
            ratio: *ratio,
            first: Box::new(saved_node(first)),
            second: Box::new(saved_node(second)),
        },
        Layout::Empty | Layout::Leaf(_) => config::SavedNode::Leaf,
    }
}

fn restore_node(
    node: &config::SavedNode,
    source: &TabSource,
    cols: usize,
    rows: usize,
    panes: &mut Vec<Pane>,
) -> io::Result<Layout> {
    match node {
        config::SavedNode::Leaf => {
            let session = source.spawn(cols, rows)?;
            let pane_id = NEXT_PANE_ID.fetch_add(1, Ordering::Relaxed);
            let placeholder = Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            };
            panes.push(Pane::new(pane_id, session, placeholder));
            Ok(Layout::leaf(pane_id))
        }
        config::SavedNode::Split {
            orientation,
            ratio,
            first,
            second,
        } => {
            let first_layout = restore_node(first, source, cols, rows, panes)?;
            let second_layout = restore_node(second, source, cols, rows, panes)?;
            let orientation = if orientation == "vertical" {
                Orientation::Vertical
            } else {
                Orientation::Horizontal
            };
            let split_id = NEXT_SPLIT_ID.fetch_add(1, Ordering::Relaxed);
            Ok(Layout::split(
                split_id,
                orientation,
                *ratio,
                first_layout,
                second_layout,
            ))
        }
    }
}

/// A tab is one connection (or local shell) and its split panes. The identity is
/// shared by all panes, so the title and future status bar never disagree.
pub(crate) struct Tab {
    pub(crate) id: u64,
    identity: Identity,
    source: TabSource,
    panes: Vec<Pane>,
    layout: Layout,
    focused_pane: u64,
}

/// One terminal pane: a session, its own canvas and cached screen.
struct Pane {
    id: u64,
    session: Session,
    /// The full pane rectangle including its status bar.
    outer: Rect,
    /// The terminal grid area above the status bar.
    rect: Rect,
    canvas: Option<Canvas>,
    screen: Vec<Vec<CellData>>,
    previous_screen: Option<Vec<Vec<CellData>>>,
    dirty: bool,
}

impl Pane {
    fn new(id: u64, session: Session, rect: Rect) -> Pane {
        Pane {
            id,
            session,
            outer: rect,
            rect,
            canvas: None,
            screen: Vec::new(),
            previous_screen: None,
            dirty: true,
        }
    }

    fn ensure_canvas(&mut self, font: &Arc<Font>, px: f32, palette: &crate::theme::TermPalette) {
        let width = self.rect.width.max(1) as usize;
        let height = self.rect.height.max(1) as usize;
        match self.canvas.as_mut() {
            Some(canvas) => {
                if canvas.palette != *palette {
                    canvas.palette = palette.clone();
                    // The next redraw must be a full one, not a one-row scroll.
                    self.previous_screen = None;
                    self.dirty = true;
                }
                canvas.resize(width, height);
            }
            None => {
                self.canvas = Some(Canvas::new_with_font(
                    width,
                    height,
                    font.clone(),
                    None,
                    px,
                    palette.clone(),
                ))
            }
        }
        if let Some(canvas) = self.canvas.as_ref() {
            self.session.resize(canvas.cols, canvas.rows);
        }
    }

    /// Snapshots the visible screen and paints it. Only the focused pane draws a
    /// block cursor; the caller marks both panes dirty when focus moves so an old
    /// cursor is erased by a full redraw.
    fn redraw(&mut self, focused: bool) {
        self.screen.clear();
        self.session.snapshot(&mut self.screen);
        let cursor = self.session.terminal.cursor();
        if let Some(canvas) = self.canvas.as_mut() {
            canvas.draw_screen(&self.screen, self.previous_screen.as_deref());
            if focused {
                canvas.draw_cursor(cursor.0, cursor.1, false);
            }
        }
        self.previous_screen = Some(self.screen.clone());
        self.dirty = false;
    }
}

impl Tab {
    fn new(source: TabSource, cols: usize, rows: usize) -> io::Result<Tab> {
        let session = source.spawn(cols, rows)?;
        let identity = session.identity.clone();
        let pane_id = NEXT_PANE_ID.fetch_add(1, Ordering::Relaxed);
        let tab_id = NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed);
        let placeholder = Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        Ok(Tab {
            id: tab_id,
            identity,
            source,
            panes: vec![Pane::new(pane_id, session, placeholder)],
            layout: Layout::leaf(pane_id),
            focused_pane: pane_id,
        })
    }

    fn kill_all(&self) {
        for pane in &self.panes {
            pane.session.kill();
        }
    }

    fn mark_all_dirty(&mut self) {
        for pane in self.panes.iter_mut() {
            pane.dirty = true;
            pane.previous_screen = None;
        }
    }

    fn set_focus(&mut self, pane_id: u64) {
        if self.focused_pane == pane_id {
            return;
        }
        for id in [self.focused_pane, pane_id] {
            if let Some(pane) = self.panes.iter_mut().find(|pane| pane.id == id) {
                pane.dirty = true;
                pane.previous_screen = None;
            }
        }
        self.focused_pane = pane_id;
    }

    /// Splits the focused pane and starts a second session of the same source. The
    /// new pane takes focus; the window resizes everything on the next layout pass.
    fn add_pane(&mut self, orientation: Orientation, cols: usize, rows: usize) -> io::Result<()> {
        let new_pane_id = NEXT_PANE_ID.fetch_add(1, Ordering::Relaxed);
        let split_id = NEXT_SPLIT_ID.fetch_add(1, Ordering::Relaxed);
        let mut new_layout = self.layout.clone();
        if !new_layout.split_pane(self.focused_pane, orientation, new_pane_id, split_id) {
            return Err(io::Error::other("focused pane is not in the layout"));
        }
        let session = self.source.spawn(cols, rows)?;
        let placeholder = Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        self.layout = new_layout;
        self.panes
            .push(Pane::new(new_pane_id, session, placeholder));
        self.set_focus(new_pane_id);
        Ok(())
    }

    /// Closes the focused pane, keeping at least one pane. Returns false when only
    /// one pane is left (the caller closes the tab instead).
    /// Removes one pane by id from a split tab. Returns false when it is the last
    /// pane (the caller then closes the whole tab).
    fn remove_pane(&mut self, pane_id: u64) -> bool {
        if self.panes.len() <= 1 {
            return false;
        }
        if let Some(index) = self.panes.iter().position(|pane| pane.id == pane_id) {
            let pane = self.panes.remove(index);
            pane.session.kill();
        } else {
            return false;
        }
        self.layout.remove_pane(pane_id);
        if self.focused_pane == pane_id {
            if let Some(next) = self.layout.any_pane() {
                self.focused_pane = next;
            } else if let Some(pane) = self.panes.first() {
                self.focused_pane = pane.id;
            }
        }
        self.mark_all_dirty();
        true
    }

    fn remove_focused_pane(&mut self) -> bool {
        let pane_id = self.focused_pane;
        self.remove_pane(pane_id)
    }

    fn focused_pane_mut(&mut self) -> Option<&mut Pane> {
        let id = self.focused_pane;
        self.panes.iter_mut().find(|pane| pane.id == id)
    }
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
    connection_index: usize,
    namespace: String,
    pod: String,
    container: String,
    pods: Vec<logs::PodSummary>,
    filter: String,
    error: Option<String>,
    loading: bool,
    list_rx: Option<std::sync::mpsc::Receiver<Result<Vec<logs::PodSummary>, String>>>,
}

impl LogDialog {
    fn new(connection_index: usize, namespace: String) -> LogDialog {
        LogDialog {
            connection_index,
            namespace,
            pod: String::new(),
            container: String::new(),
            pods: Vec::new(),
            filter: String::new(),
            error: None,
            loading: false,
            list_rx: None,
        }
    }
}

fn default_log_namespace(connection: &config::Connection) -> String {
    config::kubeconfig_context_namespace(connection)
        .1
        .or_else(|| connection.file.namespace.clone())
        .unwrap_or_else(|| "default".into())
}

/// A tab colour from connection.toml: `#rgb`/`#rrggbb` or a basic name.
fn parse_color(spec: &str) -> Option<egui::Color32> {
    let spec = spec.trim();
    if let Some(hex) = spec.strip_prefix('#') {
        let parse = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).ok();
        return match hex.len() {
            6 => Some(egui::Color32::from_rgb(
                parse(0..2)?,
                parse(2..4)?,
                parse(4..6)?,
            )),
            3 => {
                let r = parse(0..1)?;
                let g = parse(1..2)?;
                let b = parse(2..3)?;
                Some(egui::Color32::from_rgb(r * 17, g * 17, b * 17))
            }
            _ => None,
        };
    }
    let color = match spec.to_ascii_lowercase().as_str() {
        "red" => egui::Color32::from_rgb(220, 80, 80),
        "green" => egui::Color32::from_rgb(90, 190, 110),
        "blue" => egui::Color32::from_rgb(90, 140, 230),
        "yellow" => egui::Color32::from_rgb(230, 200, 90),
        "orange" => egui::Color32::from_rgb(230, 150, 70),
        "purple" | "magenta" => egui::Color32::from_rgb(180, 120, 220),
        "cyan" => egui::Color32::from_rgb(90, 190, 200),
        "gray" | "grey" => egui::Color32::from_rgb(140, 140, 150),
        "white" => egui::Color32::from_rgb(230, 230, 230),
        _ => return None,
    };
    Some(color)
}

struct ImportDialog {
    name: String,
    path: String,
    context: String,
    namespace: String,
    kubectl: String,
    color: String,
    error: Option<String>,
}

impl ImportDialog {
    fn new() -> ImportDialog {
        ImportDialog {
            name: String::new(),
            path: String::new(),
            context: String::new(),
            namespace: String::new(),
            kubectl: String::new(),
            color: String::new(),
            error: None,
        }
    }
}

struct SettingsDialog {
    theme: String,
    version: String,
    font: String,
    mirror: String,
    message: Option<String>,
    error: Option<String>,
    loading: bool,
    rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
}

impl SettingsDialog {
    fn new() -> SettingsDialog {
        let config = config::load_config();
        SettingsDialog {
            theme: config
                .theme
                .clone()
                .unwrap_or_else(|| crate::schemes::DEFAULT_ID.to_string()),
            version: String::new(),
            font: config.font.unwrap_or_default(),
            mirror: config.kubectl_mirror.unwrap_or_default(),
            message: None,
            error: None,
            loading: false,
            rx: None,
        }
    }
}

/// A divider being dragged: the split node and the area its ratio is relative to.
#[derive(Clone, Copy)]
struct SplitDrag {
    split_id: u64,
    orientation: Orientation,
    region: Rect,
    gap: i32,
}

impl SplitDrag {
    fn ratio_at(&self, point: Point) -> f32 {
        let usable = match self.orientation {
            Orientation::Horizontal => self.region.width - self.gap,
            Orientation::Vertical => self.region.height - self.gap,
        };
        let offset = match self.orientation {
            Orientation::Horizontal => point.x - self.region.x,
            Orientation::Vertical => point.y - self.region.y,
        };
        (offset as f32 / usable.max(1) as f32).clamp(0.05, 0.95)
    }
}

#[derive(Clone, Copy)]
struct SelectionDrag {
    pane_id: u64,
    anchor: (i32, usize),
    moved: bool,
}

#[derive(Clone, Copy)]
struct ScrollbarDrag {
    pane_id: u64,
    geometry: layout::ScrollbarGeometry,
    history: usize,
}

#[derive(Clone, Copy)]
enum PointerDrag {
    Split(SplitDrag),
    Select(SelectionDrag),
    Scroll(ScrollbarDrag),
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
    /// The tab/pane structure changed and should be written to layout.toml.
    pub(crate) layout_dirty: bool,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    egui_ctx: egui::Context,
    render: EguiSoftwareRender,
    font: Arc<Font>,
    cell_w: usize,
    cell_h: usize,
    import: Option<ImportDialog>,
    settings: Option<SettingsDialog>,
    logs: Option<LogDialog>,
    new_tab: bool,
    /// The drop happened in another window, so egui never saw the button release.
    cancel_pointer: bool,
    /// Last pointer position in client-area physical pixels.
    cursor: Option<(f64, f64)>,
    drag: Option<PointerDrag>,
    /// Last left click: time, local point and click count (1/2/3) for word/line
    /// selection.
    last_click: Option<(Instant, Point, u8)>,
    /// The chrome + terminal palette derived from the selected colour scheme.
    theme: crate::theme::Theme,
}

impl WindowState {
    pub(crate) fn new(
        window: Window,
        num_id: u64,
        font: Arc<Font>,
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
        let theme = crate::theme::Theme::from_scheme(&crate::schemes::active());
        crate::theme::install(&egui_ctx, &theme);
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            None,
            None,
            None,
        );
        let (cell_w, cell_h) = Canvas::cell_size_from_font(&font, FONT_SIZE);
        let mut state = WindowState {
            num_id,
            window,
            egui_state,
            tabs: Vec::new(),
            active: 0,
            next_frame: Instant::now(),
            modifiers: ModifiersState::empty(),
            layout_dirty: false,
            surface,
            egui_ctx,
            render: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
            font,
            cell_w,
            cell_h,
            import: None,
            settings: None,
            logs: None,
            new_tab: false,
            cancel_pointer: false,
            cursor: None,
            drag: None,
            last_click: None,
            theme,
        };
        state.update_layout();
        Ok(state)
    }

    /// The client area and tab-bar height in physical pixels, for drag hit testing.
    pub(crate) fn area(&self) -> Option<WindowArea> {
        let origin = self.window.inner_position().ok()?;
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        Some(WindowArea {
            id: self.num_id,
            rect: Rect {
                x: origin.x,
                y: origin.y,
                width: size.width as i32,
                height: size.height as i32,
            },
            tab_bar_px: (BAR_HEIGHT * scale).round() as i32,
        })
    }

    fn content_rect(&self) -> Rect {
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        let bar_px = (BAR_HEIGHT * scale).round() as i32;
        Rect {
            x: 0,
            y: bar_px,
            width: size.width as i32,
            height: (size.height as i32 - bar_px).max(1),
        }
    }

    fn splitter_px(&self) -> i32 {
        ((3.0 * self.window.scale_factor() as f32).round() as i32).max(1)
    }

    fn scrollbar_width(&self) -> i32 {
        ((6.0 * self.window.scale_factor() as f32).round() as i32).max(2)
    }

    fn scrollbar_margin(&self) -> i32 {
        ((2.0 * self.window.scale_factor() as f32).round() as i32).max(1)
    }

    fn status_px(&self) -> i32 {
        ((STATUS_HEIGHT * self.window.scale_factor() as f32).round() as i32).max(0)
    }

    /// The cell under a point inside a pane, clamped to the pane edges (dragging a
    /// selection past the edge keeps extending to the nearest cell).
    fn pane_cell(
        pane_rect: Rect,
        point: Point,
        cell_w: usize,
        cell_h: usize,
        rows: usize,
        cols: usize,
    ) -> (usize, usize) {
        let width = pane_rect.width.max(1);
        let height = pane_rect.height.max(1);
        let local_x = (point.x - pane_rect.x).clamp(0, width - 1);
        let local_y = (point.y - pane_rect.y).clamp(0, height - 1);
        let col = (local_x as usize / cell_w.max(1)).min(cols.saturating_sub(1));
        let row = (local_y as usize / cell_h.max(1)).min(rows.saturating_sub(1));
        (row, col)
    }

    /// How many cells a whole-window tab starts with (one pane).
    pub(crate) fn grid_size(&self) -> (usize, usize) {
        let rect = self.content_rect();
        let terminal_height = (rect.height - self.status_px()).max(1) as usize;
        (
            (rect.width as usize / self.cell_w.max(1)).max(8),
            (terminal_height / self.cell_h.max(1)).max(2),
        )
    }

    /// Lays out every tab at the current window size: updates pane rects, resizes
    /// each session, and gives active panes a canvas. Background tabs still get their
    /// sessions resized so a switch never shows a stale grid.
    pub(crate) fn update_layout(&mut self) {
        let content = self.content_rect();
        let gap = self.splitter_px();
        let status_px = self.status_px();
        let font = self.font.clone();
        let term_palette = self.theme.term.clone();
        let cell_w = self.cell_w.max(1);
        let cell_h = self.cell_h.max(1);
        let active = self.active;
        for (tab_index, tab) in self.tabs.iter_mut().enumerate() {
            let info = layout::compute(&tab.layout, content, gap);
            for geometry in info.panes {
                let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == geometry.id) else {
                    continue;
                };
                let outer = geometry.rect;
                let terminal = Rect {
                    x: outer.x,
                    y: outer.y,
                    width: outer.width,
                    height: (outer.height - status_px).max(1),
                };
                if pane.outer != outer {
                    pane.outer = outer;
                    pane.previous_screen = None;
                    pane.dirty = true;
                }
                if pane.rect != terminal {
                    pane.rect = terminal;
                    pane.previous_screen = None;
                    pane.dirty = true;
                }
                if tab_index == active {
                    pane.ensure_canvas(&font, FONT_SIZE, &term_palette);
                } else {
                    let cols = (terminal.width.max(0) as usize / cell_w).max(1);
                    let rows = (terminal.height.max(0) as usize / cell_h).max(1);
                    pane.session.resize(cols, rows);
                }
            }
        }
    }

    /// Drains every pane pty so a background log pane never blocks on a full pipe.
    /// Returns true when a visible pane produced output and the window should repaint.
    pub(crate) fn pump(&mut self) -> bool {
        let mut active_got_output = false;
        let mut exited: Vec<u64> = Vec::new();
        for (tab_index, tab) in self.tabs.iter_mut().enumerate() {
            for pane in tab.panes.iter_mut() {
                if pane.session.pump() {
                    pane.dirty = true;
                    if tab_index == self.active {
                        active_got_output = true;
                    }
                }
                if !pane.session.alive() {
                    exited.push(pane.id);
                }
            }
        }
        if let Some(dialog) = self.settings.as_mut() {
            if let Some(rx) = dialog.rx.take() {
                match rx.try_recv() {
                    Ok(Ok(version)) => {
                        dialog.loading = false;
                        dialog.message = Some(format!("已安装 kubectl {version}"));
                        dialog.error = None;
                        active_got_output = true;
                    }
                    Ok(Err(error)) => {
                        dialog.loading = false;
                        dialog.error = Some(error);
                        active_got_output = true;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        dialog.rx = Some(rx);
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        dialog.loading = false;
                        dialog.error = Some("下载线程意外退出".into());
                        active_got_output = true;
                    }
                }
            }
        }
        for pane_id in exited {
            if self.close_exited_pane(pane_id) {
                active_got_output = true;
            }
        }
        if let Some(dialog) = self.logs.as_mut() {
            if let Some(rx) = dialog.list_rx.take() {
                match rx.try_recv() {
                    Ok(Ok(pods)) => {
                        dialog.pods = pods;
                        dialog.loading = false;
                        dialog.error = None;
                        if dialog.pod.is_empty() {
                            if let Some(first) = dialog.pods.first() {
                                dialog.pod = first.name.clone();
                            }
                        }
                        active_got_output = true;
                    }
                    Ok(Err(error)) => {
                        dialog.error = Some(error);
                        dialog.loading = false;
                        active_got_output = true;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        dialog.list_rx = Some(rx);
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        dialog.loading = false;
                        dialog.error = Some("pod 列表线程意外退出".into());
                        active_got_output = true;
                    }
                }
            }
        }
        active_got_output
    }

    /// Creates a tab from a source and opens it as the active tab.
    fn open_source(&mut self, source: TabSource) -> io::Result<()> {
        let (cols, rows) = self.grid_size();
        let mut tab = Tab::new(source, cols, rows)?;
        tab.mark_all_dirty();
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.layout_dirty = true;
        self.update_layout();
        self.refresh_title();
        self.next_frame = Instant::now();
        Ok(())
    }

    /// The saved tab/pane structure of this window (design D13).
    pub(crate) fn saved_window(&self) -> config::SavedWindow {
        let size = self.window.inner_size();
        let position = self.window.outer_position().ok();
        config::SavedWindow {
            x: position.map(|p| p.x),
            y: position.map(|p| p.y),
            tabs: self
                .tabs
                .iter()
                .map(|tab| config::SavedTab {
                    source: tab.source.to_saved(),
                    layout: saved_node(&tab.layout),
                    focused: leaf_index(&tab.layout, tab.focused_pane).unwrap_or(0),
                })
                .collect(),
            active: self.active,
            width: Some(size.width),
            height: Some(size.height),
        }
    }

    /// Rebuilds tabs from layout.toml, starting fresh sessions for every pane.
    pub(crate) fn restore_tabs(
        &mut self,
        saved: &config::SavedWindow,
        connections: &[config::Connection],
    ) {
        let (cols, rows) = self.grid_size();
        for saved_tab in &saved.tabs {
            let Some(source) = TabSource::from_saved(&saved_tab.source, connections) else {
                eprintln!("kubeterm: saved tab refers to a missing connection");
                continue;
            };
            let mut panes = Vec::new();
            match restore_node(&saved_tab.layout, &source, cols, rows, &mut panes) {
                Ok(layout) if !panes.is_empty() => {
                    let identity = panes[0].session.identity.clone();
                    let focused_pane = panes
                        .get(saved_tab.focused.min(panes.len() - 1))
                        .map(|pane| pane.id)
                        .unwrap_or_else(|| layout.any_pane().unwrap_or(panes[0].id));
                    let tab_id = NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed);
                    let mut tab = Tab {
                        id: tab_id,
                        identity,
                        source,
                        panes,
                        layout,
                        focused_pane,
                    };
                    tab.mark_all_dirty();
                    self.tabs.push(tab);
                }
                Ok(_) => {}
                Err(error) => eprintln!("kubeterm: could not restore a tab: {error}"),
            }
        }
        if !self.tabs.is_empty() {
            self.active = saved.active.min(self.tabs.len() - 1);
        } else {
            self.active = 0;
        }
        self.update_layout();
        self.redraw_active();
        self.refresh_title();
    }

    /// Opens a new tab: a configured connection, or a local shell when there is none.
    fn open_tab(&mut self, which: Open) {
        let source = match which {
            Open::Local => TabSource::Local,
            Open::Connection(index) => {
                let connections = config::load_connections();
                match connections.get(index) {
                    Some(connection) => TabSource::Connection(connection.clone()),
                    None => TabSource::Local,
                }
            }
        };
        if let Err(error) = self.open_source(source) {
            eprintln!("kubeterm: could not open a session: {error}");
        }
    }

    /// Fetches the pod list for the log dialog in the background; `pump` picks the
    /// result up and repaints the dialog.
    fn start_log_list(&mut self, connection_index: usize, namespace: String) {
        let connections = config::load_connections();
        let Some(connection) = connections.get(connection_index).cloned() else {
            if let Some(dialog) = self.logs.as_mut() {
                dialog.connection_index = connection_index;
                dialog.namespace = namespace;
                dialog.pods.clear();
                dialog.pod.clear();
                dialog.container.clear();
                dialog.error = Some("还没有任何连接，先导入 kubeconfig".into());
                dialog.loading = false;
                dialog.list_rx = None;
            }
            return;
        };
        let env = match config::derive_kubeconfig(&connection) {
            Ok(path) => {
                let kubectl = config::kubectl_for(connection.file.kubectl.as_deref());
                config::session_env(Some(&path), Some(&kubectl))
            }
            Err(error) => {
                if let Some(dialog) = self.logs.as_mut() {
                    dialog.connection_index = connection_index;
                    dialog.namespace = namespace;
                    dialog.pods.clear();
                    dialog.pod.clear();
                    dialog.container.clear();
                    dialog.error = Some(format!("无法生成临时 kubeconfig: {error}"));
                    dialog.loading = false;
                    dialog.list_rx = None;
                }
                return;
            }
        };
        let kubectl = config::kubectl_for(connection.file.kubectl.as_deref());
        let (tx, rx) = std::sync::mpsc::channel();
        let ns = namespace.clone();
        let _ = std::thread::Builder::new()
            .name("kubeterm-pods".into())
            .spawn(move || {
                let result =
                    logs::list_pods(&kubectl, &env, &ns).map_err(|error| error.to_string());
                let _ = tx.send(result);
            });
        if let Some(dialog) = self.logs.as_mut() {
            dialog.connection_index = connection_index;
            dialog.namespace = namespace;
            dialog.pods.clear();
            dialog.pod.clear();
            dialog.container.clear();
            dialog.error = None;
            dialog.loading = true;
            dialog.list_rx = Some(rx);
        }
    }

    /// Opens a connection requested by another launch (single-instance pipe).
    pub(crate) fn open_connection(&mut self, connection: config::Connection) {
        if let Err(error) = self.open_source(TabSource::Connection(connection)) {
            eprintln!("kubeterm: could not open connection: {error}");
        }
    }

    /// What a brand-new window starts with: the first configured connection, or a
    /// local shell.
    pub(crate) fn open_first_tab(&mut self) {
        if let Some(first) = config::load_connections().into_iter().next() {
            let (cols, rows) = self.grid_size();
            match Tab::new(TabSource::Connection(first.clone()), cols, rows) {
                Ok(mut tab) => {
                    tab.mark_all_dirty();
                    self.tabs.push(tab);
                    self.active = 0;
                    self.layout_dirty = true;
                }
                Err(error) => {
                    eprintln!("kubeterm: could not open {}: {error}", first.file.name);
                }
            }
        }
        if self.tabs.is_empty() {
            self.open_tab(Open::Local);
        }
        self.update_layout();
        self.redraw_active();
        self.refresh_title();
    }

    /// Adds an already-existing tab (a dragged tab from another window).
    pub(crate) fn add_tab(&mut self, mut tab: Tab) {
        tab.mark_all_dirty();
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.layout_dirty = true;
    }

    /// Removes a tab by its stable id, keeping `active` on a valid tab.
    pub(crate) fn take_tab(&mut self, tab_id: u64) -> Option<Tab> {
        let index = self.tabs.iter().position(|tab| tab.id == tab_id)?;
        let tab = self.tabs.remove(index);
        self.active = active_after_removal(self.active, index, self.tabs.len());
        self.layout_dirty = true;
        Some(tab)
    }

    pub(crate) fn kill_all(&self) {
        for tab in &self.tabs {
            tab.kill_all();
        }
    }

    pub(crate) fn redraw_active(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.mark_all_dirty();
        }
        self.next_frame = Instant::now();
    }

    fn split_active(&mut self, orientation: Orientation) {
        let (cols, rows) = self.grid_size();
        let result = match self.tabs.get_mut(self.active) {
            Some(tab) => tab.add_pane(orientation, cols, rows),
            None => return,
        };
        match result {
            Ok(()) => {
                self.layout_dirty = true;
                self.update_layout();
                self.next_frame = Instant::now();
            }
            Err(error) => eprintln!("kubeterm: could not split pane: {error}"),
        }
    }

    /// A shell process ended (the user typed `exit`, or it died): close its pane
    /// the way Ctrl+Shift+Q does, or the tab if it was the last pane. Without this
    /// the tab stayed alive-looking on a dead pty and swallowed every key.
    fn close_exited_pane(&mut self, pane_id: u64) -> bool {
        let Some(tab_index) = self
            .tabs
            .iter()
            .position(|tab| tab.panes.iter().any(|pane| pane.id == pane_id))
        else {
            return false;
        };
        if self.tabs[tab_index].panes.len() > 1 {
            self.tabs[tab_index].remove_pane(pane_id);
        } else {
            self.tabs[tab_index].kill_all();
            self.tabs.remove(tab_index);
            self.active = active_after_removal(self.active, tab_index, self.tabs.len());
            if self.tabs.is_empty() {
                self.open_tab(Open::Local);
            }
        }
        self.layout_dirty = true;
        self.update_layout();
        self.refresh_title();
        self.next_frame = Instant::now();
        true
    }

    fn close_focused_pane(&mut self) {
        let close_tab = match self.tabs.get_mut(self.active) {
            Some(tab) => {
                if tab.panes.len() <= 1 {
                    true
                } else {
                    tab.remove_focused_pane();
                    false
                }
            }
            None => return,
        };
        if close_tab {
            self.close_active();
            return;
        }
        self.layout_dirty = true;
        self.update_layout();
        self.next_frame = Instant::now();
    }

    fn focus_direction(&mut self, direction: Direction) {
        let content = self.content_rect();
        let gap = self.splitter_px();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let info = layout::compute(&tab.layout, content, gap);
        if let Some(next) = layout::neighbor(&info, tab.focused_pane, direction) {
            tab.set_focus(next);
        }
        self.next_frame = Instant::now();
    }

    /// Called on every pointer move (local physical pixels). Updates whichever
    /// pointer drag (divider, selection, scrollbar) is active.
    pub(crate) fn cursor_moved(&mut self, position: (f64, f64)) {
        self.cursor = Some(position);
        if self.drag.is_some() {
            let point = Point {
                x: position.0.round() as i32,
                y: position.1.round() as i32,
            };
            self.apply_pointer_drag(point);
        }
    }

    /// Left button in the terminal area: divider drag, scrollbar drag, or pane focus
    /// plus the start of a text selection.
    pub(crate) fn mouse_pressed(&mut self) {
        let Some(cursor) = self.cursor else {
            return;
        };
        let point = Point {
            x: cursor.0.round() as i32,
            y: cursor.1.round() as i32,
        };
        let content = self.content_rect();
        if !content.contains(point) {
            return;
        }
        let gap = self.splitter_px();
        let scrollbar_width = self.scrollbar_width();
        let scrollbar_margin = self.scrollbar_margin();
        let cell_w = self.cell_w.max(1);
        let cell_h = self.cell_h.max(1);
        let active = self.active;
        let prepared = {
            let Some(tab) = self.tabs.get(active) else {
                return;
            };
            let info = layout::compute(&tab.layout, content, gap);
            if let Some(divider) = info.divider_at(point) {
                return self.start_split_drag(divider);
            }
            let Some(pane_id) = info.pane_at(point) else {
                return;
            };
            let Some(pane) = tab.panes.iter().find(|pane| pane.id == pane_id) else {
                return;
            };
            let rows = pane.session.terminal.rows();
            let cols = pane.session.terminal.cols();
            let (history, offset) = pane.session.terminal.scrollback();
            let scrollbar = layout::scrollbar_geometry(
                pane.rect,
                scrollbar_width,
                scrollbar_margin,
                rows,
                history,
                offset,
            );
            if let Some(geometry) = scrollbar {
                if geometry.track.contains(point) {
                    return self.start_scroll_drag(pane_id, geometry, history, point.y);
                }
            }
            let (row, col) = Self::pane_cell(pane.rect, point, cell_w, cell_h, rows, cols);
            (
                pane_id,
                pane.session.terminal.point_at(row, col),
                row,
                col,
                pane.rect.contains(point),
            )
        };
        let (pane_id, anchor, row, col, in_terminal) = prepared;
        if !in_terminal {
            // Clicking the status bar (now a bottom strip) only focuses the pane; no
            // text selection.
            if let Some(tab) = self.tabs.get_mut(active) {
                tab.set_focus(pane_id);
            }
            self.last_click = None;
            self.next_frame = Instant::now();
            return;
        }
        let count = match self.last_click {
            Some((when, last, count))
                if when.elapsed() <= Duration::from_millis(500)
                    && (last.x - point.x).abs() <= 4
                    && (last.y - point.y).abs() <= 4 =>
            {
                (count % 3) + 1
            }
            _ => 1,
        };
        self.last_click = Some((Instant::now(), point, count));
        let mut started = false;
        if let Some(tab) = self.tabs.get_mut(active) {
            tab.set_focus(pane_id);
            if let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == pane_id) {
                match count {
                    2 => {
                        pane.session.terminal.select_word(row, col);
                        pane.dirty = true;
                    }
                    3 => {
                        pane.session.terminal.select_line(row, col);
                        pane.dirty = true;
                    }
                    _ => {
                        pane.session.terminal.clear_selection();
                        pane.dirty = true;
                        started = true;
                    }
                }
            }
        }
        self.drag = if started {
            Some(PointerDrag::Select(SelectionDrag {
                pane_id,
                anchor,
                moved: false,
            }))
        } else {
            None
        };
        self.next_frame = Instant::now();
    }

    fn start_split_drag(&mut self, divider: layout::DividerGeometry) {
        self.drag = Some(PointerDrag::Split(SplitDrag {
            split_id: divider.split_id,
            orientation: divider.orientation,
            region: divider.region,
            gap: divider.gap,
        }));
    }

    fn start_scroll_drag(
        &mut self,
        pane_id: u64,
        geometry: layout::ScrollbarGeometry,
        history: usize,
        pointer_y: i32,
    ) {
        let target = layout::scrollbar_offset(&geometry, history, pointer_y);
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.set_focus(pane_id);
            if let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == pane_id) {
                pane.session.terminal.scroll_to(target);
                pane.dirty = true;
            }
        }
        self.drag = Some(PointerDrag::Scroll(ScrollbarDrag {
            pane_id,
            geometry,
            history,
        }));
        self.next_frame = Instant::now();
    }

    pub(crate) fn mouse_released(&mut self) {
        if matches!(self.drag, Some(PointerDrag::Split(_))) {
            self.layout_dirty = true;
        }
        self.drag = None;
    }

    fn apply_pointer_drag(&mut self, point: Point) -> bool {
        let Some(drag) = self.drag else {
            return false;
        };
        let active = self.active;
        match drag {
            PointerDrag::Split(split) => {
                let Some(tab) = self.tabs.get_mut(active) else {
                    return false;
                };
                let ratio = split.ratio_at(point);
                let changed = tab.layout.set_ratio(split.split_id, ratio);
                if changed {
                    tab.mark_all_dirty();
                    self.next_frame = Instant::now();
                }
                changed
            }
            PointerDrag::Select(selection) => {
                let cell_w = self.cell_w.max(1);
                let cell_h = self.cell_h.max(1);
                let Some(tab) = self.tabs.get_mut(active) else {
                    return false;
                };
                let Some(pane) = tab
                    .panes
                    .iter_mut()
                    .find(|pane| pane.id == selection.pane_id)
                else {
                    return false;
                };
                let rows = pane.session.terminal.rows();
                let cols = pane.session.terminal.cols();
                let (row, col) = Self::pane_cell(pane.rect, point, cell_w, cell_h, rows, cols);
                let cell = pane.session.terminal.point_at(row, col);
                if cell == selection.anchor {
                    return false;
                }
                pane.session.terminal.select_range(selection.anchor, cell);
                pane.dirty = true;
                if let Some(PointerDrag::Select(current)) = self.drag.as_mut() {
                    current.moved = true;
                }
                self.next_frame = Instant::now();
                true
            }
            PointerDrag::Scroll(scrollbar) => {
                let target =
                    layout::scrollbar_offset(&scrollbar.geometry, scrollbar.history, point.y);
                let Some(tab) = self.tabs.get_mut(active) else {
                    return false;
                };
                let Some(pane) = tab
                    .panes
                    .iter_mut()
                    .find(|pane| pane.id == scrollbar.pane_id)
                else {
                    return false;
                };
                let changed = pane.session.terminal.scroll_to(target);
                if changed {
                    pane.dirty = true;
                    self.next_frame = Instant::now();
                }
                changed
            }
        }
    }

    pub(crate) fn pointer_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Global-pointer feedback for a drag (used while the pointer is outside any
    /// window event delivery). `screen` is in physical screen pixels.
    pub(crate) fn drag_pointer_to(&mut self, screen: Point) -> bool {
        let Ok(origin) = self.window.inner_position() else {
            return false;
        };
        let point = Point {
            x: screen.x - origin.x,
            y: screen.y - origin.y,
        };
        self.apply_pointer_drag(point)
    }

    pub(crate) fn end_pointer_drag(&mut self) {
        if matches!(self.drag, Some(PointerDrag::Split(_))) {
            self.layout_dirty = true;
        }
        self.drag = None;
    }

    fn scroll_focused_pane(&mut self, lines: isize) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if let Some(pane) = tab.focused_pane_mut() {
            pane.session.scroll(lines);
            pane.dirty = true;
            self.next_frame = Instant::now();
        }
    }

    /// Mouse wheel over the terminal scrolls the pane under the pointer, falling
    /// back to the focused pane when the pointer is outside every pane.
    pub(crate) fn scroll_at_pointer(&mut self, lines: isize) {
        let active = self.active;
        let content = self.content_rect();
        let gap = self.splitter_px();
        let Some(tab) = self.tabs.get(active) else {
            return;
        };
        let under_pointer = self.cursor.and_then(|(x, y)| {
            let point = Point {
                x: x.round() as i32,
                y: y.round() as i32,
            };
            layout::compute(&tab.layout, content, gap).pane_at(point)
        });
        let target = under_pointer.unwrap_or(tab.focused_pane);
        if let Some(tab) = self.tabs.get_mut(active) {
            if let Some(pane) = tab.panes.iter_mut().find(|pane| pane.id == target) {
                pane.session.scroll(lines);
                pane.dirty = true;
                self.next_frame = Instant::now();
            }
        }
    }

    /// Paints one frame, handles the UI inside it, and reports actions that reach
    /// across windows (starting a tab drag).
    pub(crate) fn paint(&mut self, ghost: Option<Ghost>) -> Option<WindowAction> {
        self.update_layout();
        self.pump();

        let content = self.content_rect();
        let gap = self.splitter_px();
        let scrollbar_width = self.scrollbar_width();
        let scrollbar_margin = self.scrollbar_margin();
        let status_px = self.status_px();
        let ui_scale = self.window.scale_factor() as f32;
        let status_bars: Vec<(u64, egui::Pos2, f32, String)> = match self.tabs.get(self.active) {
            Some(tab) => {
                let info = layout::compute(&tab.layout, content, gap);
                let text = tab.identity.status_line();
                info.panes
                    .iter()
                    .map(|geometry| {
                        (
                            geometry.id,
                            egui::pos2(
                                geometry.rect.x as f32 / ui_scale,
                                (geometry.rect.y + geometry.rect.height - status_px) as f32
                                    / ui_scale,
                            ),
                            geometry.rect.width as f32 / ui_scale,
                            text.clone(),
                        )
                    })
                    .collect()
            }
            None => Vec::new(),
        };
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
            // window never received the release. Clear egui pointer state.
            raw_input.events.push(egui::Event::PointerGone);
        }
        let titles: Vec<(u64, String, Option<egui::Color32>)> = self
            .tabs
            .iter()
            .map(|tab| {
                (
                    tab.id,
                    tab.identity.tab_label(),
                    tab.identity.color.as_deref().and_then(parse_color),
                )
            })
            .collect();
        let active = self.active;
        let mut switched: Option<usize> = None;
        let mut urgent = false;
        let mut drag_start: Option<(u64, String, (f32, f32))> = None;
        let mut close_tab: Option<usize> = None;
        let mut open_import = false;
        let mut open_settings = false;
        let mut open_logs = false;
        let mut open_new_tab = false;
        let mut settings_download: Option<String> = None;
        let mut settings_set_default: Option<String> = None;
        let mut settings_save_config = false;
        let mut settings_close = false;
        let mut new_tab_choice: Option<Option<usize>> = None;
        let connections = config::load_connections();
        let mut log_dialog = self.logs.take();
        let mut log_submit: Option<(usize, String, String, String)> = None;
        let mut log_reload: Option<(usize, String)> = None;
        let mut log_cancel = false;
        let mut import_dialog = self.import.take();
        let mut settings_dialog = self.settings.take();
        let mut import_submit: Option<(String, String, String, String, String, String)> = None;
        let mut import_cancel = false;
        let theme = self.theme.clone();
        let full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            egui::Area::new(egui::Id::new("tab-bar"))
                .fixed_pos(egui::pos2(0.0, 0.0))
                .show(ui.ctx(), |ui| {
                    let actions = paint_tab_bar(ui, &titles, active, &theme);
                    switched = actions.switched;
                    drag_start = actions.drag_start;
                    close_tab = actions.close_tab;
                    open_new_tab = actions.open_new_tab;
                    open_import = actions.open_import;
                    open_logs = actions.open_logs;
                    open_settings = actions.open_settings;
                });
            for (pane_id, pos, width, text) in status_bars.iter() {
                egui::Area::new(egui::Id::new(("pane-status", *pane_id)))
                    .fixed_pos(*pos)
                    .interactable(false)
                    .show(ui.ctx(), |ui| {
                        ui.set_width(*width);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(text.as_str())
                                    .size(11.0)
                                    .color(theme.muted),
                            )
                            .truncate(),
                        );
                    });
            }
            if self.new_tab {
                egui::Window::new("新建标签")
                    .collapsible(false)
                    .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                    .show(ui.ctx(), |ui| {
                        if ui.button("本地终端").clicked() {
                            new_tab_choice = Some(None);
                        }
                        for (index, connection) in connections.iter().enumerate() {
                            let label = match config::kubeconfig_context_namespace(connection).1 {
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
                    .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                    .default_width(380.0)
                    .show(ui.ctx(), |ui| {
                        ui.label("连接");
                        ui.horizontal_wrapped(|ui| {
                            for (index, connection) in connections.iter().enumerate() {
                                let previous = dialog.connection_index;
                                let clicked = ui
                                    .selectable_value(
                                        &mut dialog.connection_index,
                                        index,
                                        connection.file.name.as_str(),
                                    )
                                    .clicked();
                                if clicked && dialog.connection_index != previous {
                                    dialog.namespace = default_log_namespace(connection);
                                    dialog.pods.clear();
                                    dialog.pod.clear();
                                    dialog.error = None;
                                    log_reload =
                                        Some((dialog.connection_index, dialog.namespace.clone()));
                                }
                            }
                        });
                        if connections.is_empty() {
                            ui.label("还没有连接，先用「导入」加入一个 kubeconfig");
                        }
                        ui.label("namespace");
                        ui.horizontal(|ui| {
                            ui.text_edit_singleline(&mut dialog.namespace);
                            if ui.button("加载 pods").clicked() {
                                log_reload = Some((
                                    dialog.connection_index,
                                    dialog.namespace.trim().to_string(),
                                ));
                            }
                        });
                        ui.label("pod（跟随它的 workload selector，重建后继续）");
                        if dialog.loading {
                            ui.label("正在加载 pod 列表…");
                        } else if dialog.pods.is_empty() {
                            ui.label("没有 pod（选择连接和 namespace 后点「加载 pods」）");
                        } else {
                            ui.horizontal(|ui| {
                                ui.label("过滤");
                                ui.text_edit_singleline(&mut dialog.filter);
                            });
                            let filter = dialog.filter.to_ascii_lowercase();
                            let matching: Vec<&logs::PodSummary> = dialog
                                .pods
                                .iter()
                                .filter(|pod| {
                                    filter.is_empty()
                                        || pod.name.to_ascii_lowercase().contains(&filter)
                                })
                                .collect();
                            if matching.is_empty() {
                                ui.label("没有匹配的 pod");
                            } else {
                                egui::ScrollArea::vertical()
                                    .max_height(180.0)
                                    .show(ui, |ui| {
                                        for pod in matching {
                                            let label = if pod.phase.is_empty() {
                                                pod.name.clone()
                                            } else {
                                                format!("{} ({})", pod.name, pod.phase)
                                            };
                                            ui.selectable_value(
                                                &mut dialog.pod,
                                                pod.name.clone(),
                                                label,
                                            );
                                        }
                                    });
                            }
                        }
                        let selected_containers = dialog
                            .pods
                            .iter()
                            .find(|pod| pod.name == dialog.pod)
                            .map(|pod| pod.containers.clone())
                            .unwrap_or_default();
                        if !dialog.container.is_empty()
                            && !selected_containers.contains(&dialog.container)
                        {
                            dialog.container.clear();
                        }
                        if selected_containers.len() > 1 {
                            ui.label("container");
                            ui.horizontal_wrapped(|ui| {
                                ui.selectable_value(
                                    &mut dialog.container,
                                    String::new(),
                                    "(默认/第一个)",
                                );
                                for container in &selected_containers {
                                    ui.selectable_value(
                                        &mut dialog.container,
                                        container.clone(),
                                        container.as_str(),
                                    );
                                }
                            });
                        } else if let Some(container) = selected_containers.first() {
                            ui.label(format!("container：{container}"));
                        }
                        if let Some(error) = &dialog.error {
                            ui.colored_label(theme.danger, error);
                        }
                        ui.horizontal(|ui| {
                            let can_open = !dialog.pod.trim().is_empty() && !dialog.loading;
                            if ui
                                .add_enabled(can_open, egui::Button::new("打开"))
                                .clicked()
                            {
                                log_submit = Some((
                                    dialog.connection_index,
                                    dialog.namespace.clone(),
                                    dialog.pod.clone(),
                                    dialog.container.clone(),
                                ));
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
                    .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                    .show(ui.ctx(), |ui| {
                        ui.label("名称（显示在 tab 上）");
                        ui.text_edit_singleline(&mut dialog.name);
                        ui.label("kubeconfig 文件路径");
                        ui.text_edit_singleline(&mut dialog.path);
                        ui.label("context（留空 = 不指定）");
                        ui.text_edit_singleline(&mut dialog.context);
                        ui.label("namespace（留空 = kubeconfig 自带）");
                        ui.text_edit_singleline(&mut dialog.namespace);
                        ui.label("kubectl 版本（留空 = 全局默认，如 1.34）");
                        ui.text_edit_singleline(&mut dialog.kubectl);
                        ui.label("标签颜色（如 #ff8800 或 red，留空 = 无）");
                        ui.text_edit_singleline(&mut dialog.color);
                        if let Some(error) = &dialog.error {
                            ui.colored_label(theme.danger, error);
                        }
                        ui.horizontal(|ui| {
                            if ui.button("导入并打开").clicked() {
                                import_submit = Some((
                                    dialog.name.clone(),
                                    dialog.path.clone(),
                                    dialog.context.clone(),
                                    dialog.namespace.clone(),
                                    dialog.kubectl.clone(),
                                    dialog.color.clone(),
                                ));
                            }
                            if ui.button("取消").clicked() {
                                import_cancel = true;
                            }
                        });
                    });
            }
            if let Some(dialog) = settings_dialog.as_mut() {
                egui::Window::new("设置")
                    .collapsible(false)
                    .default_width(430.0)
                    .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                    .show(ui.ctx(), |ui| {
                        ui.label(egui::RichText::new("配色").strong());
                        let schemes = crate::schemes::all();
                        let current_name = schemes
                            .iter()
                            .find(|scheme| scheme.id == dialog.theme)
                            .map(|scheme| scheme.name.clone())
                            .unwrap_or_else(|| dialog.theme.clone());
                        egui::ComboBox::from_id_salt("theme-picker")
                            .selected_text(current_name)
                            .width(240.0)
                            .show_ui(ui, |ui| {
                                for scheme in &schemes {
                                    ui.selectable_value(
                                        &mut dialog.theme,
                                        scheme.id.clone(),
                                        scheme.name.as_str(),
                                    );
                                }
                            });
                        ui.label(
                            egui::RichText::new("界面颜色随终端配色派生；保存后重启生效")
                                .small()
                                .color(theme.muted),
                        );
                        ui.add_space(10.0);

                        ui.label(egui::RichText::new("kubectl").strong());
                        ui.add_space(2.0);
                        let configured_default = config::load_config().default_kubectl.clone();
                        let current = configured_default
                            .clone()
                            .unwrap_or_else(|| "自动（最新已安装）".into());
                        ui.label(
                            egui::RichText::new(format!("默认版本：{current}")).color(theme.muted),
                        );
                        let installed = config::kubectl_versions();
                        if installed.is_empty() {
                            ui.label(egui::RichText::new("还没有安装 kubectl").color(theme.muted));
                        }
                        for version in &installed {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(version).monospace());
                                if configured_default.as_deref() == Some(version.as_str()) {
                                    ui.label(egui::RichText::new("默认").color(theme.muted));
                                } else if ui.button("设为默认").clicked() {
                                    settings_set_default = Some(version.clone());
                                }
                            });
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut dialog.version)
                                    .hint_text("版本号，例如 1.34.2")
                                    .desired_width(200.0),
                            );
                            let can_download = !dialog.loading && !dialog.version.trim().is_empty();
                            if ui
                                .add_enabled(
                                    can_download,
                                    egui::Button::new(if dialog.loading {
                                        "下载中…"
                                    } else {
                                        "下载"
                                    }),
                                )
                                .clicked()
                            {
                                settings_download = Some(dialog.version.trim().to_string());
                            }
                        });
                        if let Some(message) = &dialog.message {
                            ui.colored_label(theme.success, message);
                        }
                        if let Some(error) = &dialog.error {
                            ui.colored_label(theme.danger, error);
                        }

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(8.0);

                        ui.label(egui::RichText::new("终端字体").strong());
                        ui.add(
                            egui::TextEdit::singleline(&mut dialog.font)
                                .hint_text("留空使用内嵌字体")
                                .desired_width(f32::INFINITY),
                        );
                        ui.label(
                            egui::RichText::new("自定义字体文件路径；保存后重启生效")
                                .small()
                                .color(theme.muted),
                        );
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new("kubectl 下载镜像").strong());
                        ui.add(
                            egui::TextEdit::singleline(&mut dialog.mirror)
                                .hint_text("默认 https://dl.k8s.io")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui.button("保存配置").clicked() {
                                settings_save_config = true;
                            }
                            if ui.button("关闭").clicked() {
                                settings_close = true;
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

        let ppp = self.window.scale_factor() as f32;
        let bar_px = (BAR_HEIGHT * ppp).round() as usize;
        // softbuffer hands back the previous frame pixels and the egui software
        // renderer only blends non-transparent shapes, so nothing else clears the tab
        // bar. Without this, removed tabs and the drag ghost stay painted there.
        let clear = bar_px.min(h) * w;
        let rgba = |c: egui::Color32| [c.r(), c.g(), c.b(), 255];
        bytes[..clear].fill(rgba(theme.bar_bg));

        // Terminal panes first, then dividers, scrollbars and the focus outline, then
        // egui on top.
        let mut divider_rects: Vec<Rect> = Vec::new();
        let mut status_rects: Vec<Rect> = Vec::new();
        let mut scrollbar_rects: Vec<(Rect, Rect)> = Vec::new();
        let mut focused_rect: Option<Rect> = None;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            let info = layout::compute(&tab.layout, content, gap);
            for pane in tab.panes.iter_mut() {
                if status_px > 0 {
                    let height = status_px.min(pane.outer.height);
                    status_rects.push(Rect {
                        x: pane.outer.x,
                        y: pane.outer.y + pane.outer.height - height,
                        width: pane.outer.width,
                        height,
                    });
                }
                if pane.dirty {
                    pane.redraw(pane.id == tab.focused_pane);
                }
                if let Some(canvas) = pane.canvas.as_ref() {
                    blit_pane(bytes, w, h, pane.rect, canvas);
                }
                let (history, offset) = pane.session.terminal.scrollback();
                let rows = pane.session.terminal.rows();
                if let Some(geometry) = layout::scrollbar_geometry(
                    pane.rect,
                    scrollbar_width,
                    scrollbar_margin,
                    rows,
                    history,
                    offset,
                ) {
                    scrollbar_rects.push((geometry.track, geometry.thumb));
                }
            }
            for divider in &info.dividers {
                divider_rects.push(divider.rect);
            }
            focused_rect = info.pane(tab.focused_pane);
        }
        for rect in status_rects {
            fill_rect(bytes, w, h, rect, rgba(theme.status_bg));
        }
        for rect in divider_rects {
            fill_rect(bytes, w, h, rect, rgba(theme.divider));
        }
        for (track, thumb) in scrollbar_rects {
            fill_rect(bytes, w, h, track, rgba(theme.scrollbar_track));
            fill_rect(bytes, w, h, thumb, rgba(theme.scrollbar_thumb));
        }
        if let Some(rect) = focused_rect {
            if self
                .tabs
                .get(self.active)
                .map(|tab| tab.panes.len() > 1)
                .unwrap_or(false)
            {
                draw_border(bytes, w, h, rect, 2, rgba(theme.accent));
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
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.mark_all_dirty();
            }
            self.update_layout();
            self.refresh_title();
            urgent = true;
        }
        if open_import {
            self.import = Some(ImportDialog::new());
        } else {
            self.import = import_dialog;
        }
        if open_logs {
            let connections = config::load_connections();
            let namespace = connections
                .first()
                .map(default_log_namespace)
                .unwrap_or_else(|| "default".into());
            self.logs = Some(LogDialog::new(0, namespace.clone()));
            self.start_log_list(0, namespace);
            urgent = true;
        } else {
            self.logs = log_dialog;
        }
        if let Some((connection_index, namespace)) = log_reload {
            self.start_log_list(connection_index, namespace);
            urgent = true;
        }
        if open_new_tab {
            self.new_tab = true;
        }
        if let Some(choice) = new_tab_choice {
            self.new_tab = false;
            urgent = true;
            match choice {
                Some(index) => self.open_tab(Open::Connection(index)),
                None => self.open_tab(Open::Local),
            }
        }
        if open_settings {
            self.settings = Some(SettingsDialog::new());
            urgent = true;
        } else {
            self.settings = settings_dialog;
        }
        if let Some(version) = settings_download {
            let (tx, rx) = std::sync::mpsc::channel();
            let requested = version.clone();
            let _ = std::thread::Builder::new()
                .name("kubeterm-kubectl".into())
                .spawn(move || {
                    let result = config::install_kubectl(&requested)
                        .map(|_| config::normalize_kubectl_version(&requested))
                        .map_err(|error| error.to_string());
                    let _ = tx.send(result);
                });
            if let Some(dialog) = self.settings.as_mut() {
                dialog.loading = true;
                dialog.message = None;
                dialog.error = None;
                dialog.rx = Some(rx);
            }
            urgent = true;
        }
        if let Some(version) = settings_set_default {
            let mut file = config::load_config();
            file.default_kubectl = Some(version.clone());
            let outcome = config::save_config(&file);
            if let Some(dialog) = self.settings.as_mut() {
                match outcome {
                    Ok(()) => {
                        dialog.message = Some(format!("默认 kubectl 已设为 {version}"));
                        dialog.error = None;
                    }
                    Err(error) => dialog.error = Some(format!("保存 config.toml 失败: {error}")),
                }
            }
            urgent = true;
        }
        if settings_save_config {
            if let Some(dialog) = self.settings.as_mut() {
                let mut file = config::load_config();
                file.font =
                    (!dialog.font.trim().is_empty()).then(|| dialog.font.trim().to_string());
                file.kubectl_mirror =
                    (!dialog.mirror.trim().is_empty()).then(|| dialog.mirror.trim().to_string());
                file.theme = Some(dialog.theme.clone());
                match config::save_config(&file) {
                    Ok(()) => {
                        dialog.message = Some("配置已保存（字体、配色改动重启后生效）".into());
                        dialog.error = None;
                    }
                    Err(error) => {
                        dialog.error = Some(format!("保存 config.toml 失败: {error}"));
                    }
                }
            }
            urgent = true;
        }
        if settings_close {
            self.settings = None;
            urgent = true;
        }
        if log_cancel {
            self.logs = None;
        }
        if let Some((connection_index, namespace, pod, container)) = log_submit {
            let connections = config::load_connections();
            let container = (!container.trim().is_empty()).then(|| container.trim().to_string());
            let Some(connection) = connections.get(connection_index) else {
                self.logs = Some(LogDialog {
                    connection_index,
                    namespace,
                    pod,
                    container: container.unwrap_or_default(),
                    pods: Vec::new(),
                    filter: String::new(),
                    error: Some("还没有任何连接，先导入 kubeconfig".into()),
                    loading: false,
                    list_rx: None,
                });
                self.next_frame = Instant::now();
                return None;
            };
            let source = TabSource::Logs {
                connection: connection.clone(),
                namespace: namespace.trim().to_string(),
                pod: pod.trim().to_string(),
                container,
            };
            match self.open_source(source) {
                Ok(()) => {
                    self.logs = None;
                    urgent = true;
                }
                Err(error) => {
                    self.logs = Some(LogDialog {
                        connection_index,
                        namespace,
                        pod,
                        container: String::new(),
                        pods: Vec::new(),
                        filter: String::new(),
                        error: Some(format!("打开日志失败: {error}")),
                        loading: false,
                        list_rx: None,
                    });
                }
            }
        }
        if import_cancel {
            self.import = None;
        }
        if let Some((name, path, context, namespace, kubectl, color)) = import_submit {
            let context = (!context.trim().is_empty()).then(|| context.trim().to_string());
            let namespace = (!namespace.trim().is_empty()).then(|| namespace.trim().to_string());
            let kubectl = (!kubectl.trim().is_empty()).then(|| kubectl.trim().to_string());
            let color = (!color.trim().is_empty()).then(|| color.trim().to_string());
            match config::import_kubeconfig(
                &name,
                std::path::Path::new(&path),
                context.as_deref(),
                namespace.as_deref(),
                kubectl.as_deref(),
                color.as_deref(),
            ) {
                Ok(connection) => {
                    let source = TabSource::Connection(connection);
                    match self.open_source(source) {
                        Ok(()) => {
                            self.import = None;
                            urgent = true;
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
                self.tabs[index].kill_all();
                self.tabs.remove(index);
                if self.active >= self.tabs.len() {
                    self.active = self.tabs.len().saturating_sub(1);
                }
                if self.tabs.is_empty() {
                    self.open_tab(Open::Local);
                }
                self.layout_dirty = true;
                self.update_layout();
                self.refresh_title();
                urgent = true;
            }
        }

        // Terminal output wakes the window through `pump` in the event loop, so this
        // frame only needs to honour egui own animation/repaint request.
        let egui_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|output| output.repaint_delay)
            .unwrap_or(Duration::from_secs(1));
        // egui asks for a long idle delay (e.g. 1s+); the old 200 ms cap made
        // the window repaint 5x/s while completely idle. Keep responsive egui
        // animation delays as-is, but cap idle at 1s instead.
        self.next_frame = Instant::now() + egui_delay.min(Duration::from_secs(1));
        if urgent {
            self.next_frame = Instant::now();
        }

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
                let mut title = tab.identity.name.clone();
                if let Some(namespace) = &tab.identity.namespace {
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
            tab.kill_all();
        }
        if self.tabs.is_empty() {
            return;
        }
        self.tabs.remove(self.active);
        self.active = active_after_removal(self.active, self.active, self.tabs.len());
        if self.tabs.is_empty() {
            self.open_tab(Open::Local);
        }
        self.layout_dirty = true;
        self.update_layout();
        self.redraw_active();
        self.refresh_title();
    }

    /// Tells the next frame that egui missed the mouse release while a drag ended
    /// outside this window.
    pub(crate) fn cancel_egui_pointer(&mut self) {
        self.cancel_pointer = true;
    }

    fn copy_selection(&mut self) {
        let text = self.tabs.get(self.active).and_then(|tab| {
            tab.panes
                .iter()
                .find(|pane| pane.id == tab.focused_pane)
                .and_then(|pane| pane.session.terminal.selection_text())
        });
        if let Some(text) = text {
            if !text.is_empty() {
                let _ = crate::clipboard::set_text(&text);
            }
        }
    }

    fn paste_clipboard(&mut self) {
        let Some(text) = crate::clipboard::get_text() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let wrote = match self.tabs.get_mut(self.active) {
            Some(tab) => match tab.focused_pane_mut() {
                Some(pane) => {
                    let bytes = if pane.session.terminal.bracketed_paste() {
                        let mut bytes = Vec::with_capacity(text.len() + 12);
                        bytes.extend_from_slice(b"\x1b[200~");
                        bytes.extend_from_slice(text.as_bytes());
                        bytes.extend_from_slice(b"\x1b[201~");
                        bytes
                    } else {
                        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
                    };
                    pane.session.write(&bytes);
                    true
                }
                None => false,
            },
            None => false,
        };
        if wrote {
            self.next_frame = Instant::now();
        }
    }

    pub(crate) fn key(&mut self, event: &KeyEvent) {
        if event.state != ElementState::Pressed {
            return;
        }
        // A focused egui text field owns the keyboard; otherwise typing into a
        // dialog (e.g. a kubectl version) also leaked the characters into the
        // terminal behind it.
        if self.egui_ctx.egui_wants_keyboard_input() {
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
                if text.eq_ignore_ascii_case("d") {
                    self.split_active(Orientation::Horizontal);
                    return;
                }
                if text.eq_ignore_ascii_case("e") {
                    self.split_active(Orientation::Vertical);
                    return;
                }
                if text.eq_ignore_ascii_case("q") {
                    self.close_focused_pane();
                    return;
                }
                if text.eq_ignore_ascii_case("c") {
                    self.copy_selection();
                    return;
                }
                if text.eq_ignore_ascii_case("v") {
                    self.paste_clipboard();
                    return;
                }
            }
            match event.logical_key {
                Key::Named(NamedKey::ArrowLeft) => {
                    self.focus_direction(Direction::Left);
                    return;
                }
                Key::Named(NamedKey::ArrowRight) => {
                    self.focus_direction(Direction::Right);
                    return;
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.focus_direction(Direction::Up);
                    return;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.focus_direction(Direction::Down);
                    return;
                }
                _ => {}
            }
        }
        if shift && !ctrl && !self.modifiers.alt_key() {
            let page = self
                .tabs
                .get(self.active)
                .and_then(|tab| tab.panes.iter().find(|pane| pane.id == tab.focused_pane))
                .map(|pane| pane.session.terminal.rows().max(1) as isize)
                .unwrap_or(1);
            match event.logical_key {
                Key::Named(NamedKey::PageUp) => {
                    self.scroll_focused_pane(page);
                    return;
                }
                Key::Named(NamedKey::PageDown) => {
                    self.scroll_focused_pane(-page);
                    return;
                }
                _ => {}
            }
        }
        if ctrl && matches!(event.logical_key, Key::Named(NamedKey::Tab)) {
            if !self.tabs.is_empty() {
                let step = if shift { self.tabs.len() - 1 } else { 1 };
                self.active = (self.active + step) % self.tabs.len();
                self.redraw_active();
                self.refresh_title();
            }
            return;
        }
        let bytes = encode_key(&event.logical_key, ctrl, shift, self.modifiers.alt_key());
        if let Some(bytes) = bytes {
            let wrote = match self.tabs.get_mut(self.active) {
                Some(tab) => match tab.focused_pane_mut() {
                    Some(pane) => {
                        pane.session.write(&bytes);
                        true
                    }
                    None => false,
                },
                None => false,
            };
            if wrote {
                self.next_frame = Instant::now();
            }
        }
    }
}

/// Encodes a key press as the bytes a terminal expects (xterm-style sequences).
/// App-level Ctrl+Shift chords are handled before this is called.
fn encode_key(key: &Key, ctrl: bool, shift: bool, alt: bool) -> Option<Vec<u8>> {
    let modifier = 1 + u32::from(shift) + 2 * u32::from(alt) + 4 * u32::from(ctrl);
    let csi = |base: &str, final_byte: char| -> Vec<u8> {
        if modifier == 1 {
            format!("\x1b[{base}{final_byte}").into_bytes()
        } else {
            let base = if base.is_empty() { "1" } else { base };
            format!("\x1b[{base};{modifier}{final_byte}").into_bytes()
        }
    };
    let tilde = |number: u32| -> Vec<u8> {
        if modifier == 1 {
            format!("\x1b[{number}~").into_bytes()
        } else {
            format!("\x1b[{number};{modifier}~").into_bytes()
        }
    };
    let with_alt = |bytes: Vec<u8>| -> Vec<u8> {
        if alt {
            let mut prefixed = vec![0x1b];
            prefixed.extend_from_slice(&bytes);
            prefixed
        } else {
            bytes
        }
    };
    match key {
        Key::Named(NamedKey::Enter) => Some(b"\r".to_vec()),
        Key::Named(NamedKey::Backspace) => Some(if ctrl { vec![0x08] } else { vec![0x7f] }),
        // Space arrives as a named key, not a character: without this the
        // terminal dropped every space the user typed.
        Key::Named(NamedKey::Space) => Some(if ctrl {
            vec![0x00]
        } else {
            with_alt(b" ".to_vec())
        }),
        Key::Named(NamedKey::Tab) => Some(if shift {
            b"\x1b[Z".to_vec()
        } else {
            b"\t".to_vec()
        }),
        Key::Named(NamedKey::Escape) => Some(vec![0x1b]),
        Key::Named(NamedKey::Insert) => Some(tilde(2)),
        Key::Named(NamedKey::Delete) => Some(tilde(3)),
        Key::Named(NamedKey::PageUp) => Some(tilde(5)),
        Key::Named(NamedKey::PageDown) => Some(tilde(6)),
        Key::Named(NamedKey::ArrowUp) => Some(csi("", 'A')),
        Key::Named(NamedKey::ArrowDown) => Some(csi("", 'B')),
        Key::Named(NamedKey::ArrowRight) => Some(csi("", 'C')),
        Key::Named(NamedKey::ArrowLeft) => Some(csi("", 'D')),
        Key::Named(NamedKey::Home) => Some(csi("", 'H')),
        Key::Named(NamedKey::End) => Some(csi("", 'F')),
        Key::Named(NamedKey::F1) => Some(if modifier == 1 {
            b"\x1bOP".to_vec()
        } else {
            csi("1", 'P')
        }),
        Key::Named(NamedKey::F2) => Some(if modifier == 1 {
            b"\x1bOQ".to_vec()
        } else {
            csi("1", 'Q')
        }),
        Key::Named(NamedKey::F3) => Some(if modifier == 1 {
            b"\x1bOR".to_vec()
        } else {
            csi("1", 'R')
        }),
        Key::Named(NamedKey::F4) => Some(if modifier == 1 {
            b"\x1bOS".to_vec()
        } else {
            csi("1", 'S')
        }),
        Key::Named(NamedKey::F5) => Some(tilde(15)),
        Key::Named(NamedKey::F6) => Some(tilde(17)),
        Key::Named(NamedKey::F7) => Some(tilde(18)),
        Key::Named(NamedKey::F8) => Some(tilde(19)),
        Key::Named(NamedKey::F9) => Some(tilde(20)),
        Key::Named(NamedKey::F10) => Some(tilde(21)),
        Key::Named(NamedKey::F11) => Some(tilde(23)),
        Key::Named(NamedKey::F12) => Some(tilde(24)),
        Key::Character(text) if ctrl => {
            // Ctrl+letter: the byte is the control character.
            match text.chars().next() {
                Some(ch) => {
                    let byte = (ch.to_ascii_uppercase() as u8) & 0x1f;
                    Some(with_alt(vec![byte]))
                }
                None => None,
            }
        }
        Key::Character(text) => Some(with_alt(text.as_bytes().to_vec())),
        _ => None,
    }
}

/// Blits a pane canvas into the window buffer at the pane rectangle.
fn blit_pane(dst: &mut [[u8; 4]], dst_w: usize, dst_h: usize, rect: Rect, canvas: &Canvas) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let x0 = rect.x.max(0) as usize;
    let y0 = rect.y.max(0) as usize;
    if x0 >= dst_w || y0 >= dst_h {
        return;
    }
    let width = (rect.width as usize).min(canvas.width).min(dst_w - x0);
    let height = (rect.height as usize).min(canvas.height).min(dst_h - y0);
    for y in 0..height {
        let src_start = y * canvas.width;
        let dst_start = (y0 + y) * dst_w + x0;
        dst[dst_start..dst_start + width]
            .copy_from_slice(&canvas.pixels()[src_start..src_start + width]);
    }
}

fn fill_rect(dst: &mut [[u8; 4]], dst_w: usize, dst_h: usize, rect: Rect, color: [u8; 4]) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let x0 = rect.x.max(0) as usize;
    let y0 = rect.y.max(0) as usize;
    if x0 >= dst_w || y0 >= dst_h {
        return;
    }
    let width = (rect.width as usize).min(dst_w - x0);
    let height = (rect.height as usize).min(dst_h - y0);
    for y in 0..height {
        let start = (y0 + y) * dst_w + x0;
        dst[start..start + width].fill(color);
    }
}

fn draw_border(
    dst: &mut [[u8; 4]],
    dst_w: usize,
    dst_h: usize,
    rect: Rect,
    thickness: i32,
    color: [u8; 4],
) {
    let t = thickness.max(1);
    fill_rect(
        dst,
        dst_w,
        dst_h,
        Rect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: t,
        },
        color,
    );
    fill_rect(
        dst,
        dst_w,
        dst_h,
        Rect {
            x: rect.x,
            y: rect.y + rect.height - t,
            width: rect.width,
            height: t,
        },
        color,
    );
    fill_rect(
        dst,
        dst_w,
        dst_h,
        Rect {
            x: rect.x,
            y: rect.y,
            width: t,
            height: rect.height,
        },
        color,
    );
    fill_rect(
        dst,
        dst_w,
        dst_h,
        Rect {
            x: rect.x + rect.width - t,
            y: rect.y,
            width: t,
            height: rect.height,
        },
        color,
    );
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

/// What the tab strip asked for this frame; the paint pass applies it afterwards.
#[derive(Default)]
struct TabBarActions {
    switched: Option<usize>,
    drag_start: Option<(u64, String, (f32, f32))>,
    close_tab: Option<usize>,
    open_new_tab: bool,
    open_import: bool,
    open_logs: bool,
    open_settings: bool,
}

/// The tab strip: motty-style pills (tab / tabHover / tabActive derived from the
/// scheme), one per tab, with the connection's colour dot and a close button on the
/// active tab and on hover; a "+" plus and three quiet action buttons on the right.
fn paint_tab_bar(
    ui: &mut egui::Ui,
    titles: &[(u64, String, Option<egui::Color32>)],
    active: usize,
    theme: &crate::theme::Theme,
) -> TabBarActions {
    use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Vec2};

    let mut actions = TabBarActions::default();
    let width = ui.ctx().content_rect().width().max(1.0);
    let (bar, _) = ui.allocate_exact_size(Vec2::new(width, BAR_HEIGHT), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(bar, 0.0, theme.bar_bg);
    painter.hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        egui::Stroke::new(1.0_f32, theme.divider),
    );

    // The action buttons sit on the right, laid out from the edge inwards.
    let specs: [(&str, u8); 3] = [("导入", 0), ("日志", 1), ("设置", 2)];
    let mut right = width - 8.0;
    for (label, kind) in specs.iter().rev() {
        let galley = painter.layout_no_wrap(
            (*label).to_string(),
            FontId::proportional(12.5),
            theme.muted,
        );
        let button_w = galley.size().x + 18.0;
        let rect = Rect::from_min_size(
            Pos2::new(right - button_w, (BAR_HEIGHT - 26.0) / 2.0),
            Vec2::new(button_w, 26.0),
        );
        right -= button_w + 2.0;
        let response = ui.interact(rect, egui::Id::new(("tab-action", *kind)), Sense::click());
        if response.hovered() {
            painter.rect_filled(rect, CornerRadius::same(6), theme.surface_hover);
        }
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            *label,
            FontId::proportional(12.5),
            if response.hovered() {
                theme.text
            } else {
                theme.muted
            },
        );
        if response.clicked() {
            match kind {
                0 => actions.open_import = true,
                1 => actions.open_logs = true,
                _ => actions.open_settings = true,
            }
        }
    }
    let controls_left = right - 6.0;

    // Tabs: pills in the window bar, as motty draws them.
    let text_font = FontId::proportional(13.5);
    let tab_y = 6.0;
    let tab_h = BAR_HEIGHT - 12.0;
    let tab_radius = CornerRadius::same(6);
    let mut x = 8.0;
    for (index, (tab_id, title, color)) in titles.iter().enumerate() {
        let bound = controls_left - 34.0;
        if x + 84.0 > bound {
            break;
        }
        let is_active = index == active;
        let text_color = if is_active { theme.text } else { theme.muted };
        let galley = painter.layout_no_wrap(title.clone(), text_font.clone(), text_color);
        let tab_w = (54.0 + galley.size().x).min(250.0).min(bound - x);
        let rect = Rect::from_min_size(Pos2::new(x, tab_y), Vec2::new(tab_w, tab_h));
        let response = ui.interact(
            rect,
            egui::Id::new(("tab", *tab_id)),
            Sense::click_and_drag(),
        );
        let fill = if is_active {
            theme.tab_active
        } else if response.hovered() {
            theme.tab_hover
        } else {
            theme.tab
        };
        painter.rect_filled(rect, tab_radius, fill);
        let accent = color.unwrap_or(theme.accent);
        painter.circle_filled(
            Pos2::new(rect.left() + 15.0, rect.center().y),
            3.0,
            accent.gamma_multiply(if is_active { 1.0 } else { 0.65 }),
        );
        let text_left = rect.left() + 24.0;
        let text_rect = Rect::from_min_max(
            Pos2::new(text_left, rect.top()),
            Pos2::new(rect.right() - 28.0, rect.bottom()),
        );
        painter.with_clip_rect(text_rect).galley(
            Pos2::new(text_left, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );

        // Per-tab close button: visible on the active tab and on hover.
        let close_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 15.0, rect.center().y),
            Vec2::new(20.0, 20.0),
        );
        let close_response = ui.interact(
            close_rect,
            egui::Id::new(("tab-close", *tab_id)),
            Sense::click(),
        );
        if is_active || response.hovered() || close_response.hovered() {
            if close_response.hovered() {
                painter.circle_filled(close_rect.center(), 8.0, theme.tab_close_hot);
            }
            painter.text(
                close_rect.center(),
                Align2::CENTER_CENTER,
                "×",
                FontId::proportional(14.0),
                if close_response.hovered() {
                    theme.text
                } else {
                    theme.muted
                },
            );
        }
        if close_response.clicked() {
            actions.close_tab = Some(index);
        } else if response.clicked() {
            actions.switched = Some(index);
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            let local = response
                .interact_pointer_pos()
                .map(|pos| (pos.x, pos.y))
                .unwrap_or((0.0, 0.0));
            actions.drag_start = Some((*tab_id, title.clone(), local));
        }
        x += tab_w + 4.0;
    }

    // "+" after the tabs.
    let plus = Rect::from_min_size(
        Pos2::new(x + 2.0, (BAR_HEIGHT - 26.0) / 2.0),
        Vec2::new(26.0, 26.0),
    );
    let plus_response = ui.interact(plus, egui::Id::new("tab-new"), Sense::click());
    if plus_response.hovered() {
        painter.rect_filled(plus, CornerRadius::same(6), theme.surface_hover);
    }
    painter.text(
        plus.center(),
        Align2::CENTER_CENTER,
        "+",
        FontId::proportional(18.0),
        if plus_response.hovered() {
            theme.text
        } else {
            theme.muted
        },
    );
    if plus_response.clicked() {
        actions.open_new_tab = true;
    }
    let _ = plus_response.on_hover_text("新建标签");

    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_node_keeps_the_split_shape_and_ratio() {
        let layout = Layout::split(
            1,
            Orientation::Horizontal,
            0.25,
            Layout::leaf(1),
            Layout::split(
                2,
                Orientation::Vertical,
                0.5,
                Layout::leaf(2),
                Layout::leaf(3),
            ),
        );
        match saved_node(&layout) {
            config::SavedNode::Split {
                orientation,
                ratio,
                first,
                second,
            } => {
                assert_eq!(orientation, "horizontal");
                assert!((ratio - 0.25).abs() < 1e-6);
                assert_eq!(*first, config::SavedNode::Leaf);
                match *second {
                    config::SavedNode::Split {
                        orientation, ratio, ..
                    } => {
                        assert_eq!(orientation, "vertical");
                        assert!((ratio - 0.5).abs() < 1e-6);
                    }
                    _ => panic!("expected a nested split"),
                }
            }
            _ => panic!("expected a split"),
        }
    }

    #[test]
    fn function_keys_shift_tab_insert_and_modifiers_encode_as_xterm() {
        assert_eq!(
            encode_key(&Key::Named(NamedKey::F1), false, false, false),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            encode_key(&Key::Named(NamedKey::F5), false, false, false),
            Some(b"\x1b[15~".to_vec())
        );
        assert_eq!(
            encode_key(&Key::Named(NamedKey::F12), false, false, false),
            Some(b"\x1b[24~".to_vec())
        );
        assert_eq!(
            encode_key(&Key::Named(NamedKey::Tab), false, true, false),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            encode_key(&Key::Named(NamedKey::Insert), false, false, false),
            Some(b"\x1b[2~".to_vec())
        );
        assert_eq!(
            encode_key(&Key::Named(NamedKey::ArrowLeft), true, false, false),
            Some(b"\x1b[1;5D".to_vec())
        );
        assert_eq!(
            encode_key(&Key::Character("x".into()), false, false, true),
            Some(b"\x1bx".to_vec())
        );
        assert_eq!(
            encode_key(&Key::Character("c".into()), true, false, false),
            Some(vec![0x03])
        );
    }

    #[test]
    fn tab_colour_specs_parse_hex_and_names() {
        assert_eq!(
            parse_color("#ff0000"),
            Some(egui::Color32::from_rgb(255, 0, 0))
        );
        assert_eq!(
            parse_color("#0f0"),
            Some(egui::Color32::from_rgb(0, 255, 0))
        );
        assert!(parse_color("blue").is_some());
        assert!(parse_color("not-a-colour").is_none());
        assert!(parse_color("#12345").is_none());
    }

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
