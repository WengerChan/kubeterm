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
use crate::icons::{self, Icon};
use crate::layout::{self, Direction, Layout, Orientation};
use crate::logs;
use crate::session::{Identity, Session};
use crate::term::CellData;
use crate::theme::Theme;

/// Floating-Island metrics from docs/gemini_generated/ui_design_specification.md.
/// Outer window padding (the canvas gutter around the islands).
const WINDOW_PAD: f32 = 8.0;
/// Gap between the floating islands.
const GUTTER: f32 = 6.0;
/// Height of the frameless title bar in logical pixels.
pub(crate) const CHROME_HEIGHT: f32 = 36.0;
/// Height of the tab strip at the top of the terminal island.
const TAB_ROW_HEIGHT: f32 = 36.0;
/// Top of the workbench canvas: title chrome + gutter + tab row. The name is kept
/// for the drag hit-test seam (`WindowArea.tab_bar_px`); anything at the top counts.
pub(crate) const BAR_HEIGHT: f32 = CHROME_HEIGHT + GUTTER + TAB_ROW_HEIGHT;
/// Width of the far-left activity rail island.
const RAIL_WIDTH: f32 = 46.0;
/// Width of the connection sidebar island (spec default 250px).
const SIDEBAR_WIDTH: f32 = 250.0;
const FONT_SIZE: f32 = 14.0;
/// Height of the workspace bottom status island in logical pixels.
const STATUS_HEIGHT: f32 = 28.0;
/// Corner radius of the floating islands / selected cards.
const ISLAND_RADIUS: u8 = 8;
/// Corner radius of inputs and small buttons.
const CONTROL_RADIUS: u8 = 6;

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

/// What sort of session a tab holds — picks the glyph in the tab strip.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TabKind {
    Local,
    Cluster,
    Logs,
}

impl TabKind {
    fn icon(self) -> Icon {
        match self {
            TabKind::Local => Icon::Terminal,
            TabKind::Cluster => Icon::Cluster,
            TabKind::Logs => Icon::Logs,
        }
    }
}

/// One tab as the tab strip needs to see it.
#[derive(Clone)]
struct TabChip {
    id: u64,
    name: String,
    namespace: Option<String>,
    color: Option<egui::Color32>,
    kind: TabKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarPage {
    Sessions,
    Connections,
}

/// The workbench sidebar: a page (tabs / connections) plus its filter text.
struct SidebarState {
    open: bool,
    page: SidebarPage,
    query: String,
    selected_connection: Option<usize>,
    sort_desc: bool,
}

impl Default for SidebarState {
    fn default() -> SidebarState {
        SidebarState {
            open: true,
            // The Floating-Island design opens on the connection sidebar.
            page: SidebarPage::Connections,
            query: String::new(),
            selected_connection: None,
            sort_desc: false,
        }
    }
}

/// One pane's identity as the status strip needs to see it.
#[derive(Clone)]
struct StatusInfo {
    pane_id: u64,
    /// Top-left corner and width of the strip, in egui points.
    pos: egui::Pos2,
    width: f32,
    name: String,
    context: Option<String>,
    namespace: Option<String>,
    kubectl: Option<String>,
    color: Option<egui::Color32>,
    focused: bool,
    index: usize,
    count: usize,
}

/// The workspace bottom status island (one per window): the focused pane's identity
/// plus the terminal cursor position.
struct WorkspaceStatusInfo {
    name: String,
    context: Option<String>,
    namespace: Option<String>,
    kubectl: Option<String>,
    color: Option<egui::Color32>,
    line: usize,
    col: usize,
    pane_index: usize,
    pane_count: usize,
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
    /// Start the OS move loop from the integrated title bar.
    StartWindowDrag,
    /// The title bar's close button asked to close this window.
    Close,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Appearance,
    Kubectl,
    Terminal,
}

struct SettingsDialog {
    tab: SettingsTab,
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
            tab: SettingsTab::Appearance,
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
    /// The keyboard-shortcut cheat sheet is open.
    help: bool,
    /// The command palette (Ctrl+Shift+P) is open, with its query and selection.
    palette: Option<PaletteState>,
    /// Workbench sidebar: page, filter and open state.
    sidebar: SidebarState,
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
        // UI sans (Noto Sans CJK SC, proportional) is the primary proportional font;
        // the terminal's monospaced CJK stays in the Monospace family.
        fonts.font_data.insert(
            "ui".into(),
            Arc::new(egui::FontData::from_static(crate::config::ui_font())),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "ui".into());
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
            help: false,
            palette: None,
            sidebar: SidebarState::default(),
            cancel_pointer: false,
            cursor: None,
            drag: None,
            last_click: None,
            theme,
        };
        state.update_layout();
        if let Ok(icon) =
            winit::window::Icon::from_rgba(icons::app_icon_rgba(&state.theme, 64), 64, 64)
        {
            state.window.set_window_icon(Some(icon));
        }
        Ok(state)
    }

    /// True while a modal dialog owns the window (keys, clicks and wheel go to it).
    fn modal_open(&self) -> bool {
        self.new_tab
            || self.help
            || self.palette.is_some()
            || self.logs.is_some()
            || self.import.is_some()
            || self.settings.is_some()
    }

    /// Which window edge is the pointer on? Borderless windows get their resize
    /// affordance from the app itself (see `drag_resize_window`).
    fn resize_direction(&self, point: Point) -> Option<winit::window::ResizeDirection> {
        if self.window.is_maximized() {
            return None;
        }
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        let edge = (5.0 * scale).round().max(4.0) as i32;
        resize_direction_from_edges(
            point.x < edge,
            point.x >= size.width as i32 - edge,
            point.y < edge,
            point.y >= size.height as i32 - edge,
        )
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

    /// The sidebar shows when toggled on and the window is wide enough for it.
    fn sidebar_visible(&self) -> bool {
        let scale = self.window.scale_factor() as f32;
        self.sidebar.open && (self.window.inner_size().width as f32 / scale) >= 720.0
    }

    /// Left edge of the workspace column in physical pixels: window pad, rail
    /// island, gutter, then the sidebar island when it is visible.
    fn sidebar_total_px(&self) -> i32 {
        let scale = self.window.scale_factor() as f32;
        let mut logical = WINDOW_PAD + RAIL_WIDTH + GUTTER;
        if self.sidebar_visible() {
            logical += SIDEBAR_WIDTH + GUTTER;
        }
        (logical * scale).round() as i32
    }

    /// The terminal island's outer rectangle (tab strip + viewport), in physical
    /// pixels: from the workspace left edge to the right window pad, from just
    /// under the title bar to just above the workspace status island.
    fn terminal_island_rect(&self) -> Rect {
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        let left = self.sidebar_total_px().min(size.width as i32 - 80).max(0);
        let top = ((CHROME_HEIGHT + GUTTER) * scale).round() as i32;
        let right = (size.width as f32 - WINDOW_PAD * scale).round() as i32;
        let bottom =
            (size.height as f32 - (WINDOW_PAD + STATUS_HEIGHT + GUTTER) * scale).round() as i32;
        Rect {
            x: left,
            y: top,
            width: (right - left).max(1),
            height: (bottom - top).max(1),
        }
    }

    /// The terminal viewport: the island minus its 36px tab strip, with the design
    /// spec's 14px / 16px viewport padding so the first prompt is not glued to the
    /// island edge.
    fn content_rect(&self) -> Rect {
        let scale = self.window.scale_factor() as f32;
        let island = self.terminal_island_rect();
        let pad_x = (16.0 * scale).round() as i32;
        let pad_y = (14.0 * scale).round() as i32;
        let tab_h = (TAB_ROW_HEIGHT * scale).round() as i32;
        Rect {
            x: island.x + pad_x,
            y: island.y + tab_h + pad_y,
            width: (island.width - 2 * pad_x).max(1),
            height: (island.height - tab_h - 2 * pad_y).max(1),
        }
    }

    fn splitter_px(&self) -> i32 {
        ((5.0 * self.window.scale_factor() as f32).round() as i32).max(1)
    }

    fn scrollbar_width(&self) -> i32 {
        ((7.0 * self.window.scale_factor() as f32).round() as i32).max(2)
    }

    fn scrollbar_margin(&self) -> i32 {
        ((2.0 * self.window.scale_factor() as f32).round() as i32).max(1)
    }

    /// No per-pane status strip any more: the Floating-Island design puts one
    /// status island under the whole workspace.
    fn status_px(&self) -> i32 {
        0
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
        if self.modal_open() {
            return;
        }
        let Some(cursor) = self.cursor else {
            return;
        };
        let point = Point {
            x: cursor.0.round() as i32,
            y: cursor.1.round() as i32,
        };
        // The top edge lives above the tab bar (egui territory) so it gets its
        // own early resize check; the other edges go through the content path
        // below where scrollbars and dividers keep priority.
        let edge = (5.0 * self.window.scale_factor() as f32).round().max(4.0) as i32;
        if point.y < edge {
            if let Some(direction) = self.resize_direction(point) {
                self.start_window_resize(direction);
                return;
            }
        }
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
        if let Some(direction) = self.resize_direction(point) {
            self.start_window_resize(direction);
            return;
        }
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

    fn start_window_resize(&mut self, direction: winit::window::ResizeDirection) {
        let _ = self.window.drag_resize_window(direction);
        self.cancel_pointer = true;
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
        if self.modal_open() {
            return;
        }
        let active = self.active;
        let content = self.content_rect();
        let gap = self.splitter_px();
        if let Some((x, y)) = self.cursor {
            let point = Point {
                x: x.round() as i32,
                y: y.round() as i32,
            };
            if !content.contains(point) {
                return;
            }
        }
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
        // Decided before the softbuffer borrow so the whole frame agrees on it.
        let modal_open = self.modal_open();
        let sidebar_visible = self.sidebar_visible();
        let maximized = self.window.is_maximized();
        let window_px = self.window.inner_size();
        let edge_px = (5.0 * self.window.scale_factor() as f32).round().max(4.0);
        let resizable = !maximized;

        let content = self.content_rect();
        let terminal_island = self.terminal_island_rect();
        let gap = self.splitter_px();
        let scrollbar_width = self.scrollbar_width();
        let scrollbar_margin = self.scrollbar_margin();
        let status_px = self.status_px();
        let ui_scale = self.window.scale_factor() as f32;
        let workspace_status: Option<WorkspaceStatusInfo> = self.tabs.get(self.active).map(|tab| {
            let pane = tab
                .panes
                .iter()
                .find(|pane| pane.id == tab.focused_pane)
                .or_else(|| tab.panes.first());
            let (col, row) = pane
                .map(|pane| pane.session.terminal.cursor())
                .unwrap_or((0, 0));
            let index = tab
                .panes
                .iter()
                .position(|pane| pane.id == tab.focused_pane)
                .unwrap_or(0);
            WorkspaceStatusInfo {
                name: tab.identity.name.clone(),
                context: tab.identity.context.clone(),
                namespace: tab.identity.namespace.clone(),
                kubectl: tab.identity.kubectl.clone(),
                color: tab.identity.color.as_deref().and_then(parse_color),
                line: row + 1,
                col: col + 1,
                pane_index: index,
                pane_count: tab.panes.len(),
            }
        });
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
        let chips: Vec<TabChip> = self
            .tabs
            .iter()
            .map(|tab| TabChip {
                id: tab.id,
                name: tab.identity.name.clone(),
                namespace: tab.identity.namespace.clone(),
                color: tab.identity.color.as_deref().and_then(parse_color),
                kind: match &tab.source {
                    TabSource::Local => TabKind::Local,
                    TabSource::Connection(_) => TabKind::Cluster,
                    TabSource::Logs { .. } => TabKind::Logs,
                },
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
        let mut open_help = false;
        let mut open_palette = false;
        let mut window_minimize = false;
        let mut window_maximize = false;
        let mut window_close = false;
        let mut window_drag = false;
        let mut split_right_action = false;
        let mut split_down_action = false;
        let mut palette_action: Option<PaletteAction> = None;
        let mut palette_close = false;
        let mut settings_download: Option<String> = None;
        let mut settings_set_default: Option<String> = None;
        let mut settings_save_config = false;
        let mut settings_close = false;
        let mut new_tab_choice: Option<Option<usize>> = None;
        let connections = config::load_connections();
        // When a cluster tab is active, select its connection card by default so the
        // sidebar shows the design's selected state after restore/startup.
        if self.sidebar.selected_connection.is_none() {
            if let Some(tab) = self.tabs.get(self.active) {
                if let TabSource::Connection(connection) = &tab.source {
                    if let Some(index) = connections.iter().position(|c| c.slug == connection.slug)
                    {
                        self.sidebar.selected_connection = Some(index);
                    }
                }
            }
        }
        let mut log_dialog = self.logs.take();
        let mut log_submit: Option<(usize, String, String, String)> = None;
        let mut log_reload: Option<(usize, String)> = None;
        let mut log_cancel = false;
        let mut import_dialog = self.import.take();
        let mut settings_dialog = self.settings.take();
        let mut import_submit: Option<(String, String, String, String, String, String)> = None;
        let mut import_cancel = false;
        let mut new_tab_cancel = false;
        let mut close_help = false;
        let sidebar_total = (WINDOW_PAD
            + RAIL_WIDTH
            + GUTTER
            + if sidebar_visible {
                SIDEBAR_WIDTH + GUTTER
            } else {
                0.0
            })
        .min((width.get() as f32 / ui_scale - 1.0).max(1.0));
        let mut sidebar_toggle = false;
        let mut rail_toggle: Option<SidebarPage> = None;
        let mut rail_logs = false;
        let mut rail_settings = false;
        let mut rail_help = false;
        let mut sidebar_actions = SidebarActions::default();
        let theme = self.theme.clone();
        let full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            egui::Area::new(egui::Id::new("chrome"))
                .fixed_pos(egui::pos2(0.0, 0.0))
                .show(ui.ctx(), |ui| {
                    let actions = paint_chrome(
                        ui,
                        &chips,
                        active,
                        &theme,
                        maximized,
                        sidebar_visible,
                        sidebar_total,
                    );
                    if !modal_open {
                        switched = actions.switched;
                        drag_start = actions.drag_start;
                        close_tab = actions.close_tab;
                        open_new_tab = actions.open_new_tab;
                        open_palette = actions.open_palette;
                        window_minimize = actions.window_minimize;
                        window_maximize = actions.window_maximize;
                        window_close = actions.window_close;
                        window_drag = actions.window_drag;
                        sidebar_toggle = actions.toggle_sidebar;
                        split_right_action = actions.split_right;
                        split_down_action = actions.split_down;
                    }
                });
            egui::Area::new(egui::Id::new("rail"))
                .fixed_pos(egui::pos2(WINDOW_PAD, CHROME_HEIGHT + GUTTER))
                .show(ui.ctx(), |ui| {
                    let actions = paint_rail(ui, &theme, &self.sidebar, sidebar_visible);
                    if !modal_open {
                        rail_toggle = actions.toggle_page;
                        rail_logs = actions.open_logs;
                        rail_settings = actions.open_settings;
                        rail_help = actions.open_help;
                    }
                });
            if sidebar_visible {
                egui::Area::new(egui::Id::new("sidebar"))
                    .fixed_pos(egui::pos2(
                        WINDOW_PAD + RAIL_WIDTH + GUTTER,
                        CHROME_HEIGHT + GUTTER,
                    ))
                    .show(ui.ctx(), |ui| {
                        paint_sidebar(
                            ui,
                            &theme,
                            &mut self.sidebar,
                            &chips,
                            active,
                            &connections,
                            &mut sidebar_actions,
                        );
                    });
            }
            if let Some(info) = workspace_status.as_ref() {
                let window_rect = ui.ctx().content_rect();
                let status_w = (window_rect.width() - WINDOW_PAD - sidebar_total).max(1.0);
                egui::Area::new(egui::Id::new("workspace-status"))
                    .fixed_pos(egui::pos2(
                        sidebar_total,
                        window_rect.height() - WINDOW_PAD - STATUS_HEIGHT,
                    ))
                    .interactable(false)
                    .show(ui.ctx(), |ui| {
                        paint_workspace_status(ui, info, &theme, status_w);
                    });
            }
            if self.new_tab {
                let actions = new_tab_dialog(ui.ctx(), &connections, &theme);
                if let Some(choice) = actions.choice {
                    new_tab_choice = Some(choice);
                }
                if actions.cancel {
                    new_tab_cancel = true;
                }
                if actions.open_import {
                    open_import = true;
                }
            }
            if let Some(dialog) = log_dialog.as_mut() {
                let actions = log_dialog_ui(ui.ctx(), dialog, &connections, &theme);
                log_reload = actions.reload;
                log_cancel = actions.cancel;
                if actions.submit {
                    log_submit = Some((
                        dialog.connection_index,
                        dialog.namespace.clone(),
                        dialog.pod.clone(),
                        dialog.container.clone(),
                    ));
                }
            }
            if let Some(dialog) = import_dialog.as_mut() {
                let actions = import_dialog_ui(ui.ctx(), dialog, &theme);
                import_cancel = actions.cancel;
                if actions.submit {
                    import_submit = Some((
                        dialog.name.clone(),
                        dialog.path.clone(),
                        dialog.context.clone(),
                        dialog.namespace.clone(),
                        dialog.kubectl.clone(),
                        dialog.color.clone(),
                    ));
                }
            }
            if let Some(dialog) = settings_dialog.as_mut() {
                let actions = settings_dialog_ui(ui.ctx(), dialog, &theme);
                settings_download = actions.download;
                settings_set_default = actions.set_default;
                settings_save_config = actions.save;
                settings_close = actions.close;
            }
            if self.help && help_dialog_ui(ui.ctx(), &theme) {
                close_help = true;
            }
            if let Some(palette) = self.palette.as_mut() {
                let outcome = palette_ui(ui.ctx(), palette, &chips, &connections, &theme);
                palette_action = outcome.action;
                if outcome.close {
                    palette_close = true;
                }
            }
            if !modal_open && self.drag.is_none() && resizable {
                if let Some(pos) = ui.ctx().pointer_latest_pos() {
                    let px = pos.x * ui_scale;
                    let py = pos.y * ui_scale;
                    if let Some(direction) = resize_direction_from_edges(
                        px < edge_px,
                        px >= window_px.width as f32 - edge_px,
                        py < edge_px,
                        py >= window_px.height as f32 - edge_px,
                    ) {
                        ui.ctx().set_cursor_icon(resize_cursor(direction));
                    }
                }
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
        // softbuffer hands back the previous frame pixels and the egui software
        // renderer only blends non-transparent shapes, so nothing else clears the tab
        // bar. Without this, removed tabs and the drag ghost stay painted there.
        // Floating-Island ground: the whole window is the canvas colour, with the
        // islands painting their own surfaces on top (egui) and the terminal grid
        // blitted into the content rect below.
        bytes.fill(bgra(theme.window_bg));

        // Terminal panes first, then dividers, scrollbars and the focus outline, then
        // egui on top.
        let mut divider_rects: Vec<(Rect, Orientation)> = Vec::new();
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
                divider_rects.push((divider.rect, divider.orientation));
            }
            focused_rect = info.pane(tab.focused_pane);
        }
        let pointer = self.cursor.map(|(x, y)| Point {
            x: x.round() as i32,
            y: y.round() as i32,
        });
        let split_dragging = matches!(self.drag, Some(PointerDrag::Split(_)));
        for rect in status_rects {
            fill_rect(bytes, w, h, rect, bgra(theme.status_bg));
        }
        for (rect, orientation) in divider_rects {
            // The gap stays terminal-coloured and carries a small rounded grip.
            fill_rect(bytes, w, h, rect, bgra(theme.window_bg));
            let grip = divider_grip(rect, orientation, ppp);
            let hot = split_dragging || pointer.map(|p| rect.contains(p)).unwrap_or(false);
            fill_round_rect(
                bytes,
                w,
                h,
                grip,
                1.5 * ppp,
                bgra(if hot {
                    theme.accent
                } else {
                    theme.border_strong
                }),
            );
        }
        for (track, thumb) in scrollbar_rects {
            let hot = pointer.map(|p| track.contains(p)).unwrap_or(false);
            let radius = scrollbar_width as f32 / 2.0;
            fill_round_rect(bytes, w, h, track, radius, bgra(theme.scrollbar_track));
            fill_round_rect(
                bytes,
                w,
                h,
                thumb,
                radius.min(thumb.width as f32 / 2.0),
                bgra(if hot {
                    theme.scrollbar_thumb_hover
                } else {
                    theme.scrollbar_thumb
                }),
            );
        }
        if let Some(rect) = focused_rect {
            if self
                .tabs
                .get(self.active)
                .map(|tab| tab.panes.len() > 1)
                .unwrap_or(false)
            {
                stroke_round_rect_inside(
                    bytes,
                    w,
                    h,
                    rect,
                    9.0 * ppp,
                    2.0 * ppp,
                    bgra(theme.accent),
                );
            }
        }
        // Round the terminal island's corners (the canvas itself is rectangular).
        mask_round_rect_corners(
            bytes,
            w,
            h,
            terminal_island,
            ISLAND_RADIUS as f32 * ppp,
            bgra(theme.window_bg),
        );
        let mut buffer_ref = BufferMutRef::new(bytes, w, h);
        self.render.render(
            &mut buffer_ref,
            &paint_jobs,
            &full_output.textures_delta,
            full_output.pixels_per_point,
        );
        let _ = buffer.present();

        // Sidebar / rail actions are applied after the egui pass, same as the chrome.
        if !modal_open {
            if sidebar_toggle {
                self.sidebar.open = !self.sidebar.open;
                self.update_layout();
                urgent = true;
            }
            if let Some(page) = rail_toggle {
                if self.sidebar.open && self.sidebar.page == page && self.sidebar_visible() {
                    self.sidebar.open = false;
                } else {
                    self.sidebar.open = true;
                    self.sidebar.page = page;
                }
                self.update_layout();
                urgent = true;
            }
            if let Some(index) = sidebar_actions.switched {
                switched = Some(index);
            }
            if let Some(index) = sidebar_actions.close_tab {
                close_tab = Some(index);
            }
            if sidebar_actions.open_new_tab {
                open_new_tab = true;
            }
            if let Some(index) = sidebar_actions.open_connection {
                new_tab_choice = Some(Some(index));
            }
            if sidebar_actions.open_import {
                open_import = true;
            }
            if sidebar_actions.open_local {
                new_tab_choice = Some(None);
            }
            if sidebar_actions.refresh {
                urgent = true;
            }
            if sidebar_actions.toggle_sort {
                self.sidebar.sort_desc = !self.sidebar.sort_desc;
                urgent = true;
            }
            if sidebar_actions.open_palette {
                open_palette = true;
            }
            if rail_logs {
                open_logs = true;
            }
            if rail_settings {
                open_settings = true;
            }
            if rail_help {
                open_help = true;
            }
        }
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
        if new_tab_cancel {
            self.new_tab = false;
            urgent = true;
        }
        if let Some(choice) = new_tab_choice {
            self.new_tab = false;
            urgent = true;
            match choice {
                Some(index) => self.open_tab(Open::Connection(index)),
                None => self.open_tab(Open::Local),
            }
        }
        if open_help {
            self.help = true;
            urgent = true;
        }
        if close_help {
            self.help = false;
            urgent = true;
        }
        if open_palette {
            self.palette = Some(PaletteState::new());
            urgent = true;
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

        if palette_close {
            self.palette = None;
            urgent = true;
        }
        if let Some(action) = palette_action {
            self.palette = None;
            urgent = true;
            match action {
                PaletteAction::SwitchTab(index) => {
                    if index < self.tabs.len() {
                        self.active = index;
                        if let Some(tab) = self.tabs.get_mut(self.active) {
                            tab.mark_all_dirty();
                        }
                        self.update_layout();
                        self.refresh_title();
                    }
                }
                PaletteAction::OpenConnection(index) => self.open_tab(Open::Connection(index)),
                PaletteAction::NewLocal => self.open_tab(Open::Local),
                PaletteAction::SplitHorizontal => self.split_active(Orientation::Horizontal),
                PaletteAction::SplitVertical => self.split_active(Orientation::Vertical),
                PaletteAction::Settings => self.settings = Some(SettingsDialog::new()),
                PaletteAction::Import => self.import = Some(ImportDialog::new()),
                PaletteAction::Logs => {
                    let connections = config::load_connections();
                    let namespace = connections
                        .first()
                        .map(default_log_namespace)
                        .unwrap_or_else(|| "default".into());
                    self.logs = Some(LogDialog::new(0, namespace.clone()));
                    self.start_log_list(0, namespace);
                }
                PaletteAction::Help => self.help = true,
                PaletteAction::ToggleSidebar => {
                    self.sidebar.open = !self.sidebar.open;
                }
            }
        }
        if window_minimize {
            self.window.set_minimized(true);
        }
        if window_maximize {
            let now = self.window.is_maximized();
            self.window.set_maximized(!now);
            urgent = true;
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

        if window_close {
            return Some(WindowAction::Close);
        }
        if split_right_action {
            self.split_active(Orientation::Horizontal);
            urgent = true;
        }
        if split_down_action {
            self.split_active(Orientation::Vertical);
            urgent = true;
        }
        if window_drag {
            self.cancel_pointer = true;
            return Some(WindowAction::StartWindowDrag);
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
        // A modal dialog owns the keyboard (egui sees the event too and closes
        // the dialog on Escape); no shortcut may leak to the terminal behind it.
        if self.modal_open() {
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
        // The design's sidebar filter shortcut: Ctrl+F focuses the connection
        // filter. (Plain Ctrl chords otherwise belong to the terminal, D15.)
        if ctrl && !shift {
            if let Key::Character(text) = &event.logical_key {
                if text.eq_ignore_ascii_case("f") && self.sidebar_visible() {
                    if self.sidebar.page != SidebarPage::Connections {
                        self.sidebar.page = SidebarPage::Connections;
                    }
                    self.egui_ctx
                        .memory_mut(|memory| memory.request_focus(egui::Id::new("sidebar-filter")));
                    self.next_frame = Instant::now();
                    return;
                }
            }
        }
        if ctrl && shift {
            if let Key::Character(text) = &event.logical_key {
                if text.eq_ignore_ascii_case("p") {
                    self.palette = Some(PaletteState::new());
                    self.next_frame = Instant::now();
                    return;
                }
                if text.eq_ignore_ascii_case("b") {
                    self.sidebar.open = !self.sidebar.open;
                    self.next_frame = Instant::now();
                    return;
                }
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
        let src = &canvas.pixels()[src_start..src_start + width];
        let dst_row = &mut dst[dst_start..dst_start + width];
        // The canvas keeps RGB; the window buffer is BGRA (softbuffer + the egui
        // software renderer's ColorFieldOrder::Bgra). Swizzle on the way in.
        for (to, from) in dst_row.iter_mut().zip(src.iter()) {
            *to = [from[2], from[1], from[0], from[3]];
        }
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

/// The window buffer is BGRA (softbuffer + the egui software renderer is told
/// `ColorFieldOrder::Bgra`), so raw pixel fills need the channels in that order.
fn bgra(color: egui::Color32) -> [u8; 4] {
    [color.b(), color.g(), color.r(), 255]
}

/// Signed distance from a point to a rounded rectangle: negative inside.
fn round_rect_sd(px: f32, py: f32, rect: Rect, radius: f32) -> f32 {
    let hw = rect.width as f32 / 2.0;
    let hh = rect.height as f32 / 2.0;
    let r = radius.max(0.0).min(hw).min(hh);
    let qx = (px - (rect.x as f32 + hw)).abs() - (hw - r);
    let qy = (py - (rect.y as f32 + hh)).abs() - (hh - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

fn blend_pixel(dst: &mut [u8; 4], src: [u8; 4], coverage: f32) {
    let a = coverage.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    if a >= 1.0 {
        dst.copy_from_slice(&src);
        return;
    }
    for channel in 0..3 {
        dst[channel] = (dst[channel] as f32 * (1.0 - a) + src[channel] as f32 * a).round() as u8;
    }
    dst[3] = 255;
}

/// Restores the canvas colour in the four corner cut-outs outside a rounded rect
/// (used to round the rectangular terminal canvas into the island shape).
fn mask_round_rect_corners(
    dst: &mut [[u8; 4]],
    w: usize,
    h: usize,
    rect: Rect,
    radius: f32,
    color: [u8; 4],
) {
    let r = radius.ceil() as i32;
    if r <= 0 || rect.width <= 2 * r || rect.height <= 2 * r {
        return;
    }
    let corners = [
        (rect.x, rect.y),
        (rect.x + rect.width - r, rect.y),
        (rect.x, rect.y + rect.height - r),
        (rect.x + rect.width - r, rect.y + rect.height - r),
    ];
    for (cx, cy) in corners {
        for y in cy.max(0)..(cy + r).min(h as i32) {
            for x in cx.max(0)..(cx + r).min(w as i32) {
                let d = round_rect_sd(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
                // d <= 0 inside; coverage goes 0..1 across the boundary
                let cover = (d + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    blend_pixel(&mut dst[y as usize * w + x as usize], color, cover);
                }
            }
        }
    }
}

/// Anti-aliased rounded rectangle fill on the raw pixel buffer.
fn fill_round_rect(
    dst: &mut [[u8; 4]],
    dst_w: usize,
    dst_h: usize,
    rect: Rect,
    radius: f32,
    color: [u8; 4],
) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let x0 = (rect.x - 1).max(0) as usize;
    let y0 = (rect.y - 1).max(0) as usize;
    let x1 = ((rect.x + rect.width + 1).min(dst_w as i32)).max(0) as usize;
    let y1 = ((rect.y + rect.height + 1).min(dst_h as i32)).max(0) as usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let sd = round_rect_sd(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
            let coverage = 0.5 - sd;
            if coverage > 0.0 {
                blend_pixel(&mut dst[y * dst_w + x], color, coverage);
            }
        }
    }
}

/// Anti-aliased rounded outline that stays inside `rect` (the focus ring).
fn stroke_round_rect_inside(
    dst: &mut [[u8; 4]],
    dst_w: usize,
    dst_h: usize,
    rect: Rect,
    radius: f32,
    thickness: f32,
    color: [u8; 4],
) {
    if rect.width <= 0 || rect.height <= 0 || thickness <= 0.0 {
        return;
    }
    let x0 = rect.x.max(0) as usize;
    let y0 = rect.y.max(0) as usize;
    let x1 = ((rect.x + rect.width).min(dst_w as i32)).max(0) as usize;
    let y1 = ((rect.y + rect.height).min(dst_h as i32)).max(0) as usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let sd = round_rect_sd(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
            let outer = (0.5 - sd).clamp(0.0, 1.0);
            let inner = (sd + thickness + 0.5).clamp(0.0, 1.0);
            let coverage = outer * inner;
            if coverage > 0.0 {
                blend_pixel(&mut dst[y * dst_w + x], color, coverage);
            }
        }
    }
}

/// The little rounded handle in the middle of a split divider.
fn divider_grip(rect: Rect, orientation: Orientation, scale: f32) -> Rect {
    let short = rect.width.min(rect.height).max(1);
    let thickness = ((3.0 * scale).round() as i32).max(2).min(short);
    let length = ((44.0 * scale).round() as i32).min(match orientation {
        Orientation::Horizontal => rect.height,
        Orientation::Vertical => rect.width,
    });
    match orientation {
        Orientation::Horizontal => Rect {
            x: rect.x + (rect.width - thickness) / 2,
            y: rect.y + (rect.height - length) / 2,
            width: thickness,
            height: length,
        },
        Orientation::Vertical => Rect {
            x: rect.x + (rect.width - length) / 2,
            y: rect.y + (rect.height - thickness) / 2,
            width: length,
            height: thickness,
        },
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

fn phase_color(theme: &Theme, phase: &str) -> egui::Color32 {
    match phase.to_ascii_lowercase().as_str() {
        "running" => theme.success,
        "pending" | "containercreating" | "podinitializing" => theme.warning,
        "failed" | "error" | "crashloopbackoff" | "imagepullbackoff" => theme.danger,
        "succeeded" | "completed" => theme.accent,
        _ => theme.muted,
    }
}

/// One pod row in the log picker: phase dot, pod name, phase badge, container count.
fn pod_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    pod: &logs::PodSummary,
    selected: bool,
) -> egui::Response {
    use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 38.0), Sense::click());
    let hot = ui
        .ctx()
        .animate_bool_with_time(response.id.with("hover"), response.hovered(), 0.1);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(
            rect,
            CornerRadius::same(8),
            Theme::alpha(theme.accent, if theme.dark { 36 } else { 26 }),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.0_f32, theme.accent),
            egui::StrokeKind::Inside,
        );
    } else if hot > 0.0 {
        painter.rect_filled(
            rect,
            CornerRadius::same(8),
            Theme::alpha(theme.surface_hover, (hot * 255.0) as u8),
        );
    }
    let phase = phase_color(theme, &pod.phase);
    painter.circle_filled(Pos2::new(rect.left() + 15.0, rect.center().y), 3.5, phase);
    let name_clip = Rect::from_min_max(
        Pos2::new(rect.left() + 28.0, rect.top()),
        Pos2::new(rect.right() - 150.0, rect.bottom()),
    );
    painter.with_clip_rect(name_clip).text(
        Pos2::new(rect.left() + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        pod.name.as_str(),
        FontId::monospace(12.5),
        theme.text,
    );
    let mut right = rect.right() - 10.0;
    if !pod.phase.is_empty() {
        let galley = painter.layout_no_wrap(pod.phase.clone(), FontId::proportional(10.5), phase);
        let badge_w = galley.size().x + 16.0;
        let badge_rect = Rect::from_min_size(
            Pos2::new(right - badge_w, rect.center().y - 10.0),
            Vec2::new(badge_w, 20.0),
        );
        painter.rect_filled(badge_rect, CornerRadius::same(5), Theme::alpha(phase, 34));
        painter.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            pod.phase.as_str(),
            FontId::proportional(10.5),
            phase,
        );
        right = badge_rect.left() - 8.0;
    }
    if pod.containers.len() > 1 {
        painter.text(
            Pos2::new(right, rect.center().y),
            Align2::RIGHT_CENTER,
            format!("{} 容器", pod.containers.len()),
            FontId::proportional(10.5),
            theme.faint,
        );
    }
    if hot > 0.0 || selected {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

#[derive(Default)]
struct LogDialogActions {
    reload: Option<(usize, String)>,
    submit: bool,
    cancel: bool,
}

fn log_dialog_ui(
    ctx: &egui::Context,
    dialog: &mut LogDialog,
    connections: &[config::Connection],
    theme: &Theme,
) -> LogDialogActions {
    let mut actions = LogDialogActions::default();
    let (_, close) = dialog_shell(
        ctx,
        theme,
        "logs-modal",
        560.0,
        Icon::Logs,
        "日志面板",
        "选择 pod 并跟随它的日志；重建后继续",
        |ui| {
            eyebrow(ui, theme, "连接");
            ui.add_space(2.0);
            if connections.is_empty() {
                notice(
                    ui,
                    theme,
                    Icon::Info,
                    theme.muted,
                    "还没有连接。先用右上角的「导入」加入一个 kubeconfig。",
                );
            } else {
                ui.horizontal_wrapped(|ui| {
                    for (index, connection) in connections.iter().enumerate() {
                        let selected = dialog.connection_index == index;
                        let color = connection.file.color.as_deref().and_then(parse_color);
                        if chip(ui, theme, connection.file.name.as_str(), selected, color).clicked()
                            && !selected
                        {
                            dialog.connection_index = index;
                            dialog.namespace = default_log_namespace(connection);
                            dialog.pods.clear();
                            dialog.pod.clear();
                            dialog.container.clear();
                            dialog.error = None;
                            actions.reload = Some((index, dialog.namespace.clone()));
                        }
                    }
                });
            }
            ui.add_space(14.0);
            eyebrow(ui, theme, "namespace");
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                text_field(ui, theme, &mut dialog.namespace, "namespace", 380.0);
                let can_load = connections.get(dialog.connection_index).is_some();
                if button(ui, theme, "加载 pods", ButtonKind::Secondary, can_load).clicked() {
                    actions.reload =
                        Some((dialog.connection_index, dialog.namespace.trim().to_string()));
                }
            });
            ui.add_space(14.0);
            eyebrow(ui, theme, "POD");
            ui.add_space(2.0);
            if dialog.loading {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label(
                        egui::RichText::new("正在加载 pod 列表…")
                            .size(12.0)
                            .color(theme.muted),
                    );
                });
            } else if dialog.pods.is_empty() {
                notice(
                    ui,
                    theme,
                    Icon::Info,
                    theme.muted,
                    "还没有 pod。选好连接和 namespace 后点「加载 pods」。",
                );
            } else {
                text_field(ui, theme, &mut dialog.filter, "过滤 pod…", 560.0);
                ui.add_space(4.0);
                let filter = dialog.filter.to_ascii_lowercase();
                let matching: Vec<logs::PodSummary> = dialog
                    .pods
                    .iter()
                    .filter(|pod| {
                        filter.is_empty() || pod.name.to_ascii_lowercase().contains(&filter)
                    })
                    .cloned()
                    .collect();
                if matching.is_empty() {
                    notice(ui, theme, Icon::Info, theme.muted, "没有匹配的 pod。");
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("log-pods")
                        .max_height(190.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for pod in &matching {
                                if pod_row(ui, theme, pod, dialog.pod == pod.name).clicked() {
                                    dialog.pod = pod.name.clone();
                                }
                                ui.add_space(2.0);
                            }
                        });
                }
                let selected_containers = dialog
                    .pods
                    .iter()
                    .find(|pod| pod.name == dialog.pod)
                    .map(|pod| pod.containers.clone())
                    .unwrap_or_default();
                if !dialog.container.is_empty() && !selected_containers.contains(&dialog.container)
                {
                    dialog.container.clear();
                }
                if selected_containers.len() > 1 {
                    ui.add_space(8.0);
                    eyebrow(ui, theme, "容器");
                    ui.horizontal_wrapped(|ui| {
                        if chip(
                            ui,
                            theme,
                            "默认（第一个）",
                            dialog.container.is_empty(),
                            None,
                        )
                        .clicked()
                        {
                            dialog.container.clear();
                        }
                        for container in &selected_containers {
                            if chip(
                                ui,
                                theme,
                                container.as_str(),
                                dialog.container == *container,
                                None,
                            )
                            .clicked()
                            {
                                dialog.container = container.clone();
                            }
                        }
                    });
                } else if let Some(container) = selected_containers.first() {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(format!("容器：{container}"))
                            .size(11.0)
                            .color(theme.muted),
                    );
                }
            }
            if let Some(error) = dialog.error.clone() {
                ui.add_space(12.0);
                notice(ui, theme, Icon::Alert, theme.danger, &error);
            }
            dialog_rule(ui, theme);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Esc 取消")
                        .size(10.5)
                        .color(theme.faint),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_open = !dialog.pod.trim().is_empty() && !dialog.loading;
                    if button(ui, theme, "打开日志", ButtonKind::Primary, can_open).clicked() {
                        actions.submit = true;
                    }
                    if button(ui, theme, "取消", ButtonKind::Secondary, true).clicked() {
                        actions.cancel = true;
                    }
                });
            });
        },
    );
    actions.cancel |= close;
    actions
}

#[derive(Default)]
struct SettingsDialogActions {
    download: Option<String>,
    set_default: Option<String>,
    save: bool,
    close: bool,
}

/// A tab button for the settings dialog: a soft accent pill when selected.
fn tab_button(ui: &mut egui::Ui, theme: &Theme, label: &str, selected: bool) -> egui::Response {
    use egui::{Align2, CornerRadius, FontId, Sense, Vec2};
    let font = FontId::proportional(12.5);
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        font.clone(),
        if selected { theme.accent } else { theme.muted },
    );
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 28.0, 30.0), Sense::click());
    let hot = response.hovered();
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, CornerRadius::same(8), Theme::alpha(theme.accent, 44));
        painter.rect_stroke(
            rect,
            CornerRadius::same(8),
            egui::Stroke::new(1.0_f32, Theme::alpha(theme.accent, 130)),
            egui::StrokeKind::Inside,
        );
    } else if hot {
        painter.rect_filled(rect, CornerRadius::same(8), theme.surface_hover);
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        if selected {
            theme.accent
        } else if hot {
            theme.text
        } else {
            theme.muted
        },
    );
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn appearance_tab(ui: &mut egui::Ui, dialog: &mut SettingsDialog, theme: &Theme) {
    let schemes = crate::schemes::all();
    let gap = 10.0;
    let width = ui.available_width();
    let cell = (width - gap) / 2.0;
    let mut index = 0usize;
    while index < schemes.len() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for _ in 0..2 {
                if index >= schemes.len() {
                    break;
                }
                let scheme = &schemes[index];
                let selected = dialog.theme == scheme.id;
                if theme_card(ui, theme, cell, scheme, selected).clicked() {
                    dialog.theme = scheme.id.clone();
                }
                index += 1;
            }
        });
        ui.add_space(gap);
    }
    ui.add_space(2.0);
    ui.label(
        egui::RichText::new("界面颜色由终端配色派生；保存配置后重启生效")
            .size(11.0)
            .color(theme.faint),
    );
}

fn kubectl_tab(
    ui: &mut egui::Ui,
    dialog: &mut SettingsDialog,
    theme: &Theme,
    actions: &mut SettingsDialogActions,
) {
    eyebrow(ui, theme, "已安装的 kubectl");
    let configured_default = config::load_config().default_kubectl.clone();
    let installed = config::kubectl_versions();
    if installed.is_empty() {
        ui.add_space(4.0);
        notice(
            ui,
            theme,
            Icon::Info,
            theme.muted,
            "还没有安装 kubectl。在下面填一个版本号下载。",
        );
    } else {
        ui.add_space(4.0);
        for version in &installed {
            let is_default = configured_default.as_deref() == Some(version.as_str());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(version)
                        .monospace()
                        .size(13.0)
                        .color(theme.text),
                );
                if is_default {
                    badge(ui, theme, "默认", theme.success);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !is_default
                        && button(ui, theme, "设为默认", ButtonKind::Secondary, true).clicked()
                    {
                        actions.set_default = Some(version.clone());
                    }
                });
            });
            ui.add_space(2.0);
        }
    }
    ui.add_space(16.0);
    eyebrow(ui, theme, "下载新版本");
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        text_field(ui, theme, &mut dialog.version, "版本号，例如 1.34.2", 260.0);
        let can_download = !dialog.loading && !dialog.version.trim().is_empty();
        if button(
            ui,
            theme,
            if dialog.loading {
                "下载中…"
            } else {
                "下载"
            },
            ButtonKind::Primary,
            can_download,
        )
        .clicked()
        {
            actions.download = Some(dialog.version.trim().to_string());
        }
        if dialog.loading {
            ui.add(egui::Spinner::new().size(14.0));
        }
    });
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new("下载到 bin/kubectl/<version>；随后可将其设为默认")
            .size(11.0)
            .color(theme.faint),
    );
}

fn terminal_tab(ui: &mut egui::Ui, dialog: &mut SettingsDialog, theme: &Theme) {
    eyebrow(ui, theme, "终端字体");
    ui.add_space(2.0);
    let width = ui.available_width();
    text_field(ui, theme, &mut dialog.font, "留空使用内嵌字体", width);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if button(
            ui,
            theme,
            "使用内嵌字体",
            ButtonKind::Ghost,
            !dialog.font.is_empty(),
        )
        .clicked()
        {
            dialog.font.clear();
        }
        ui.label(
            egui::RichText::new("自定义字体文件路径；保存后重启生效")
                .size(11.0)
                .color(theme.faint),
        );
    });
    ui.add_space(16.0);
    eyebrow(ui, theme, "kubectl 下载镜像");
    ui.add_space(2.0);
    let width = ui.available_width();
    text_field(
        ui,
        theme,
        &mut dialog.mirror,
        "默认 https://dl.k8s.io",
        width,
    );
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new("可填一个内网镜像地址，留空即使用官方源")
            .size(11.0)
            .color(theme.faint),
    );
    ui.add_space(16.0);
    ui.label(
        egui::RichText::new(format!("配置目录  {}", config::data_dir().display()))
            .size(11.0)
            .color(theme.faint),
    );
}

fn settings_dialog_ui(
    ctx: &egui::Context,
    dialog: &mut SettingsDialog,
    theme: &Theme,
) -> SettingsDialogActions {
    let mut actions = SettingsDialogActions::default();
    let (_, close) = dialog_shell(
        ctx,
        theme,
        "settings-modal",
        520.0,
        Icon::Settings,
        "设置",
        "外观、kubectl 与终端",
        |ui| {
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (SettingsTab::Appearance, "外观"),
                    (SettingsTab::Kubectl, "kubectl"),
                    (SettingsTab::Terminal, "终端与网络"),
                ] {
                    if tab_button(ui, theme, label, dialog.tab == tab).clicked() {
                        dialog.tab = tab;
                    }
                }
            });
            ui.add_space(16.0);
            match dialog.tab {
                SettingsTab::Appearance => appearance_tab(ui, dialog, theme),
                SettingsTab::Kubectl => kubectl_tab(ui, dialog, theme, &mut actions),
                SettingsTab::Terminal => terminal_tab(ui, dialog, theme),
            }
            if let Some(message) = dialog.message.clone() {
                ui.add_space(12.0);
                notice(ui, theme, Icon::Check, theme.success, &message);
            }
            if let Some(error) = dialog.error.clone() {
                ui.add_space(12.0);
                notice(ui, theme, Icon::Alert, theme.danger, &error);
            }
            dialog_rule(ui, theme);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("写入 .kubeterm/config.toml")
                        .size(10.5)
                        .color(theme.faint),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if button(ui, theme, "保存配置", ButtonKind::Primary, true).clicked() {
                        actions.save = true;
                    }
                    if button(ui, theme, "关闭", ButtonKind::Secondary, true).clicked() {
                        actions.close = true;
                    }
                });
            });
        },
    );
    actions.close |= close;
    actions
}

fn kbd(ui: &mut egui::Ui, theme: &Theme, keys: &str) {
    use egui::{CornerRadius, FontId, Sense, Stroke, Vec2};
    let galley = ui
        .painter()
        .layout_no_wrap(keys.to_string(), FontId::monospace(11.0), theme.text);
    let size = Vec2::new(galley.size().x + 16.0, 22.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(5), theme.window_bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0_f32, theme.border_strong),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        theme.text,
    );
}

fn help_dialog_ui(ctx: &egui::Context, theme: &Theme) -> bool {
    let shortcuts: [(&str, &str); 14] = [
        ("Ctrl+Shift+P", "命令面板：搜索标签、连接与命令"),
        ("Ctrl+Shift+B", "显示 / 隐藏侧栏"),
        ("Ctrl+Shift+T", "新建本地标签"),
        ("Ctrl+Shift+W", "关闭当前标签"),
        ("Ctrl+Tab", "切换到下一个标签"),
        ("Ctrl+Shift+D / E", "左右分屏 / 上下分屏"),
        ("Ctrl+Shift+方向键", "移动焦点窗格"),
        ("Ctrl+Shift+Q", "关闭焦点窗格"),
        ("Ctrl+Shift+C / V", "复制选区 / 粘贴"),
        ("Shift+PageUp / PageDown", "翻看回滚历史"),
        ("双击 / 三击", "选中一个词 / 一整行"),
        ("拖动标签", "合并到别的窗口，或拖出新窗口"),
        ("拖动分隔线", "调整窗格大小"),
        ("滚轮", "滚动指针所在的窗格"),
    ];
    let (_, close) = dialog_shell(
        ctx,
        theme,
        "help-modal",
        560.0,
        Icon::Keyboard,
        "快捷键与手势",
        "常用操作一览",
        |ui| {
            egui::Grid::new("help-shortcuts")
                .num_columns(2)
                .spacing([18.0, 11.0])
                .show(ui, |ui| {
                    for (keys, what) in shortcuts {
                        kbd(ui, theme, keys);
                        ui.label(egui::RichText::new(what).size(12.5).color(theme.muted));
                        ui.end_row();
                    }
                });
            dialog_rule(ui, theme);
            ui.label(
                egui::RichText::new("Esc 关闭")
                    .size(10.5)
                    .color(theme.faint),
            );
        },
    );
    close
}

// ---------------------------------------------------------------------------
// Command palette (Ctrl+Shift+P)
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum PaletteAction {
    SwitchTab(usize),
    OpenConnection(usize),
    NewLocal,
    SplitHorizontal,
    SplitVertical,
    Settings,
    Import,
    Logs,
    Help,
    ToggleSidebar,
}

struct PaletteState {
    query: String,
    selected: usize,
    focus_pending: bool,
}

impl PaletteState {
    fn new() -> PaletteState {
        PaletteState {
            query: String::new(),
            selected: 0,
            focus_pending: true,
        }
    }
}

struct PaletteOutcome {
    action: Option<PaletteAction>,
    close: bool,
}

struct PaletteEntry {
    group: &'static str,
    title: String,
    subtitle: String,
    icon: Icon,
    color: egui::Color32,
    hint: &'static str,
    action: PaletteAction,
}

fn palette_entries(
    tabs: &[TabChip],
    connections: &[config::Connection],
    theme: &Theme,
) -> Vec<PaletteEntry> {
    let mut entries = Vec::new();
    let command =
        |title: &str, subtitle: &str, icon: Icon, hint: &'static str, action| PaletteEntry {
            group: "命令",
            title: title.to_string(),
            subtitle: subtitle.to_string(),
            icon,
            color: theme.accent,
            hint,
            action,
        };
    entries.push(command(
        "新建本地标签",
        "在当前窗口打开本地 BusyBox shell",
        Icon::Terminal,
        "Ctrl+Shift+T",
        PaletteAction::NewLocal,
    ));
    entries.push(command(
        "左右分屏",
        "当前窗格新增一个右侧窗格",
        Icon::SplitRight,
        "Ctrl+Shift+D",
        PaletteAction::SplitHorizontal,
    ));
    entries.push(command(
        "上下分屏",
        "当前窗格新增一个下方窗格",
        Icon::SplitDown,
        "Ctrl+Shift+E",
        PaletteAction::SplitVertical,
    ));
    entries.push(command(
        "导入 kubeconfig",
        "保存为本地连接，并在新标签中打开",
        Icon::Upload,
        "",
        PaletteAction::Import,
    ));
    entries.push(command(
        "日志面板",
        "选择 pod 并跟随它的日志",
        Icon::Logs,
        "",
        PaletteAction::Logs,
    ));
    entries.push(command(
        "设置",
        "外观、kubectl 与终端",
        Icon::Settings,
        "",
        PaletteAction::Settings,
    ));
    entries.push(command(
        "快捷键与手势",
        "常用操作一览",
        Icon::Keyboard,
        "",
        PaletteAction::Help,
    ));
    entries.push(command(
        "显示 / 隐藏侧栏",
        "在宽屏下给终端更多空间",
        Icon::Sidebar,
        "Ctrl+Shift+B",
        PaletteAction::ToggleSidebar,
    ));
    for (index, chip) in tabs.iter().enumerate() {
        entries.push(PaletteEntry {
            group: "标签",
            title: match &chip.namespace {
                Some(ns) => format!("{} · {ns}", chip.name),
                None => chip.name.clone(),
            },
            subtitle: "切换到该标签".to_string(),
            icon: chip.kind.icon(),
            color: chip.color.unwrap_or(theme.accent),
            hint: "切换",
            action: PaletteAction::SwitchTab(index),
        });
    }
    for (index, connection) in connections.iter().enumerate() {
        entries.push(PaletteEntry {
            group: "连接",
            title: connection.file.name.clone(),
            subtitle: connection_summary(connection),
            icon: Icon::Cluster,
            color: connection
                .file
                .color
                .as_deref()
                .and_then(parse_color)
                .unwrap_or(theme.accent),
            hint: "新标签",
            action: PaletteAction::OpenConnection(index),
        });
    }
    entries
}

/// The command palette: a search-led panel that switches tabs, opens connections
/// and runs every chrome action from the keyboard.
fn palette_ui(
    ctx: &egui::Context,
    state: &mut PaletteState,
    tabs: &[TabChip],
    connections: &[config::Connection],
    theme: &Theme,
) -> PaletteOutcome {
    use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Vec2};

    let mut outcome = PaletteOutcome {
        action: None,
        close: false,
    };
    let entries = palette_entries(tabs, connections, theme);

    let area = egui::Modal::default_area(egui::Id::new("palette-modal"))
        .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 84.0));
    let modal = egui::Modal::new(egui::Id::new("palette-modal"))
        .area(area)
        .backdrop_color(if theme.dark {
            egui::Color32::from_black_alpha(150)
        } else {
            egui::Color32::from_black_alpha(70)
        })
        .frame(
            egui::Frame::new()
                .fill(theme.surface)
                .stroke(egui::Stroke::new(1.0_f32, theme.border_strong))
                .corner_radius(CornerRadius::same(16))
                .shadow(theme.modal_shadow())
                .inner_margin(egui::Margin::same(0)),
        )
        .show(ctx, |ui| {
            ui.set_width(640.0);
            ui.add_space(6.0);
            let before = state.query.clone();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(14.0);
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                icons::paint(ui.painter(), icon_rect, theme.faint, Icon::Search);
                ui.add_space(5.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut state.query)
                        .hint_text(
                            egui::RichText::new("搜索标签、连接或命令…")
                                .size(15.0)
                                .color(theme.faint),
                        )
                        .font(FontId::proportional(15.0))
                        .desired_width(510.0)
                        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 12))),
                );
                if state.focus_pending {
                    response.request_focus();
                    state.focus_pending = false;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(12.0);
                    kbd(ui, theme, "Esc");
                });
            });
            ui.add_space(4.0);
            hairline(ui, theme);

            let q = state.query.trim().to_lowercase();
            let mut filtered: Vec<&PaletteEntry> = entries
                .iter()
                .filter(|entry| {
                    if q.is_empty() {
                        // The landing view stays short: common commands first; typing
                        // brings in tabs and connections as search results.
                        entry.group == "命令"
                    } else {
                        entry.title.to_lowercase().contains(&q)
                            || entry.subtitle.to_lowercase().contains(&q)
                            || entry.group.to_lowercase().contains(&q)
                    }
                })
                .collect();
            filtered.truncate(12);
            if state.query != before {
                state.selected = 0;
            }
            if state.selected >= filtered.len() {
                state.selected = filtered.len().saturating_sub(1);
            }

            let down =
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
            let up = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
            if down && !filtered.is_empty() {
                state.selected = (state.selected + 1) % filtered.len();
            }
            if up && !filtered.is_empty() {
                state.selected = (state.selected + filtered.len() - 1) % filtered.len();
            }
            let enter = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));

            ui.add_space(6.0);
            if filtered.is_empty() {
                ui.add_space(30.0);
                painter_center_text(ui, "没有匹配的命令", theme.muted);
                ui.add_space(30.0);
            } else {
                let mut last_group = "";
                for (index, entry) in filtered.iter().enumerate() {
                    if entry.group != last_group {
                        let (grect, _) =
                            ui.allocate_exact_size(Vec2::new(640.0, 26.0), Sense::hover());
                        ui.painter().text(
                            Pos2::new(grect.left() + 20.0, grect.center().y),
                            Align2::LEFT_CENTER,
                            entry.group,
                            FontId::proportional(10.5),
                            theme.faint,
                        );
                        last_group = entry.group;
                    }
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(640.0, 42.0), Sense::click());
                    let selected = index == state.selected;
                    let hot = response.hovered();
                    let painter = ui.painter();
                    if selected || hot {
                        let inner = rect.shrink2(Vec2::new(8.0, 2.0));
                        painter.rect_filled(
                            inner,
                            CornerRadius::same(8),
                            if selected {
                                Theme::alpha(theme.accent, if theme.dark { 34 } else { 26 })
                            } else {
                                Theme::alpha(theme.surface_hover, 210)
                            },
                        );
                        if selected {
                            painter.rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(inner.left(), inner.top() + 7.0),
                                    Vec2::new(2.5, inner.height() - 14.0),
                                ),
                                CornerRadius::same(2),
                                theme.accent,
                            );
                        }
                    }
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(rect.left() + 37.0, rect.center().y),
                        Vec2::splat(16.0),
                    );
                    icons::paint(painter, icon_rect, entry.color, entry.icon);
                    let title_rect = painter.text(
                        Pos2::new(rect.left() + 56.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        entry.title.as_str(),
                        FontId::proportional(13.0),
                        theme.text,
                    );
                    painter.text(
                        Pos2::new(title_rect.right() + 12.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        entry.subtitle.as_str(),
                        FontId::proportional(11.5),
                        theme.muted,
                    );
                    if !entry.hint.is_empty() {
                        painter.text(
                            Pos2::new(rect.right() - 18.0, rect.center().y),
                            Align2::RIGHT_CENTER,
                            entry.hint,
                            FontId::proportional(10.5),
                            theme.faint,
                        );
                    }
                    if hot {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if response.clicked() {
                        outcome.action = Some(entry.action.clone());
                    }
                }
                ui.add_space(8.0);
            }

            hairline(ui, theme);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.spacing_mut().item_spacing.x = 5.0;
                kbd(ui, theme, "↑↓");
                ui.label(egui::RichText::new("选择").size(10.5).color(theme.faint));
                ui.add_space(8.0);
                kbd(ui, theme, "↵");
                ui.label(egui::RichText::new("执行").size(10.5).color(theme.faint));
                ui.add_space(8.0);
                kbd(ui, theme, "Esc");
                ui.label(egui::RichText::new("关闭").size(10.5).color(theme.faint));
            });
            ui.add_space(10.0);

            if enter && outcome.action.is_none() {
                if let Some(entry) = filtered.get(state.selected) {
                    outcome.action = Some(entry.action.clone());
                }
            }
        });
    if modal.should_close() {
        outcome.close = true;
    }
    outcome
}

fn painter_center_text(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 20.0), egui::Sense::hover());
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(13.0),
        color,
    );
}

// ---------------------------------------------------------------------------
// Dialog kit
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
}

fn hairline(ui: &mut egui::Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(1.0), 1.0),
        egui::Sense::hover(),
    );
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        egui::Stroke::new(1.0_f32, theme.divider),
    );
}

fn dialog_rule(ui: &mut egui::Ui, theme: &Theme) {
    ui.add_space(14.0);
    hairline(ui, theme);
    ui.add_space(14.0);
}

fn eyebrow(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    ui.label(egui::RichText::new(text).size(11.0).color(theme.muted));
}

fn field_label(ui: &mut egui::Ui, theme: &Theme, label: &str, note: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(egui::RichText::new(label).size(12.0).color(theme.text));
        if !note.is_empty() {
            ui.label(egui::RichText::new(note).size(10.5).color(theme.faint));
        }
    });
}

fn text_field(
    ui: &mut egui::Ui,
    theme: &Theme,
    value: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(egui::RichText::new(hint).color(theme.faint))
            .desired_width(width)
            .margin(egui::Margin::symmetric(10, 7))
            .font(egui::FontId::proportional(13.0)),
    )
}

fn button(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    kind: ButtonKind,
    enabled: bool,
) -> egui::Response {
    use egui::{Align2, CornerRadius, FontId, Sense, Stroke, Vec2};
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), theme.text);
    let hpad = match kind {
        ButtonKind::Primary => 24.0,
        _ => 18.0,
    };
    let size = Vec2::new(galley.size().x + hpad * 2.0, 32.0);
    let (rect, response) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hot = enabled && response.hovered();
    let down = enabled && response.is_pointer_button_down_on();
    let painter = ui.painter();
    let radius = CornerRadius::same(8);
    match kind {
        ButtonKind::Primary => {
            let fill = if !enabled {
                Theme::alpha(theme.surface_hover, 130)
            } else if hot || down {
                theme.accent_hover
            } else {
                theme.accent
            };
            painter.rect_filled(rect, radius, fill);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                font,
                if enabled {
                    theme.on_accent
                } else {
                    theme.faint
                },
            );
        }
        ButtonKind::Secondary => {
            let fill = if !enabled {
                theme.surface
            } else if hot || down {
                theme.surface_active
            } else {
                theme.surface_hover
            };
            painter.rect_filled(rect, radius, fill);
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(
                    1.0_f32,
                    if hot {
                        theme.border_strong
                    } else {
                        theme.border
                    },
                ),
                egui::StrokeKind::Inside,
            );
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                font,
                if enabled { theme.text } else { theme.faint },
            );
        }
        ButtonKind::Ghost => {
            if hot || down {
                painter.rect_filled(rect, radius, theme.surface_hover);
            }
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                font,
                if enabled { theme.muted } else { theme.faint },
            );
        }
    }
    if enabled && hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// A pill-shaped selectable chip (used for connections, containers, ...).
fn chip(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    selected: bool,
    dot: Option<egui::Color32>,
) -> egui::Response {
    use egui::{Align2, CornerRadius, FontId, Sense, Stroke, Vec2};
    let font = FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), theme.text);
    let dot_w = if dot.is_some() { 12.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + dot_w + 24.0, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hot = response.hovered();
    let painter = ui.painter();
    let radius = CornerRadius::same(13);
    if selected {
        painter.rect_filled(rect, radius, theme.accent);
    } else if hot {
        painter.rect_filled(rect, radius, theme.surface_hover);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, theme.border_strong),
            egui::StrokeKind::Inside,
        );
    } else {
        painter.rect_filled(rect, radius, theme.window_bg);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, theme.border),
            egui::StrokeKind::Inside,
        );
    }
    let fg = if selected {
        theme.on_accent
    } else if hot {
        theme.text
    } else {
        theme.muted
    };
    let mut tx = rect.left() + 12.0;
    if let Some(dot) = dot {
        painter.circle_filled(egui::Pos2::new(tx + 3.0, rect.center().y), 3.0, dot);
        tx += 12.0;
    }
    painter.text(
        egui::Pos2::new(tx + galley.size().x / 2.0, rect.center().y),
        Align2::CENTER_CENTER,
        label,
        font,
        fg,
    );
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// A soft tinted message block with an icon (success / error / hint).
fn notice(ui: &mut egui::Ui, theme: &Theme, icon: Icon, color: egui::Color32, text: &str) {
    use egui::{CornerRadius, Margin, Stroke};
    egui::Frame::new()
        .fill(Theme::alpha(color, if theme.dark { 26 } else { 20 }))
        .stroke(Stroke::new(1.0_f32, Theme::alpha(color, 80)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
                icons::paint(ui.painter(), rect, color, icon);
                ui.add(
                    egui::Label::new(egui::RichText::new(text).size(12.0).color(theme.text)).wrap(),
                );
            });
        });
}

/// A small rounded status badge.
fn badge(ui: &mut egui::Ui, _theme: &Theme, text: &str, color: egui::Color32) -> egui::Response {
    use egui::{Align2, CornerRadius, FontId, Sense, Vec2};
    let font = FontId::proportional(10.5);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), color);
    let size = Vec2::new(galley.size().x + 16.0, 20.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(5), Theme::alpha(color, 34));
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, color);
    response
}

/// The modal shell: dimmed backdrop, lifted card, icon tile header with a close
/// button, a hairline, then the dialog body. Returns (body value, close requested).
fn dialog_shell<T>(
    ctx: &egui::Context,
    theme: &Theme,
    id: &str,
    width: f32,
    icon: Icon,
    title: &str,
    subtitle: &str,
    add_contents: impl FnOnce(&mut egui::Ui) -> T,
) -> (T, bool) {
    use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Vec2};
    let modal = egui::Modal::new(egui::Id::new(id))
        .backdrop_color(if theme.dark {
            egui::Color32::from_black_alpha(140)
        } else {
            egui::Color32::from_black_alpha(70)
        })
        .frame(
            egui::Frame::new()
                .fill(theme.surface)
                .stroke(egui::Stroke::new(1.0_f32, theme.border_strong))
                .corner_radius(CornerRadius::same(14))
                .shadow(theme.modal_shadow())
                .inner_margin(egui::Margin::symmetric(24, 20)),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            let (header, _) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::hover());
            let painter = ui.painter().clone();
            let tile = Rect::from_min_size(header.min + Vec2::new(0.0, 4.0), Vec2::splat(36.0));
            painter.rect_filled(tile, CornerRadius::same(10), theme.accent_soft);
            icons::paint(&painter, tile.shrink(9.0), theme.accent, icon);
            let text_x = tile.right() + 12.0;
            painter.text(
                Pos2::new(text_x, header.top() + 14.0),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(18.0),
                theme.text,
            );
            painter.text(
                Pos2::new(text_x, header.top() + 34.0),
                Align2::LEFT_CENTER,
                subtitle,
                FontId::proportional(11.5),
                theme.muted,
            );
            let close_rect = Rect::from_center_size(
                Pos2::new(header.right() - 15.0, header.top() + 19.0),
                Vec2::splat(30.0),
            );
            let close = ui.interact(
                close_rect,
                egui::Id::new((id, "dialog-close")),
                Sense::click(),
            );
            let close_hot =
                ui.ctx()
                    .animate_bool_with_time(close.id.with("hover"), close.hovered(), 0.1);
            if close_hot > 0.0 {
                painter.rect_filled(
                    close_rect,
                    CornerRadius::same(8),
                    Theme::alpha(theme.surface_hover, (close_hot * 255.0) as u8),
                );
            }
            icons::paint(
                &painter,
                Rect::from_center_size(close_rect.center(), Vec2::splat(13.0)),
                color_mix(theme.muted, theme.text, close_hot),
                Icon::Close,
            );
            let close = close.on_hover_text("关闭 (Esc)");
            let close_clicked = close.clicked();
            ui.add_space(10.0);
            hairline(ui, theme);
            ui.add_space(16.0);
            let inner = add_contents(ui);
            (inner, close_clicked)
        });
    let should_close = modal.should_close();
    let (inner, close_clicked) = modal.inner;
    (inner, close_clicked || should_close)
}

/// A tappable card: icon tile, title, subtitle, trailing hint + chevron.
fn action_card(
    ui: &mut egui::Ui,
    theme: &Theme,
    icon: Icon,
    icon_color: egui::Color32,
    title: &str,
    subtitle: &str,
    trailing: &str,
) -> egui::Response {
    use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 54.0), Sense::click());
    let hot = ui
        .ctx()
        .animate_bool_with_time(response.id.with("hover"), response.hovered(), 0.1);
    let painter = ui.painter();
    let fill = color_mix(theme.window_bg, theme.surface_hover, hot);
    painter.rect_filled(rect, CornerRadius::same(10), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0_f32, color_mix(theme.border, theme.border_strong, hot)),
        egui::StrokeKind::Inside,
    );
    let tile = Rect::from_center_size(
        Pos2::new(rect.left() + 29.0, rect.center().y),
        Vec2::splat(30.0),
    );
    painter.rect_filled(tile, CornerRadius::same(8), Theme::alpha(icon_color, 34));
    icons::paint(painter, tile.shrink(8.0), icon_color, icon);
    let tx = tile.right() + 12.0;
    painter.text(
        Pos2::new(tx, rect.center().y - 8.5),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.5),
        theme.text,
    );
    painter.text(
        Pos2::new(tx, rect.center().y + 10.5),
        Align2::LEFT_CENTER,
        subtitle,
        FontId::proportional(11.0),
        theme.muted,
    );
    let trail = painter.text(
        Pos2::new(rect.right() - 14.0, rect.center().y),
        Align2::RIGHT_CENTER,
        trailing,
        FontId::proportional(11.0),
        theme.faint,
    );
    icons::paint(
        painter,
        Rect::from_center_size(
            Pos2::new(trail.left() - 8.0, rect.center().y),
            Vec2::splat(11.0),
        ),
        color_mix(theme.faint, theme.text, hot),
        Icon::ChevronRight,
    );
    if hot > 0.0 {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// A theme swatch card for the appearance page: mini terminal + name + state.
fn theme_card(
    ui: &mut egui::Ui,
    theme: &Theme,
    width: f32,
    scheme: &crate::schemes::Scheme,
    selected: bool,
) -> egui::Response {
    use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 52.0), Sense::click());
    let hot = ui
        .ctx()
        .animate_bool_with_time(response.id.with("hover"), response.hovered(), 0.1);
    let painter = ui.painter();
    let fill = if selected {
        Theme::alpha(theme.accent, if theme.dark { 34 } else { 26 })
    } else {
        color_mix(theme.window_bg, theme.surface_hover, hot)
    };
    painter.rect_filled(rect, CornerRadius::same(10), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(
            if selected { 1.5_f32 } else { 1.0_f32 },
            if selected {
                theme.accent
            } else {
                color_mix(theme.border, theme.border_strong, hot)
            },
        ),
        egui::StrokeKind::Inside,
    );
    let swatch = Rect::from_center_size(
        Pos2::new(rect.left() + 28.0, rect.center().y),
        Vec2::splat(30.0),
    );
    let bg = egui::Color32::from_rgb(
        scheme.background[0],
        scheme.background[1],
        scheme.background[2],
    );
    let fg = egui::Color32::from_rgb(
        scheme.foreground[0],
        scheme.foreground[1],
        scheme.foreground[2],
    );
    painter.rect_filled(swatch, CornerRadius::same(6), bg);
    painter.rect_stroke(
        swatch,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, Theme::alpha(fg, 70)),
        egui::StrokeKind::Inside,
    );
    painter.text(
        swatch.center(),
        Align2::CENTER_CENTER,
        ">_",
        FontId::monospace(11.0),
        fg,
    );
    let tx = swatch.right() + 11.0;
    painter.text(
        Pos2::new(tx, rect.center().y - 7.5),
        Align2::LEFT_CENTER,
        scheme.name.as_str(),
        FontId::proportional(12.5),
        theme.text,
    );
    painter.text(
        Pos2::new(tx, rect.center().y + 9.5),
        Align2::LEFT_CENTER,
        if scheme.is_dark() { "深色" } else { "浅色" },
        FontId::proportional(10.5),
        theme.faint,
    );
    if selected {
        let mark = Pos2::new(rect.right() - 20.0, rect.center().y);
        painter.circle_filled(mark, 8.0, theme.accent);
        icons::paint(
            painter,
            Rect::from_center_size(mark, Vec2::splat(11.0)),
            theme.on_accent,
            Icon::Check,
        );
    }
    if hot > 0.0 {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn connection_summary(connection: &config::Connection) -> String {
    let (context, namespace) = config::kubeconfig_context_namespace(connection);
    let mut parts = Vec::new();
    if let Some(context) = context {
        parts.push(format!("ctx {context}"));
    }
    if let Some(namespace) = namespace {
        parts.push(format!("ns {namespace}"));
    }
    if let Some(kubectl) = &connection.file.kubectl {
        parts.push(format!("kubectl {kubectl}"));
    }
    if parts.is_empty() {
        "kubeconfig 连接".to_string()
    } else {
        parts.join(" · ")
    }
}

// ---------------------------------------------------------------------------
// The dialogs
// ---------------------------------------------------------------------------

#[derive(Default)]
struct NewTabActions {
    choice: Option<Option<usize>>,
    cancel: bool,
    open_import: bool,
}

fn new_tab_dialog(
    ctx: &egui::Context,
    connections: &[config::Connection],
    theme: &Theme,
) -> NewTabActions {
    let mut actions = NewTabActions::default();
    let (_, close) = dialog_shell(
        ctx,
        theme,
        "new-tab-modal",
        460.0,
        Icon::Plus,
        "新建标签",
        "在本窗口打开一个新的会话",
        |ui| {
            if action_card(
                ui,
                theme,
                Icon::Terminal,
                theme.accent,
                "本地终端",
                "BusyBox shell · 本机环境，不连接集群",
                "打开",
            )
            .clicked()
            {
                actions.choice = Some(None);
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("集群连接")
                        .size(11.0)
                        .color(theme.muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("{}", connections.len()))
                            .size(10.5)
                            .color(theme.faint),
                    );
                });
            });
            ui.add_space(2.0);
            if connections.is_empty() {
                notice(
                    ui,
                    theme,
                    Icon::Info,
                    theme.muted,
                    "还没有连接。导入一个 kubeconfig 就可以在这里打开集群会话。",
                );
                ui.add_space(8.0);
                if button(ui, theme, "导入 kubeconfig", ButtonKind::Primary, true).clicked() {
                    actions.open_import = true;
                    actions.cancel = true;
                }
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("new-tab-connections")
                    .max_height(250.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (index, connection) in connections.iter().enumerate() {
                            let color = connection
                                .file
                                .color
                                .as_deref()
                                .and_then(parse_color)
                                .unwrap_or(theme.accent);
                            let subtitle = connection_summary(connection);
                            if action_card(
                                ui,
                                theme,
                                Icon::Cluster,
                                color,
                                &connection.file.name,
                                &subtitle,
                                "打开",
                            )
                            .clicked()
                            {
                                actions.choice = Some(Some(index));
                            }
                            ui.add_space(6.0);
                        }
                    });
            }
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("Esc 关闭")
                    .size(10.5)
                    .color(theme.faint),
            );
        },
    );
    actions.cancel |= close;
    actions
}

#[derive(Default)]
struct ImportDialogActions {
    submit: bool,
    cancel: bool,
}

fn import_dialog_ui(
    ctx: &egui::Context,
    dialog: &mut ImportDialog,
    theme: &Theme,
) -> ImportDialogActions {
    let mut actions = ImportDialogActions::default();
    let (_, close) = dialog_shell(
        ctx,
        theme,
        "import-modal",
        540.0,
        Icon::Upload,
        "导入 kubeconfig",
        "保存为本地连接，并在新标签中打开",
        |ui| {
            let gap = 14.0;
            let col = (540.0 - gap) / 2.0;
            egui::Grid::new("import-form")
                .num_columns(2)
                .spacing([gap, 12.0])
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(col);
                        field_label(ui, theme, "名称", "显示在标签上");
                        text_field(ui, theme, &mut dialog.name, "例如：生产 A", col);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(col);
                        field_label(ui, theme, "kubeconfig 文件路径", "");
                        text_field(
                            ui,
                            theme,
                            &mut dialog.path,
                            "C:\\Users\\you\\.kube\\config",
                            col,
                        );
                    });
                    ui.end_row();

                    ui.vertical(|ui| {
                        ui.set_width(col);
                        field_label(ui, theme, "context", "可选");
                        text_field(
                            ui,
                            theme,
                            &mut dialog.context,
                            "留空 = kubeconfig 当前 context",
                            col,
                        );
                    });
                    ui.vertical(|ui| {
                        ui.set_width(col);
                        field_label(ui, theme, "namespace", "可选");
                        text_field(
                            ui,
                            theme,
                            &mut dialog.namespace,
                            "留空 = kubeconfig 自带",
                            col,
                        );
                    });
                    ui.end_row();

                    ui.vertical(|ui| {
                        ui.set_width(col);
                        field_label(ui, theme, "kubectl 版本", "可选");
                        text_field(
                            ui,
                            theme,
                            &mut dialog.kubectl,
                            "如 1.34；留空 = 全局默认",
                            col,
                        );
                    });
                    ui.vertical(|ui| {
                        ui.set_width(col);
                        field_label(ui, theme, "标签颜色", "可选");
                        text_field(ui, theme, &mut dialog.color, "#ff8800 或 red", col);
                    });
                    ui.end_row();
                });
            if let Some(error) = dialog.error.clone() {
                ui.add_space(12.0);
                notice(ui, theme, Icon::Alert, theme.danger, &error);
            }
            dialog_rule(ui, theme);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Esc 取消")
                        .size(10.5)
                        .color(theme.faint),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = !dialog.name.trim().is_empty() && !dialog.path.trim().is_empty();
                    if button(ui, theme, "导入并打开", ButtonKind::Primary, ready).clicked() {
                        actions.submit = true;
                    }
                    if button(ui, theme, "取消", ButtonKind::Secondary, true).clicked() {
                        actions.cancel = true;
                    }
                });
            });
        },
    );
    actions.cancel |= close;
    actions
}

fn resize_direction_from_edges(
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
) -> Option<winit::window::ResizeDirection> {
    use winit::window::ResizeDirection;
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, _, _, _) => ResizeDirection::West,
        (_, true, _, _) => ResizeDirection::East,
        (_, _, true, _) => ResizeDirection::North,
        (_, _, _, true) => ResizeDirection::South,
        _ => return None,
    })
}

fn resize_cursor(direction: winit::window::ResizeDirection) -> egui::CursorIcon {
    use winit::window::ResizeDirection as R;
    match direction {
        R::North | R::South => egui::CursorIcon::ResizeVertical,
        R::East | R::West => egui::CursorIcon::ResizeHorizontal,
        R::NorthEast | R::SouthWest => egui::CursorIcon::ResizeNeSw,
        R::NorthWest | R::SouthEast => egui::CursorIcon::ResizeNwSe,
    }
}

/// Blend two colours: t=0 is `a`, t=1 is `b` (used for hover fades).
fn color_mix(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    egui::Color32::from_rgba_unmultiplied(
        f(a.r(), b.r()),
        f(a.g(), b.g()),
        f(a.b(), b.b()),
        f(a.a(), b.a()),
    )
}

/// What the top chrome asked for this frame; the paint pass applies it afterwards.
#[derive(Default)]
struct ChromeActions {
    window_minimize: bool,
    window_maximize: bool,
    window_close: bool,
    window_drag: bool,
    open_palette: bool,
    toggle_sidebar: bool,
    switched: Option<usize>,
    drag_start: Option<(u64, String, (f32, f32))>,
    close_tab: Option<usize>,
    open_new_tab: bool,
    split_right: bool,
    split_down: bool,
}

/// Draw the integrated window chrome (40px) and the workbench tab row (36px).
/// The chrome spans the whole window; the tab row starts to the right of the
/// sidebar. Caption buttons are flush at the top-right, themed like the rest.
fn paint_chrome(
    ui: &mut egui::Ui,
    chips: &[TabChip],
    active: usize,
    theme: &Theme,
    maximized: bool,
    sidebar_open: bool,
    sidebar_total: f32,
) -> ChromeActions {
    use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Vec2};

    let mut actions = ChromeActions::default();
    let width = ui.ctx().content_rect().width().max(1.0);
    let (_screen, _) = ui.allocate_exact_size(Vec2::new(width, BAR_HEIGHT), Sense::hover());
    let painter = ui.painter().clone();
    let mid = CHROME_HEIGHT / 2.0;

    // ---- title bar (36px, canvas tone) ---------------------------------------
    let chrome = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, CHROME_HEIGHT));
    painter.rect_filled(chrome, 0.0, theme.window_bg);

    // brand: 16px app icon + kubeterm + version
    let logo = Rect::from_center_size(Pos2::new(16.0 + 8.0, mid), Vec2::splat(16.0));
    icons::paint_logo(&painter, logo, theme.accent, theme.on_accent);
    let word = painter.text(
        Pos2::new(logo.right() + 8.0, mid),
        Align2::LEFT_CENTER,
        "kubeterm",
        FontId::proportional(13.5),
        theme.text,
    );
    painter.text(
        Pos2::new(word.right() + 6.0, mid + 0.5),
        Align2::LEFT_CENTER,
        format!("v{}", env!("CARGO_PKG_VERSION")),
        FontId::proportional(11.5),
        theme.faint,
    );

    // caption buttons flush against the top-right corner
    let cap_w = 46.0_f32;
    let cap_x = width - 3.0 * cap_w;
    let cap_icons: [(Icon, &str); 3] = [
        (Icon::Minimize, "最小化"),
        (
            if maximized {
                Icon::Restore
            } else {
                Icon::Maximize
            },
            if maximized { "还原" } else { "最大化" },
        ),
        (Icon::Close, "关闭"),
    ];
    for (i, (icon, tip)) in cap_icons.iter().enumerate() {
        let rect = Rect::from_min_size(
            Pos2::new(cap_x + i as f32 * cap_w, 0.0),
            Vec2::new(cap_w, CHROME_HEIGHT),
        );
        let id = egui::Id::new(("caption", i));
        let response = ui.interact(rect, id, Sense::click());
        let hover = ui
            .ctx()
            .animate_bool_with_time(id.with("hover"), response.hovered(), 0.1);
        if hover > 0.0 {
            let fill = if i == 2 {
                Theme::alpha(theme.danger, (hover * 255.0) as u8)
            } else {
                Theme::alpha(theme.surface_hover, (hover * 255.0) as u8)
            };
            painter.rect_filled(rect, 0.0, fill);
        }
        let fg = if i == 2 && hover > 0.0 {
            egui::Color32::WHITE
        } else {
            color_mix(theme.muted, theme.text, hover)
        };
        icons::paint(
            &painter,
            Rect::from_center_size(rect.center(), Vec2::splat(12.0)),
            fg,
            *icon,
        );
        if response.on_hover_text(*tip).clicked() {
            if i == 0 {
                actions.window_minimize = true;
            } else if i == 1 {
                actions.window_maximize = true;
            } else {
                actions.window_close = true;
            }
        }
    }

    // Four layout toggles, then a 12px spacer before the caption buttons.
    let toggle_size = 24.0_f32;
    let toggle_gap = 2.0_f32;
    let group_w = 4.0 * toggle_size + 3.0 * toggle_gap;
    let group_left = cap_x - 12.0 - group_w;
    let toggles: [(Icon, &str, u8, bool); 4] = [
        (
            Icon::Sidebar,
            "显示 / 隐藏侧栏 (Ctrl+Shift+B)",
            0,
            sidebar_open,
        ),
        (Icon::SplitRight, "左右分屏 (Ctrl+Shift+D)", 1, false),
        (Icon::SplitDown, "上下分屏 (Ctrl+Shift+E)", 2, false),
        (Icon::Search, "命令面板 (Ctrl+Shift+P)", 3, false),
    ];
    for (i, (icon, tip, kind, is_on)) in toggles.iter().enumerate() {
        let rect = Rect::from_min_size(
            Pos2::new(
                group_left + i as f32 * (toggle_size + toggle_gap),
                mid - toggle_size / 2.0,
            ),
            Vec2::splat(toggle_size),
        );
        let id = egui::Id::new(("layout-toggle", kind));
        let response = ui.interact(rect, id, Sense::click());
        let hover = ui
            .ctx()
            .animate_bool_with_time(id.with("hover"), response.hovered(), 0.1);
        if hover > 0.0 {
            painter.rect_filled(
                rect,
                CornerRadius::same(6),
                Theme::alpha(theme.surface_hover, (hover * 255.0) as u8),
            );
        }
        icons::paint(
            &painter,
            Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
            color_mix(
                if *is_on { theme.accent } else { theme.muted },
                theme.text,
                hover,
            ),
            *icon,
        );
        if response.on_hover_text(*tip).clicked() {
            match kind {
                0 => actions.toggle_sidebar = true,
                1 => actions.split_right = true,
                2 => actions.split_down = true,
                _ => actions.open_palette = true,
            }
        }
    }

    // ---- tab row at the top of the terminal island ---------------------------
    let row = Rect::from_min_size(
        Pos2::new(sidebar_total, CHROME_HEIGHT + GUTTER),
        Vec2::new(
            (width - sidebar_total - WINDOW_PAD).max(1.0),
            TAB_ROW_HEIGHT,
        ),
    );
    painter.rect_filled(
        row,
        CornerRadius {
            nw: ISLAND_RADIUS,
            ne: ISLAND_RADIUS,
            sw: 0,
            se: 0,
        },
        theme.terminal_bg,
    );
    painter.hline(
        row.x_range(),
        row.bottom() - 0.5,
        egui::Stroke::new(1.0_f32, theme.divider),
    );

    // Right-hand controls are right-aligned: +, split, ... menu.
    let ctrl_w = 28.0_f32;
    let ctrl_gap = 4.0_f32;
    let ctrl_right = row.right() - 8.0;
    let ctrl_left = ctrl_right - (3.0 * ctrl_w + 2.0 * ctrl_gap);
    let bound = ctrl_left - 6.0;

    let text_font = FontId::proportional(13.0);
    let ns_font = FontId::proportional(11.5);
    let mut x = row.left() + 6.0;
    for (index, chip) in chips.iter().enumerate() {
        let name_galley = painter.layout_no_wrap(chip.name.clone(), text_font.clone(), theme.text);
        let ns_galley = chip
            .namespace
            .as_ref()
            .map(|ns| painter.layout_no_wrap(format!("· {ns}"), ns_font.clone(), theme.muted));
        let ns_w = ns_galley.as_ref().map(|g| g.size().x + 6.0).unwrap_or(0.0);
        let content_w = 10.0 + 14.0 + 7.0 + name_galley.size().x + ns_w + 10.0 + 22.0;
        let tab_w = content_w.min(250.0).max(84.0);
        if x + tab_w > bound {
            break;
        }
        let rect = Rect::from_min_size(Pos2::new(x, row.top()), Vec2::new(tab_w, TAB_ROW_HEIGHT));
        let response = ui.interact(
            rect,
            egui::Id::new(("tab", chip.id)),
            Sense::click_and_drag(),
        );
        let is_active = index == active;
        let hover = ui.ctx().animate_bool_with_time(
            egui::Id::new(("tab-hover", chip.id)),
            response.hovered(),
            0.12,
        );
        // subtle vertical separator between tabs (behind the active fill)
        if index > 0 {
            painter.vline(
                rect.left() - 1.0,
                egui::Rangef::new(rect.top() + 10.0, rect.bottom() - 10.0),
                egui::Stroke::new(1.0_f32, theme.divider),
            );
        }
        if is_active {
            // bg_selected + 2px accent_primary bar spanning the tab width
            painter.rect_filled(rect, 0.0, theme.tab_active);
            painter.rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(rect.width(), 2.0)),
                0.0,
                theme.accent,
            );
        } else if hover > 0.0 {
            painter.rect_filled(
                rect,
                0.0,
                Theme::alpha(theme.tab_hover, (hover * 255.0) as u8),
            );
        }

        let tab_color = chip.color.unwrap_or(theme.accent);
        let tint = if is_active { 1.0 } else { 0.72 + 0.28 * hover };
        icons::paint(
            &painter,
            Rect::from_center_size(
                Pos2::new(rect.left() + 10.0 + 7.0, rect.center().y + 0.5),
                Vec2::splat(14.0),
            ),
            tab_color.gamma_multiply(tint),
            chip.kind.icon(),
        );

        let name_color = if is_active {
            theme.text
        } else {
            color_mix(theme.muted, theme.text, hover)
        };
        let name_x = rect.left() + 31.0;
        let name_w = name_galley.size().x;
        painter
            .with_clip_rect(Rect::from_min_max(
                Pos2::new(name_x, rect.top()),
                Pos2::new(rect.right() - 24.0, rect.bottom()),
            ))
            .galley(
                Pos2::new(name_x, rect.center().y - name_galley.size().y / 2.0),
                name_galley.clone(),
                name_color,
            );
        if let Some(galley) = ns_galley {
            let ns_x = name_x + name_w + 6.0;
            painter
                .with_clip_rect(Rect::from_min_max(
                    Pos2::new(ns_x, rect.top()),
                    Pos2::new(rect.right() - 22.0, rect.bottom()),
                ))
                .galley(
                    Pos2::new(ns_x, rect.center().y - galley.size().y / 2.0),
                    galley,
                    theme.muted,
                );
        }

        let close_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 14.0, rect.center().y),
            Vec2::new(20.0, 20.0),
        );
        let close_response = ui.interact(
            close_rect,
            egui::Id::new(("tab-close", chip.id)),
            Sense::click(),
        );
        let visible = if is_active { 1.0 } else { hover };
        if visible > 0.02 {
            if close_response.hovered() {
                painter.circle_filled(close_rect.center(), 8.0, theme.tab_close_hot);
            }
            icons::paint(
                &painter,
                Rect::from_center_size(close_rect.center(), Vec2::splat(10.0)),
                Theme::alpha(
                    if close_response.hovered() {
                        theme.text
                    } else {
                        theme.muted
                    },
                    (visible * 255.0) as u8,
                ),
                Icon::Close,
            );
        }
        if close_response.clicked() && (is_active || response.hovered()) {
            actions.close_tab = Some(index);
        } else if response.clicked() {
            actions.switched = Some(index);
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            let local = response
                .interact_pointer_pos()
                .map(|pos| (pos.x, pos.y))
                .unwrap_or((0.0, 0.0));
            let title = match &chip.namespace {
                Some(ns) => format!("{} · {ns}", chip.name),
                None => chip.name.clone(),
            };
            actions.drag_start = Some((chip.id, title, local));
        }
        x += tab_w + 6.0;
    }

    // right-hand tab-row controls: + / split / ... menu
    for i in 0..3usize {
        let rect = Rect::from_center_size(
            Pos2::new(
                ctrl_left + i as f32 * (ctrl_w + ctrl_gap) + ctrl_w / 2.0,
                row.center().y,
            ),
            Vec2::splat(ctrl_w),
        );
        let id = egui::Id::new(("tabctrl", i));
        let response = ui.interact(rect, id, Sense::click());
        let hover = ui
            .ctx()
            .animate_bool_with_time(id.with("hover"), response.hovered(), 0.1);
        if hover > 0.0 {
            painter.rect_filled(
                rect,
                CornerRadius::same(6),
                Theme::alpha(theme.surface_hover, (hover * 255.0) as u8),
            );
        }
        let fg = color_mix(theme.muted, theme.text, hover);
        if i == 2 {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "…",
                FontId::proportional(15.0),
                fg,
            );
        } else {
            icons::paint(
                &painter,
                Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
                fg,
                if i == 0 { Icon::Plus } else { Icon::SplitRight },
            );
        }
        if response
            .on_hover_text(match i {
                0 => "新建标签 (Ctrl+Shift+T)",
                1 => "左右分屏 (Ctrl+Shift+D)",
                _ => "更多命令 (Ctrl+Shift+P)",
            })
            .clicked()
        {
            match i {
                0 => actions.open_new_tab = true,
                1 => actions.split_right = true,
                _ => actions.open_palette = true,
            }
        }
    }

    // Island outline: rounded top corners (tab row fill) and a hairline around the
    // whole terminal island, drawn after its content so it stays visible.
    let island_rect = Rect::from_min_max(
        row.min,
        Pos2::new(
            row.max.x,
            ui.ctx().content_rect().height() - WINDOW_PAD - STATUS_HEIGHT - GUTTER,
        ),
    );
    painter.rect_stroke(
        island_rect,
        CornerRadius::same(ISLAND_RADIUS),
        egui::Stroke::new(1.0_f32, theme.border),
        egui::StrokeKind::Inside,
    );

    // ---- window drag zones (complements of the controls) --------------------
    let mut zones = Vec::new();
    if group_left > 12.0 {
        zones.push(Rect::from_min_max(
            Pos2::new(0.0, 0.0),
            Pos2::new(group_left - 6.0, CHROME_HEIGHT),
        ));
    }
    if x + 8.0 < ctrl_left {
        zones.push(Rect::from_min_max(
            Pos2::new(x + 2.0, row.top()),
            Pos2::new(ctrl_left, row.bottom()),
        ));
    }
    for (i, zone) in zones.iter().enumerate() {
        let response = ui.interact(
            *zone,
            egui::Id::new(("chrome-drag", i)),
            Sense::click_and_drag(),
        );
        if response.double_clicked() {
            actions.window_maximize = true;
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            actions.window_drag = true;
        }
    }

    actions
}

// ---------------------------------------------------------------------------
// Workbench rail + sidebar
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RailActions {
    toggle_page: Option<SidebarPage>,
    open_logs: bool,
    open_settings: bool,
    open_help: bool,
}

#[derive(Default)]
struct SidebarActions {
    switched: Option<usize>,
    close_tab: Option<usize>,
    open_new_tab: bool,
    open_connection: Option<usize>,
    open_import: bool,
    open_local: bool,
    refresh: bool,
    toggle_sort: bool,
    open_palette: bool,
}

fn rail_button(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    theme: &Theme,
    rect: egui::Rect,
    icon: Icon,
    active: bool,
    tip: &str,
) -> bool {
    use egui::{CornerRadius, Sense, Vec2};
    let id = egui::Id::new(("rail", tip));
    let response = ui.interact(rect, id, Sense::click());
    let hover = ui
        .ctx()
        .animate_bool_with_time(id.with("hover"), response.hovered(), 0.1);
    if hover > 0.0 {
        painter.rect_filled(
            rect,
            CornerRadius::same(8),
            Theme::alpha(theme.surface_hover, (hover * 255.0) as u8),
        );
    }
    icons::paint(
        painter,
        egui::Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
        if active {
            theme.text
        } else {
            color_mix(theme.muted, theme.text, hover)
        },
        icon,
    );
    response.on_hover_text(tip).clicked()
}

fn paint_rail(
    ui: &mut egui::Ui,
    theme: &Theme,
    sidebar: &SidebarState,
    sidebar_visible: bool,
) -> RailActions {
    use egui::{Align2, CornerRadius, Pos2, Rect, Sense, Vec2};
    let mut actions = RailActions::default();
    let screen = ui.ctx().content_rect();
    let height = (screen.height() - CHROME_HEIGHT - GUTTER - WINDOW_PAD).max(1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(RAIL_WIDTH, height), Sense::hover());
    let painter = ui.painter().clone();
    // floating rail island
    painter.rect_filled(rect, CornerRadius::same(ISLAND_RADIUS), theme.surface);
    painter.rect_stroke(
        rect,
        CornerRadius::same(ISLAND_RADIUS),
        egui::Stroke::new(1.0_f32, theme.border),
        egui::StrokeKind::Inside,
    );
    let cx = rect.center().x;
    let at = |i: usize| {
        Rect::from_center_size(
            Pos2::new(cx, rect.top() + 10.0 + 18.0 + i as f32 * 38.0),
            Vec2::splat(36.0),
        )
    };
    let sessions_active = sidebar_visible && sidebar.page == SidebarPage::Sessions;
    let connections_active = sidebar_visible && sidebar.page == SidebarPage::Connections;
    if rail_button(
        ui,
        &painter,
        theme,
        at(0),
        Icon::Terminal,
        sessions_active,
        "会话 (Ctrl+Shift+B)",
    ) {
        actions.toggle_page = Some(SidebarPage::Sessions);
    }
    if rail_button(
        ui,
        &painter,
        theme,
        at(1),
        Icon::Cluster,
        connections_active,
        "集群连接",
    ) {
        actions.toggle_page = Some(SidebarPage::Connections);
    }
    if rail_button(ui, &painter, theme, at(2), Icon::Logs, false, "日志面板") {
        actions.open_logs = true;
    }
    // active indicator: a 3x20 rounded accent pill flush against the rail's left edge
    let active_index = if sessions_active {
        Some(0usize)
    } else if connections_active {
        Some(1usize)
    } else {
        None
    };
    if let Some(i) = active_index {
        let cy = at(i).center().y;
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(rect.left(), cy - 10.0), Vec2::new(3.0, 20.0)),
            CornerRadius::same(2),
            theme.accent,
        );
    }

    let bottom_cy = rect.bottom() - 20.0;
    let settings_rect = Rect::from_center_size(Pos2::new(cx, bottom_cy - 38.0), Vec2::splat(36.0));
    let help_rect = Rect::from_center_size(Pos2::new(cx, bottom_cy), Vec2::splat(36.0));
    if rail_button(
        ui,
        &painter,
        theme,
        settings_rect,
        Icon::Settings,
        false,
        "设置",
    ) {
        actions.open_settings = true;
    }
    if rail_button(
        ui,
        &painter,
        theme,
        help_rect,
        Icon::Keyboard,
        false,
        "快捷键与手势",
    ) {
        actions.open_help = true;
    }
    let _ = Align2::LEFT_CENTER;
    actions
}

/// Optional environment badge for a connection card.
#[derive(Clone, Copy)]
enum EnvKind {
    Prod,
    Staging,
    Testing,
}

fn env_kind(connection: &config::Connection) -> Option<EnvKind> {
    if let Some(env) = connection.file.env.as_deref() {
        match env.trim().to_ascii_lowercase().as_str() {
            "prod" | "production" => return Some(EnvKind::Prod),
            "staging" | "stage" | "stg" => return Some(EnvKind::Staging),
            "testing" | "test" | "qa" => return Some(EnvKind::Testing),
            _ => {}
        }
    }
    // Friendly fallback for connection names like 生产集群 A / 预发环境 / 测试集群.
    let name = connection.file.name.to_lowercase();
    if name.contains("prod") || name.contains("生产") {
        Some(EnvKind::Prod)
    } else if name.contains("stag") || name.contains("预发") {
        Some(EnvKind::Staging)
    } else if name.contains("test") || name.contains("测试") {
        Some(EnvKind::Testing)
    } else {
        None
    }
}

/// Paints a compact semantic pill right-aligned at `right`; returns its left edge.
fn draw_env_badge(
    painter: &egui::Painter,
    theme: &Theme,
    right: f32,
    cy: f32,
    kind: EnvKind,
) -> f32 {
    use egui::{CornerRadius, FontId, Pos2, Rect, Vec2};
    let (label, fg, bg, bd) = match kind {
        EnvKind::Prod => ("Prod", theme.green_fg, theme.green_bg, theme.green_bd),
        EnvKind::Staging => ("Staging", theme.amber_fg, theme.amber_bg, theme.amber_bd),
        EnvKind::Testing => ("Testing", theme.blue_fg, theme.blue_bg, theme.blue_bd),
    };
    let galley = painter.layout_no_wrap(label.to_string(), FontId::proportional(10.5), fg);
    let w = galley.size().x + 14.0;
    let rect = Rect::from_min_size(Pos2::new(right - w, cy - 9.0), Vec2::new(w, 18.0));
    painter.rect_filled(rect, CornerRadius::same(6), bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        egui::Stroke::new(1.0_f32, bd),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        fg,
    );
    rect.left()
}

fn sidebar_icon_button(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    theme: &Theme,
    rect: egui::Rect,
    icon: Icon,
    tip: &str,
) -> bool {
    use egui::{CornerRadius, Sense, Vec2};
    let id = egui::Id::new(("sidebar-icon-btn", tip));
    let response = ui.interact(rect, id, Sense::click());
    let hover = ui
        .ctx()
        .animate_bool_with_time(id.with("hover"), response.hovered(), 0.1);
    if hover > 0.0 {
        painter.rect_filled(
            rect,
            CornerRadius::same(6),
            Theme::alpha(theme.surface_hover, (hover * 255.0) as u8),
        );
    }
    icons::paint(
        painter,
        egui::Rect::from_center_size(rect.center(), Vec2::splat(13.0)),
        color_mix(theme.muted, theme.text, hover),
        icon,
    );
    response.on_hover_text(tip).clicked()
}

fn paint_sidebar(
    ui: &mut egui::Ui,
    theme: &Theme,
    sidebar: &mut SidebarState,
    chips: &[TabChip],
    active: usize,
    connections: &[config::Connection],
    actions: &mut SidebarActions,
) {
    use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Vec2};

    let screen = ui.ctx().content_rect();
    let height = (screen.height() - CHROME_HEIGHT - GUTTER - WINDOW_PAD).max(1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(SIDEBAR_WIDTH, height), Sense::hover());
    let painter = ui.painter().clone();
    // floating sidebar island
    painter.rect_filled(rect, CornerRadius::same(ISLAND_RADIUS), theme.surface);
    painter.rect_stroke(
        rect,
        CornerRadius::same(ISLAND_RADIUS),
        egui::Stroke::new(1.0_f32, theme.border),
        egui::StrokeKind::Inside,
    );

    let header = Rect::from_min_size(rect.min, Vec2::new(SIDEBAR_WIDTH, TAB_ROW_HEIGHT));
    let (title, count) = match sidebar.page {
        SidebarPage::Sessions => ("会话", chips.len()),
        SidebarPage::Connections => ("连接", connections.len()),
    };
    let title_rect = painter.text(
        Pos2::new(header.left() + 12.0, header.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.5),
        theme.text,
    );
    painter.text(
        Pos2::new(title_rect.right() + 5.0, header.center().y + 0.5),
        Align2::LEFT_CENTER,
        format!("({count})"),
        FontId::proportional(12.0),
        theme.faint,
    );

    // header ghost buttons, laid out right-to-left
    let btn = 24.0_f32;
    let bx0 = header.right() - 8.0 - btn;
    let items: Vec<(Icon, &str)> = match sidebar.page {
        SidebarPage::Connections => vec![
            (Icon::More, "更多命令"),
            (Icon::Sort, "切换排序"),
            (Icon::Refresh, "刷新"),
            (Icon::Plus, "导入 kubeconfig"),
        ],
        SidebarPage::Sessions => vec![(Icon::Plus, "新建标签")],
    };
    for (i, (icon, tip)) in items.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(bx0 - i as f32 * (btn + 2.0), header.center().y - btn / 2.0),
            Vec2::splat(btn),
        );
        if sidebar_icon_button(ui, &painter, theme, r, *icon, tip) {
            match *tip {
                "更多命令" => actions.open_palette = true,
                "切换排序" => actions.toggle_sort = true,
                "刷新" => actions.refresh = true,
                "导入 kubeconfig" => actions.open_import = true,
                _ => actions.open_new_tab = true,
            }
        }
    }
    painter.hline(
        header.x_range(),
        header.bottom() - 0.5,
        egui::Stroke::new(1.0_f32, theme.divider),
    );

    // filter box: 30px tall, bg_input, border_strong, 6px radius
    let search = Rect::from_min_size(
        Pos2::new(rect.left() + 10.0, header.bottom() + 10.0),
        Vec2::new(SIDEBAR_WIDTH - 20.0, 30.0),
    );
    painter.rect_filled(search, CornerRadius::same(CONTROL_RADIUS), theme.field_bg);
    painter.rect_stroke(
        search,
        CornerRadius::same(CONTROL_RADIUS),
        egui::Stroke::new(1.0_f32, theme.border_strong),
        egui::StrokeKind::Inside,
    );
    icons::paint(
        &painter,
        Rect::from_center_size(
            Pos2::new(search.left() + 15.0, search.center().y),
            Vec2::splat(13.0),
        ),
        theme.muted,
        Icon::Search,
    );
    icons::paint(
        &painter,
        Rect::from_center_size(
            Pos2::new(search.right() - 15.0, search.center().y),
            Vec2::splat(13.0),
        ),
        theme.faint,
        Icon::Filter,
    );
    let hint = match sidebar.page {
        SidebarPage::Sessions => "过滤会话…",
        SidebarPage::Connections => "过滤连接... (Ctrl+F)",
    };
    let text_rect = Rect::from_min_max(
        Pos2::new(search.left() + 30.0, search.top() + 2.0),
        Pos2::new(search.right() - 6.0, search.bottom() - 2.0),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut sidebar.query)
                    .id(egui::Id::new("sidebar-filter"))
                    .frame(egui::Frame::new().inner_margin(egui::Margin::same(0)))
                    .hint_text(egui::RichText::new(hint).size(12.0).color(theme.faint))
                    .font(FontId::proportional(12.0))
                    .desired_width(text_rect.width()),
            );
        },
    );

    let list_top = search.bottom() + 10.0;
    let list_bottom = rect.bottom() - 8.0;
    let q = sidebar.query.trim().to_lowercase();
    let mut y = list_top;

    match sidebar.page {
        SidebarPage::Sessions => {
            let mut shown = 0usize;
            for (index, chip) in chips.iter().enumerate() {
                let hay = format!(
                    "{} {}",
                    chip.name,
                    chip.namespace.clone().unwrap_or_default()
                )
                .to_lowercase();
                if !q.is_empty() && !hay.contains(&q) {
                    continue;
                }
                if y + 40.0 > list_bottom {
                    break;
                }
                shown += 1;
                let row = Rect::from_min_size(
                    Pos2::new(rect.left() + 8.0, y),
                    Vec2::new(SIDEBAR_WIDTH - 16.0, 40.0),
                );
                let is_active = index == active;
                let response =
                    ui.interact(row, egui::Id::new(("sidebar-tab", chip.id)), Sense::click());
                let hover = ui.ctx().animate_bool_with_time(
                    egui::Id::new(("sidebar-tab-hover", chip.id)),
                    response.hovered(),
                    0.1,
                );
                if is_active {
                    painter.rect_filled(
                        row,
                        CornerRadius::same(6),
                        Theme::alpha(theme.accent, if theme.dark { 32 } else { 26 }),
                    );
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(row.left(), row.top() + 9.0),
                            Vec2::new(2.0, 22.0),
                        ),
                        CornerRadius::same(1),
                        theme.accent,
                    );
                } else if hover > 0.0 {
                    painter.rect_filled(
                        row,
                        CornerRadius::same(6),
                        Theme::alpha(theme.surface_hover, (hover * 255.0) as u8),
                    );
                }
                icons::paint(
                    &painter,
                    Rect::from_center_size(
                        Pos2::new(row.left() + 20.0, row.center().y),
                        Vec2::splat(15.0),
                    ),
                    chip.color
                        .unwrap_or(theme.accent)
                        .gamma_multiply(if is_active { 1.0 } else { 0.8 }),
                    chip.kind.icon(),
                );
                let clip = Rect::from_min_max(
                    Pos2::new(row.left() + 36.0, row.top()),
                    Pos2::new(row.right() - 28.0, row.bottom()),
                );
                let text_color = if is_active {
                    theme.text
                } else {
                    color_mix(theme.muted, theme.text, hover)
                };
                painter.with_clip_rect(clip).text(
                    Pos2::new(row.left() + 36.0, row.center().y - 7.0),
                    Align2::LEFT_CENTER,
                    chip.name.as_str(),
                    FontId::proportional(12.5),
                    text_color,
                );
                painter.with_clip_rect(clip).text(
                    Pos2::new(row.left() + 36.0, row.center().y + 8.0),
                    Align2::LEFT_CENTER,
                    chip.namespace.as_deref().unwrap_or("本机 shell"),
                    FontId::proportional(10.5),
                    theme.faint,
                );

                let close_rect = Rect::from_center_size(
                    Pos2::new(row.right() - 16.0, row.center().y),
                    Vec2::new(22.0, 22.0),
                );
                let close = ui.interact(
                    close_rect,
                    egui::Id::new(("sidebar-close", chip.id)),
                    Sense::click(),
                );
                if close.hovered() || is_active {
                    if close.hovered() {
                        painter.circle_filled(close_rect.center(), 8.0, theme.tab_close_hot);
                    }
                    icons::paint(
                        &painter,
                        Rect::from_center_size(close_rect.center(), Vec2::splat(10.0)),
                        if close.hovered() {
                            theme.text
                        } else {
                            theme.muted
                        },
                        Icon::Close,
                    );
                }
                if close.clicked() {
                    actions.close_tab = Some(index);
                } else if response.clicked() {
                    actions.switched = Some(index);
                }
                y += 42.0;
            }
            if shown == 0 {
                painter.text(
                    Pos2::new(rect.center().x, list_top + 22.0),
                    Align2::CENTER_CENTER,
                    if q.is_empty() {
                        "还没有会话"
                    } else {
                        "没有匹配的会话"
                    },
                    FontId::proportional(12.0),
                    theme.faint,
                );
            }
        }
        SidebarPage::Connections => {
            // design: 3-row connection cards with environment badge, context line and
            // a telemetry line.
            let mut order: Vec<usize> = (0..connections.len()).collect();
            if sidebar.sort_desc {
                order.reverse();
            }
            let mut shown = 0usize;
            for index in order {
                let connection = &connections[index];
                let (context, namespace) = config::kubeconfig_context_namespace(connection);
                let hay = format!(
                    "{} {} {}",
                    connection.file.name,
                    context.clone().unwrap_or_default(),
                    namespace.clone().unwrap_or_default()
                )
                .to_lowercase();
                if !q.is_empty() && !hay.contains(&q) {
                    continue;
                }
                let card_h = 74.0_f32;
                if y + card_h > list_bottom {
                    break;
                }
                shown += 1;
                let card = Rect::from_min_size(
                    Pos2::new(rect.left() + 8.0, y),
                    Vec2::new(SIDEBAR_WIDTH - 16.0, card_h),
                );
                let response =
                    ui.interact(card, egui::Id::new(("sidebar-conn", index)), Sense::click());
                let hover = ui.ctx().animate_bool_with_time(
                    egui::Id::new(("sidebar-conn-hover", index)),
                    response.hovered(),
                    0.1,
                );
                let selected = sidebar.selected_connection == Some(index);
                if selected {
                    painter.rect_filled(
                        card,
                        CornerRadius::same(ISLAND_RADIUS),
                        theme.surface_active,
                    );
                    painter.rect_stroke(
                        card,
                        CornerRadius::same(ISLAND_RADIUS),
                        egui::Stroke::new(1.0_f32, theme.border_strong),
                        egui::StrokeKind::Inside,
                    );
                } else if hover > 0.0 {
                    painter.rect_filled(
                        card,
                        CornerRadius::same(ISLAND_RADIUS),
                        Theme::alpha(theme.surface_hover, (hover * 255.0) as u8),
                    );
                }
                let color = connection
                    .file
                    .color
                    .as_deref()
                    .and_then(parse_color)
                    .unwrap_or(theme.accent);

                // Row 1: chevron + cluster icon + name + badge.
                let row1_cy = card.top() + 19.0;
                icons::paint(
                    &painter,
                    Rect::from_center_size(
                        Pos2::new(card.left() + 16.0, row1_cy),
                        Vec2::splat(11.0),
                    ),
                    theme.faint,
                    if selected {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                );
                icons::paint(
                    &painter,
                    Rect::from_center_size(
                        Pos2::new(card.left() + 35.0, row1_cy),
                        Vec2::splat(14.0),
                    ),
                    color.gamma_multiply(if selected { 1.0 } else { 0.85 }),
                    Icon::Cluster,
                );
                let badge_left = match env_kind(connection) {
                    Some(kind) => {
                        draw_env_badge(&painter, theme, card.right() - 10.0, row1_cy, kind)
                    }
                    None => card.right() - 10.0,
                };
                let name_clip = Rect::from_min_max(
                    Pos2::new(card.left() + 47.0, card.top()),
                    Pos2::new(badge_left - 6.0, card.top() + 30.0),
                );
                painter.with_clip_rect(name_clip).text(
                    Pos2::new(card.left() + 47.0, row1_cy),
                    Align2::LEFT_CENTER,
                    connection.file.name.as_str(),
                    FontId::proportional(13.0),
                    theme.text,
                );

                // Row 2: status dot + ctx / ns line.
                let row2_cy = card.top() + 44.0;
                let dot = match env_kind(connection) {
                    Some(EnvKind::Prod) => theme.green_fg,
                    Some(EnvKind::Staging) => theme.amber_fg,
                    Some(EnvKind::Testing) => theme.blue_fg,
                    None => theme.faint,
                };
                painter.circle_filled(Pos2::new(card.left() + 22.0, row2_cy), 3.0, dot);
                let sub = format!(
                    "{} · {}",
                    context.clone().unwrap_or_else(|| "no ctx".into()),
                    namespace.clone().unwrap_or_else(|| "default".into())
                );
                painter.with_clip_rect(card).text(
                    Pos2::new(card.left() + 30.0, row2_cy),
                    Align2::LEFT_CENTER,
                    sub,
                    FontId::proportional(11.5),
                    theme.muted,
                );

                // Row 3: quiet metadata (the telemetry slot; kubectl version is what
                // kubeterm knows without a live cluster probe).
                let row3_cy = card.top() + 61.0;
                let meta = {
                    let kubectl_path = config::kubectl_for(connection.file.kubectl.as_deref());
                    match config::kubectl_version(&kubectl_path) {
                        Some(version) => format!("kubectl {version}"),
                        None => "kubectl —".to_string(),
                    }
                };
                painter.with_clip_rect(card).text(
                    Pos2::new(card.left() + 30.0, row3_cy),
                    Align2::LEFT_CENTER,
                    meta,
                    FontId::proportional(11.0),
                    theme.faint,
                );

                if response.clicked() {
                    sidebar.selected_connection = Some(index);
                    actions.open_connection = Some(index);
                }
                y += card_h + 4.0;
            }
            if shown == 0 {
                painter.text(
                    Pos2::new(rect.center().x, list_top + 22.0),
                    Align2::CENTER_CENTER,
                    if connections.is_empty() {
                        "还没有连接"
                    } else {
                        "没有匹配的连接"
                    },
                    FontId::proportional(12.0),
                    theme.faint,
                );
            }
        }
    }
}

/// One `key value` pair inside the pane status strip.
fn status_kv(
    painter: &egui::Painter,
    x: &mut f32,
    cy: f32,
    key: &str,
    value: &str,
    theme: &crate::theme::Theme,
) {
    use egui::{Align2, FontId, Pos2};
    painter.circle_filled(Pos2::new(*x + 1.5, cy), 1.3, theme.faint);
    *x += 9.0;
    let key_rect = painter.text(
        Pos2::new(*x, cy),
        Align2::LEFT_CENTER,
        key,
        FontId::proportional(10.0),
        theme.faint,
    );
    *x = key_rect.right() + 4.0;
    let value_rect = painter.text(
        Pos2::new(*x, cy),
        Align2::LEFT_CENTER,
        value,
        FontId::proportional(11.5),
        theme.muted,
    );
    *x = value_rect.right() + 6.0;
}

/// The per-pane bottom strip: colour dot, connection name, then quiet `key value`
/// pairs for context / namespace / kubectl. In a split, the focused pane gets an
/// accent tick and a pane counter on the right.
fn paint_status_bar(ui: &mut egui::Ui, info: &StatusInfo, theme: &crate::theme::Theme) {
    use egui::{Align2, FontId, Pos2, Rect, Sense, Vec2};

    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(info.width.max(1.0), STATUS_HEIGHT),
        Sense::hover(),
    );
    let painter = ui.painter().with_clip_rect(rect);
    let cy = rect.center().y;
    painter.hline(
        rect.x_range(),
        rect.top() + 0.5,
        egui::Stroke::new(1.0_f32, theme.divider),
    );
    let accent = info.color.unwrap_or(theme.accent);
    let mut x = rect.left() + 12.0;
    if info.count > 1 && info.focused {
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(rect.left() + 4.0, cy - 7.0), Vec2::new(2.5, 14.0)),
            egui::CornerRadius::same(2),
            theme.accent,
        );
        x += 4.0;
    }
    painter.circle_filled(Pos2::new(x + 3.0, cy), 3.0, accent);
    x += 13.0;
    let name_color = if info.count == 1 || info.focused {
        theme.text
    } else {
        theme.muted
    };
    let name_rect = painter.text(
        Pos2::new(x, cy),
        Align2::LEFT_CENTER,
        info.name.as_str(),
        FontId::proportional(12.0),
        name_color,
    );
    x = name_rect.right() + 10.0;
    let right_limit = rect.right() - if info.count > 1 { 46.0 } else { 12.0 };
    if x < right_limit {
        if let Some(context) = &info.context {
            if x < right_limit {
                status_kv(&painter, &mut x, cy, "ctx", context, theme);
            }
        }
        if let Some(namespace) = &info.namespace {
            if x < right_limit {
                status_kv(&painter, &mut x, cy, "ns", namespace, theme);
            }
        }
        if let Some(kubectl) = &info.kubectl {
            if x < right_limit {
                status_kv(&painter, &mut x, cy, "kubectl", kubectl, theme);
            }
        }
        if info.context.is_none() && info.namespace.is_none() && info.kubectl.is_none() {
            status_kv(&painter, &mut x, cy, "shell", "本机 BusyBox", theme);
        }
    }
    if info.count > 1 {
        painter.text(
            Pos2::new(rect.right() - 12.0, cy),
            Align2::RIGHT_CENTER,
            format!("{} / {}", info.index + 1, info.count),
            FontId::proportional(10.5),
            if info.focused {
                theme.muted
            } else {
                theme.faint
            },
        );
    }
}

/// One left-aligned text run in the status island; returns the right edge.
fn status_text(
    painter: &egui::Painter,
    x: f32,
    cy: f32,
    text: &str,
    color: egui::Color32,
    size: f32,
) -> f32 {
    use egui::{Align2, FontId, Pos2};
    painter
        .text(
            Pos2::new(x, cy),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(size),
            color,
        )
        .right()
}

/// The 28px bottom status island under the workspace: a green connected dot with
/// `Connected: <ctx>`, `Shell: busybox sh`, `K8s: <version>` on the left, and
/// `UTF-8  Ln X, Col Y` on the right (Floating-Island design spec §4.4).
fn paint_workspace_status(
    ui: &mut egui::Ui,
    info: &WorkspaceStatusInfo,
    theme: &crate::theme::Theme,
    width: f32,
) {
    use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Vec2};

    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(width.max(1.0), STATUS_HEIGHT), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, CornerRadius::same(ISLAND_RADIUS), theme.surface);
    painter.rect_stroke(
        rect,
        CornerRadius::same(ISLAND_RADIUS),
        egui::Stroke::new(1.0_f32, theme.border),
        egui::StrokeKind::Inside,
    );
    let cy = rect.center().y;

    // Right side first, so the left run knows how much room it has.
    let ln = format!("Ln {}, Col {}", info.line, info.col);
    let ln_rect = painter.text(
        Pos2::new(rect.right() - 12.0, cy),
        Align2::RIGHT_CENTER,
        ln,
        FontId::proportional(11.5),
        theme.faint,
    );
    let mut right_x = ln_rect.left() - 14.0;
    let utf8 = painter.text(
        Pos2::new(right_x, cy),
        Align2::RIGHT_CENTER,
        "UTF-8",
        FontId::proportional(11.5),
        theme.faint,
    );
    right_x = utf8.left();
    if info.pane_count > 1 {
        let pane = painter.text(
            Pos2::new(right_x - 14.0, cy),
            Align2::RIGHT_CENTER,
            format!("pane {}/{}", info.pane_index + 1, info.pane_count),
            FontId::proportional(11.5),
            theme.faint,
        );
        right_x = pane.left();
    }
    let limit = right_x - 10.0;

    // Left: green connected dot, then the three status fields.
    // Design spec: connected dot #22C55E.
    let dot = egui::Color32::from_rgb(0x22, 0xC5, 0x5E);
    painter.circle_filled(Pos2::new(rect.left() + 15.0, cy), 3.0, dot);
    let mut x = rect.left() + 24.0;
    let connected = info.context.clone().unwrap_or_else(|| info.name.clone());
    x = status_text(
        &painter,
        x,
        cy,
        &format!("Connected: {connected}"),
        theme.muted,
        11.5,
    ) + 14.0;
    if x < limit {
        x = status_text(&painter, x, cy, "Shell: busybox sh", theme.muted, 11.5) + 14.0;
    }
    if x < limit {
        let k8s = info.kubectl.clone().unwrap_or_else(|| "—".to_string());
        x = status_text(&painter, x, cy, &format!("K8s: {k8s}"), theme.muted, 11.5) + 14.0;
    }
    if x < limit {
        if let Some(ns) = info.namespace.as_deref() {
            let _ = status_text(&painter, x, cy, &format!("ns: {ns}"), theme.faint, 11.5);
        }
    }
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

    #[test]
    fn bgra_conversion_swaps_red_and_blue_for_softbuffer() {
        let color = egui::Color32::from_rgb(1, 2, 3);
        assert_eq!(bgra(color), [3, 2, 1, 255]);
    }

    #[test]
    fn rounded_rect_fill_leaves_corners_alone_and_paints_the_middle() {
        let mut buffer = vec![[0u8; 4]; 20 * 10];
        fill_round_rect(
            &mut buffer,
            20,
            10,
            Rect {
                x: 2,
                y: 2,
                width: 16,
                height: 6,
            },
            3.0,
            [9, 8, 7, 255],
        );
        assert_eq!(buffer[0], [0; 4], "outside the rect is untouched");
        assert_eq!(buffer[2 * 20 + 2], [0; 4], "rounded corner stays empty");
        assert_eq!(buffer[4 * 20 + 10], [9, 8, 7, 255], "centre is solid");
        assert_eq!(
            buffer[20 + 10],
            [0; 4],
            "just above the top edge stays clear"
        );
        assert!(
            buffer.iter().any(|p| p[0] > 0 && p[0] < 9),
            "rounded corners are anti-aliased"
        );
    }

    #[test]
    fn focus_outline_only_paints_inside_the_pane_edge() {
        let mut buffer = vec![[0u8; 4]; 30 * 20];
        stroke_round_rect_inside(
            &mut buffer,
            30,
            20,
            Rect {
                x: 0,
                y: 0,
                width: 30,
                height: 20,
            },
            4.0,
            2.0,
            [1, 2, 3, 255],
        );
        assert_eq!(buffer[10 * 30 + 0], [1, 2, 3, 255]);
        assert_eq!(buffer[10 * 30 + 15], [0; 4], "centre stays clear");
        assert_eq!(buffer[5 * 30 + 0], [1, 2, 3, 255]);
    }

    #[test]
    fn the_app_icon_is_an_opaque_rounded_tile() {
        let theme = Theme::from_scheme(&crate::schemes::by_id("tokyo-night").unwrap());
        let pixels = icons::app_icon_rgba(&theme, 64);
        assert_eq!(pixels.len(), 64 * 64 * 4);
        assert_eq!(pixels[3], 0, "rounded top-left corner is transparent");
        let centre = (32 * 64 + 32) * 4;
        assert!(pixels[centre + 3] > 200, "the tile centre is opaque");
    }
}

/// Headless renders of the chrome/dialogs for design review. They only run when
/// `KUBETERM_UI_PREVIEW` is set; then PPM files land in target/ui-preview/.
#[cfg(test)]
mod preview {
    use super::*;
    use std::sync::mpsc::channel;
    use std::sync::OnceLock;

    fn font() -> Arc<Font> {
        static FONT: OnceLock<Arc<Font>> = OnceLock::new();
        FONT.get_or_init(|| Arc::new(Canvas::parse_font(crate::config::bundled_font()).unwrap()))
            .clone()
    }

    fn context(theme: &Theme) -> egui::Context {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert(
            "ui".into(),
            Arc::new(egui::FontData::from_static(crate::config::ui_font())),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "ui".into());
        fonts.font_data.insert(
            "cjk".into(),
            Arc::new(egui::FontData::from_static(include_bytes!(
                "../assets/NotoSansMonoCJKsc-Regular.otf"
            ))),
        );
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push("cjk".into());
        }
        ctx.set_fonts(fonts);
        crate::theme::install(&ctx, theme);
        ctx
    }

    fn scene_text() -> &'static str {
        "\x1b[38;2;122;162;247m~\x1b[0m # kubectl get pods -n kube-system\r\n\
NAME                               READY   STATUS    RESTARTS   AGE\r\n\
\x1b[38;2;125;207;255mcoredns-6f6b679f8f-4t8lq\x1b[0m           1/1     \x1b[38;2;158;206;106mRunning\x1b[0m   0          18d\r\n\
\x1b[38;2;125;207;255metcd-demo-control-plane\x1b[0m            1/1     \x1b[38;2;158;206;106mRunning\x1b[0m   0          18d\r\n\
\x1b[38;2;125;207;255mkube-apiserver-demo-control-plane\x1b[0m  1/1     \x1b[38;2;158;206;106mRunning\x1b[0m   0          18d\r\n\
\x1b[38;2;125;207;255mkube-controller-manager-demo\x1b[0m       1/1     \x1b[38;2;158;206;106mRunning\x1b[0m   0          18d\r\n\
kube-scheduler-demo                1/1     \x1b[38;2;224;175;104mRunning\x1b[0m   0          18d\r\n\
\r\n\
\x1b[38;2;122;162;247m~\x1b[0m # kubectl get nodes\r\n\
NAME                 STATUS   ROLES           AGE   VERSION\r\n\
demo-control-plane   \x1b[38;2;158;206;106mReady\x1b[0m    control-plane   18d   v1.31.6\r\n\
demo-worker-01       \x1b[38;2;158;206;106mReady\x1b[0m    <none>          18d   v1.31.6\r\n\
\r\n\
\x1b[38;2;122;162;247m~\x1b[0m # "
    }

    fn mock_terminal(theme: &Theme, width: usize, height: usize) -> Canvas {
        let mut canvas =
            Canvas::new_with_font(width, height, font(), None, FONT_SIZE, theme.term.clone());
        let (tx, _rx) = channel();
        let mut term = crate::term::Terminal::new(canvas.cols, canvas.rows, tx);
        term.feed(scene_text().as_bytes());
        let mut screen = Vec::new();
        term.snapshot(&mut screen);
        canvas.draw_screen(&screen, None);
        canvas
    }

    fn chips() -> Vec<TabChip> {
        vec![
            TabChip {
                id: 1,
                name: "demo".into(),
                namespace: Some("kube-system".into()),
                color: Some(egui::Color32::from_rgb(255, 158, 100)),
                kind: TabKind::Cluster,
            },
            TabChip {
                id: 2,
                name: "local".into(),
                namespace: None,
                color: None,
                kind: TabKind::Local,
            },
            TabChip {
                id: 3,
                name: "logs:web-a".into(),
                namespace: Some("default".into()),
                color: Some(egui::Color32::from_rgb(125, 207, 255)),
                kind: TabKind::Logs,
            },
        ]
    }

    fn status(index: usize, focused: bool, count: usize) -> StatusInfo {
        StatusInfo {
            pane_id: 100 + index as u64,
            pos: egui::pos2(0.0, 0.0),
            width: 1280.0,
            name: "demo".into(),
            context: Some("demo-ctx".into()),
            namespace: Some("kube-system".into()),
            kubectl: Some("1.31.6".into()),
            color: Some(egui::Color32::from_rgb(255, 158, 100)),
            focused,
            index,
            count,
        }
    }

    fn mock_connection(name: &str, ns: &str, color: Option<&str>) -> config::Connection {
        config::Connection {
            slug: name.to_lowercase(),
            file: config::ConnectionFile {
                name: name.into(),
                color: color.map(|c| c.to_string()),
                context: Some("demo-ctx".into()),
                namespace: Some(ns.into()),
                kubectl: Some("1.31.6".into()),
                env: None,
            },
            dir: std::path::PathBuf::from("/tmp/kubeterm-preview"),
        }
    }

    fn mock_connections() -> Vec<config::Connection> {
        vec![
            mock_connection("生产 A", "kube-system", Some("#ff9e64")),
            mock_connection("预发", "staging", Some("#7dcfff")),
            mock_connection("测试集群", "default", None),
        ]
    }

    fn settings_dialog(tab: SettingsTab) -> SettingsDialog {
        SettingsDialog {
            tab,
            theme: "tokyo-night".into(),
            version: String::new(),
            font: String::new(),
            mirror: String::new(),
            message: None,
            error: None,
            loading: false,
            rx: None,
        }
    }

    fn mock_logs() -> LogDialog {
        LogDialog {
            connection_index: 0,
            namespace: "kube-system".into(),
            pod: "web-a".into(),
            container: String::new(),
            pods: vec![
                logs::PodSummary {
                    name: "coredns-6f6b679f8f-4t8lq".into(),
                    phase: "Running".into(),
                    containers: vec!["coredns".into()],
                },
                logs::PodSummary {
                    name: "kube-apiserver-demo-control-plane".into(),
                    phase: "Running".into(),
                    containers: vec!["kube-apiserver".into()],
                },
                logs::PodSummary {
                    name: "web-a".into(),
                    phase: "Running".into(),
                    containers: vec!["app".into(), "sidecar".into()],
                },
                logs::PodSummary {
                    name: "web-b".into(),
                    phase: "Pending".into(),
                    containers: vec!["app".into()],
                },
                logs::PodSummary {
                    name: "job-2741".into(),
                    phase: "Failed".into(),
                    containers: vec!["job".into()],
                },
            ],
            filter: String::new(),
            error: None,
            loading: false,
            list_rx: None,
        }
    }

    fn preview_chrome(
        ctx: &egui::Context,
        theme: &Theme,
        active: usize,
        sidebar: &mut SidebarState,
    ) {
        let total = WINDOW_PAD + RAIL_WIDTH + GUTTER + SIDEBAR_WIDTH + GUTTER;
        egui::Area::new(egui::Id::new("chrome"))
            .fixed_pos(egui::pos2(0.0, 0.0))
            .show(ctx, |ui| {
                paint_chrome(ui, &chips(), active, theme, false, true, total);
            });
        egui::Area::new(egui::Id::new("rail"))
            .fixed_pos(egui::pos2(WINDOW_PAD, CHROME_HEIGHT + GUTTER))
            .show(ctx, |ui| {
                paint_rail(ui, theme, sidebar, true);
            });
        let conns = mock_connections();
        egui::Area::new(egui::Id::new("sidebar"))
            .fixed_pos(egui::pos2(
                WINDOW_PAD + RAIL_WIDTH + GUTTER,
                CHROME_HEIGHT + GUTTER,
            ))
            .show(ctx, |ui| {
                let mut actions = SidebarActions::default();
                paint_sidebar(ui, theme, sidebar, &chips(), active, &conns, &mut actions);
            });
    }

    /// The preview's workspace status info (one focused pane).
    fn preview_status() -> WorkspaceStatusInfo {
        WorkspaceStatusInfo {
            name: "demo".into(),
            context: Some("demo-ctx".into()),
            namespace: Some("kube-system".into()),
            kubectl: Some("1.31.6".into()),
            color: None,
            line: 24,
            col: 7,
            pane_index: 0,
            pane_count: 1,
        }
    }

    fn render_frame(
        theme: &Theme,
        w: usize,
        h: usize,
        canvas: &Canvas,
        mut extra: impl FnMut(&egui::Context, &mut SidebarState),
    ) -> Vec<[u8; 4]> {
        let mut bytes = vec![bgra(theme.window_bg); w * h];
        let left = (WINDOW_PAD + RAIL_WIDTH + GUTTER + SIDEBAR_WIDTH + GUTTER + 16.0) as i32;
        let top = (CHROME_HEIGHT + GUTTER + TAB_ROW_HEIGHT + 14.0) as i32;
        let right = w as i32 - (WINDOW_PAD + 16.0) as i32;
        let bottom = h as i32 - (WINDOW_PAD + STATUS_HEIGHT + GUTTER + 14.0) as i32;
        blit_pane(
            &mut bytes,
            w,
            h,
            Rect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            },
            canvas,
        );
        let ctx = context(theme);
        let mut out = None;
        let mut textures = egui::TexturesDelta::default();
        let mut sidebar_state = SidebarState {
            open: true,
            page: SidebarPage::Connections,
            query: String::new(),
            selected_connection: Some(0),
            sort_desc: false,
        };
        for pass in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(w as f32, h as f32),
                )),
                time: Some(if pass == 0 { 1.0 } else { 10.0 + pass as f64 }),
                ..Default::default()
            };
            let mut full = ctx.run_ui(raw, |ui| {
                preview_chrome(ui.ctx(), theme, 1, &mut sidebar_state);
                let info = preview_status();
                let status_w = (w as f32 - WINDOW_PAD - left as f32).max(1.0);
                egui::Area::new(egui::Id::new("workspace-status"))
                    .fixed_pos(egui::pos2(
                        left as f32,
                        h as f32 - WINDOW_PAD - STATUS_HEIGHT,
                    ))
                    .interactable(false)
                    .show(ui.ctx(), |ui| {
                        paint_workspace_status(ui, &info, theme, status_w);
                    });
                extra(ui.ctx(), &mut sidebar_state);
            });
            textures.append(std::mem::take(&mut full.textures_delta));
            out = Some(full);
        }
        let out = out.unwrap();
        let jobs = ctx.tessellate(out.shapes, out.pixels_per_point);
        let mut render = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        let mut buffer_ref = BufferMutRef::new(&mut bytes, w, h);
        render.render(&mut buffer_ref, &jobs, &textures, out.pixels_per_point);
        bytes
    }

    fn render_split(theme: &Theme, w: usize, h: usize) -> Vec<[u8; 4]> {
        let mut bytes = vec![bgra(theme.window_bg); w * h];
        let sidebar_total = (RAIL_WIDTH + SIDEBAR_WIDTH) as i32;
        let bar = BAR_HEIGHT as i32;
        let status_h = STATUS_HEIGHT as i32;
        let gap = 5i32;
        let term_h = h as i32 - bar - status_h;
        let content_w = w as i32 - sidebar_total;
        let half = (content_w - gap) / 2;
        let left = mock_terminal(theme, half as usize, term_h as usize);
        let right = mock_terminal(theme, (content_w - gap - half) as usize, term_h as usize);
        blit_pane(
            &mut bytes,
            w,
            h,
            Rect {
                x: sidebar_total,
                y: bar,
                width: half,
                height: term_h,
            },
            &left,
        );
        blit_pane(
            &mut bytes,
            w,
            h,
            Rect {
                x: sidebar_total + half + gap,
                y: bar,
                width: content_w - gap - half,
                height: term_h,
            },
            &right,
        );
        fill_rect(
            &mut bytes,
            w,
            h,
            Rect {
                x: sidebar_total + half,
                y: bar,
                width: gap,
                height: h as i32 - bar,
            },
            bgra(theme.window_bg),
        );
        fill_rounded_bytes(
            &mut bytes,
            w,
            h,
            divider_grip(
                Rect {
                    x: sidebar_total + half,
                    y: bar,
                    width: gap,
                    height: h as i32 - bar,
                },
                Orientation::Horizontal,
                1.0,
            ),
            theme.border_strong,
        );
        let outer_left = Rect {
            x: sidebar_total,
            y: bar,
            width: half,
            height: h as i32 - bar,
        };
        stroke_round_rect_inside(&mut bytes, w, h, outer_left, 9.0, 2.0, bgra(theme.accent));
        for x in [
            sidebar_total as usize,
            (sidebar_total + half + gap) as usize,
        ] {
            fill_rect(
                &mut bytes,
                w,
                h,
                Rect {
                    x: x as i32,
                    y: h as i32 - status_h,
                    width: half,
                    height: status_h,
                },
                bgra(theme.status_bg),
            );
        }
        let ctx = context(theme);
        let mut out = None;
        let mut textures = egui::TexturesDelta::default();
        let mut sidebar_state = SidebarState {
            open: true,
            page: SidebarPage::Sessions,
            query: String::new(),
            selected_connection: None,
            sort_desc: false,
        };
        for pass in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(w as f32, h as f32),
                )),
                time: Some(if pass == 0 { 1.0 } else { 10.0 + pass as f64 }),
                ..Default::default()
            };
            let mut full = ctx.run_ui(raw, |ui| {
                preview_chrome(ui.ctx(), theme, 0, &mut sidebar_state);
                for index in 0..2 {
                    let mut info = status(index, index == 0, 2);
                    info.width = half as f32;
                    info.pos = egui::pos2(
                        if index == 0 {
                            sidebar_total as f32
                        } else {
                            (sidebar_total + half + gap) as f32
                        },
                        (h as i32 - status_h) as f32,
                    );
                    egui::Area::new(egui::Id::new(("pane-status", info.pane_id)))
                        .fixed_pos(info.pos)
                        .interactable(false)
                        .show(ui.ctx(), |ui| {
                            paint_status_bar(ui, &info, theme);
                        });
                }
            });
            textures.append(std::mem::take(&mut full.textures_delta));
            out = Some(full);
        }
        let out = out.unwrap();
        let jobs = ctx.tessellate(out.shapes, out.pixels_per_point);
        let mut render = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        let mut buffer_ref = BufferMutRef::new(&mut bytes, w, h);
        render.render(&mut buffer_ref, &jobs, &textures, out.pixels_per_point);
        bytes
    }

    fn fill_rounded_bytes(
        dst: &mut [[u8; 4]],
        w: usize,
        h: usize,
        rect: Rect,
        color: egui::Color32,
    ) {
        fill_round_rect(dst, w, h, rect, 1.5, bgra(color));
    }

    fn write_ppm(name: &str, w: usize, h: usize, pixels: &[[u8; 4]]) {
        let dir = std::path::Path::new("target/ui-preview");
        let _ = std::fs::create_dir_all(dir);
        let mut data = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in pixels {
            data.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        std::fs::write(dir.join(name), data).unwrap();
    }

    #[test]
    fn palette_filter_finds_commands_by_title_and_subtitle() {
        let theme = Theme::from_scheme(&crate::schemes::by_id("tokyo-night").unwrap());
        let entries = palette_entries(&chips(), &mock_connections(), &theme);
        let hits = |q: &str| -> Vec<String> {
            entries
                .iter()
                .filter(|e| {
                    e.title.to_lowercase().contains(q)
                        || e.subtitle.to_lowercase().contains(q)
                        || e.group.to_lowercase().contains(q)
                })
                .map(|e| e.title.clone())
                .collect()
        };
        assert!(hits("kube").iter().any(|t| t == "导入 kubeconfig"));
        assert!(hits("分屏").len() >= 2);
        assert!(hits("zzzz-nothing").is_empty());
    }

    #[test]
    fn render_ui_preview_when_asked() {
        if std::env::var_os("KUBETERM_UI_PREVIEW").is_none() {
            return;
        }
        let w = 1280usize;
        let h = 800usize;
        let tokyo = crate::schemes::by_id("tokyo-night").unwrap();
        let theme = Theme::from_scheme(&tokyo);
        let canvas = mock_terminal(
            &theme,
            w - (RAIL_WIDTH + SIDEBAR_WIDTH) as usize,
            h - BAR_HEIGHT as usize - STATUS_HEIGHT as usize,
        );

        let base = render_frame(&theme, w, h, &canvas, |_, _| {});
        write_ppm("01-main.ppm", w, h, &base);

        let split = render_split(&theme, w, h);
        write_ppm("02-split.ppm", w, h, &split);

        let connections = mock_connections();
        let new_tab = render_frame(&theme, w, h, &canvas, |ctx, _| {
            let _ = new_tab_dialog(ctx, &connections, &theme);
        });
        write_ppm("03-new-tab.ppm", w, h, &new_tab);

        let import = render_frame(&theme, w, h, &canvas, |ctx, _| {
            let mut dialog = ImportDialog {
                name: "生产 A".into(),
                path: "C:\\Users\\ops\\.kube\\prod.yaml".into(),
                context: "demo-ctx".into(),
                namespace: "kube-system".into(),
                kubectl: "1.31.6".into(),
                color: "#ff9e64".into(),
                error: None,
            };
            let _ = import_dialog_ui(ctx, &mut dialog, &theme);
        });
        write_ppm("04-import.ppm", w, h, &import);

        let logs_scene = render_frame(&theme, w, h, &canvas, |ctx, _| {
            let mut dialog = mock_logs();
            let _ = log_dialog_ui(ctx, &mut dialog, &connections, &theme);
        });
        write_ppm("05-logs.ppm", w, h, &logs_scene);

        for (name, tab) in [
            ("06-settings-appearance.ppm", SettingsTab::Appearance),
            ("07-settings-kubectl.ppm", SettingsTab::Kubectl),
            ("08-settings-terminal.ppm", SettingsTab::Terminal),
        ] {
            let mut dialog = settings_dialog(tab);
            let scene = render_frame(&theme, w, h, &canvas, |ctx, _| {
                let _ = settings_dialog_ui(ctx, &mut dialog, &theme);
            });
            write_ppm(name, w, h, &scene);
        }

        let help = render_frame(&theme, w, h, &canvas, |ctx, _| {
            let _ = help_dialog_ui(ctx, &theme);
        });
        write_ppm("09-help.ppm", w, h, &help);

        let light = Theme::from_scheme(&crate::schemes::by_id("github-light").unwrap());
        let light_canvas = mock_terminal(
            &light,
            w - (RAIL_WIDTH + SIDEBAR_WIDTH) as usize,
            h - BAR_HEIGHT as usize - STATUS_HEIGHT as usize,
        );
        let light_scene = render_frame(&light, w, h, &light_canvas, |_, _| {});
        write_ppm("10-main-light.ppm", w, h, &light_scene);

        let connections_pal = mock_connections();
        let mut palette_state = PaletteState::new();
        let palette_scene = render_frame(&theme, w, h, &canvas, |ctx, _| {
            let _ = palette_ui(ctx, &mut palette_state, &chips(), &connections_pal, &theme);
        });
        write_ppm("12-palette.ppm", w, h, &palette_scene);

        let mut palette_search = PaletteState {
            query: "分屏".into(),
            selected: 0,
            focus_pending: false,
        };
        let palette_search_scene = render_frame(&theme, w, h, &canvas, |ctx, _| {
            let _ = palette_ui(ctx, &mut palette_search, &chips(), &connections_pal, &theme);
        });
        write_ppm("13-palette-search.ppm", w, h, &palette_search_scene);

        let connections_scene = render_frame(&theme, w, h, &canvas, |_, sidebar| {
            sidebar.page = SidebarPage::Connections;
        });
        write_ppm("14-connections.ppm", w, h, &connections_scene);

        let icon = icons::app_icon_rgba(&theme, 128);
        let mut data = b"P6\n128 128\n255\n".to_vec();
        for pixel in icon.chunks(4) {
            data.extend_from_slice(&pixel[..3]);
        }
        std::fs::write("target/ui-preview/11-app-icon.ppm", data).unwrap();
    }
}
