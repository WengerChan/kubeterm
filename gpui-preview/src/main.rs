//! GPUI workbench preview for kubeterm (branch experiment).
//!
//! This is a visual/feel prototype of the workbench in GPUI 0.3.0:
//! the same chrome, rail, sidebar, tab strip, terminal scene and command palette
//! as the egui build, now drawn by GPUI's DirectX 11 + DirectWrite pipeline.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod icons;

use std::{io::Write, ops::Range, time::Duration};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, Context, FontWeight,
    HighlightStyle, Render, SharedString, StyledText, TaskExt as _, TitlebarOptions, Window,
    WindowBounds, WindowControlArea, WindowOptions, div, ease_out_quint, prelude::*, px, rgb, rgba,
    size, svg,
};
use gpui_platform::application;

// Tokyo Night — the same derived token values as src/theme.rs.
const C_BG: u32 = 0x1a1b26;
const C_TEXT: u32 = 0xc0caf5;
const C_MUTED: u32 = 0x848baa;
const C_FAINT: u32 = 0x60657d;
const C_ACCENT: u32 = 0x7aa2f7;
const C_BORDER: u32 = 0x33343e;
const C_BORDER_STRONG: u32 = 0x56565e;
const C_SURFACE: u32 = 0x2b2c36;
const C_SURFACE_HOVER: u32 = 0x353640;
const C_FIELD: u32 = 0x161721;
const C_TAB_HOVER: u32 = 0x282933;
const C_ACCENT_SOFT: u32 = 0x7aa2f726;
const C_ACCENT_RAIL: u32 = 0x7aa2f722;
const C_WHITE_HOVER: u32 = 0xffffff0d;
const C_WHITE_HOVER_MORE: u32 = 0xffffff14;
const C_CLOSE_HOVER: u32 = 0xd5232f;
const C_CYAN: u32 = 0x7dcfff;
const C_GREEN: u32 = 0x9ece6a;
const C_ORANGE: u32 = 0xff9e64;
const C_DANGER: u32 = 0xf7768e;
const C_WARNING: u32 = 0xe0af68;

// Compact workbench chrome (2026-12-16 feedback: slimmer top bar / sidebar).
const CHROME_H: f32 = 34.;
const TAB_STRIP_H: f32 = 32.;
const RAIL_W: f32 = 40.;
const SIDEBAR_W: f32 = 216.;
const SIDEBAR_HEADER_H: f32 = 32.;
const CHROME_SIDE: f32 = 160.;
const CAPTION_W: f32 = 40.;
const SIDEBAR_TOGGLE_W: f32 = 30.;

const SCENE: &str = "\x1b[38;2;122;162;247m~\x1b[0m # kubectl get pods -n kube-system\nNAME                               READY   STATUS    RESTARTS   AGE\n\x1b[38;2;125;207;255mcoredns-6f6b679f8f-4t8lq\x1b[0m           1/1     \x1b[38;2;158;206;106mRunning\x1b[0m   0          18d\n\x1b[38;2;125;207;255metcd-demo-control-plane\x1b[0m            1/1     \x1b[38;2;158;206;106mRunning\x1b[0m   0          18d\n\x1b[38;2;125;207;255mkube-apiserver-demo-control-plane\x1b[0m  1/1     \x1b[38;2;158;206;106mRunning\x1b[0m   0          18d\n\x1b[38;2;125;207;255mkube-controller-manager-demo\x1b[0m       1/1     \x1b[38;2;158;206;106mRunning\x1b[0m   0          18d\nkube-scheduler-demo                1/1     \x1b[38;2;224;175;104mRunning\x1b[0m   0          18d\n\n\x1b[38;2;122;162;247m~\x1b[0m # kubectl get nodes\nNAME                 STATUS   ROLES           AGE   VERSION\ndemo-control-plane   \x1b[38;2;158;206;106mReady\x1b[0m    control-plane   18d   v1.31.6\ndemo-worker-01       \x1b[38;2;158;206;106mReady\x1b[0m    <none>          18d   v1.31.6\n\n\x1b[38;2;122;162;247m~\x1b[0m # \n";

const CONNECTIONS: [ConnSpec; 3] = [
    ConnSpec {
        name: "生产 A",
        ctx: "demo-ctx",
        ns: "kube-system",
        color: Some(C_ORANGE),
    },
    ConnSpec {
        name: "预发",
        ctx: "demo-ctx",
        ns: "staging",
        color: Some(C_CYAN),
    },
    ConnSpec {
        name: "测试集群",
        ctx: "demo-ctx",
        ns: "default",
        color: None,
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Sessions,
    Connections,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabKind {
    Cluster,
    Local,
    Logs,
}

#[derive(Clone)]
struct TabSpec {
    name: String,
    namespace: Option<String>,
    color: Option<u32>,
    kind: TabKind,
}

#[derive(Clone, Copy)]
struct ConnSpec {
    name: &'static str,
    ctx: &'static str,
    ns: &'static str,
    color: Option<u32>,
}

#[derive(Clone, Copy)]
enum PalCmd {
    NewLocal,
    SplitRight,
    SplitDown,
    Import,
    Logs,
    Settings,
    Help,
    ToggleSidebar,
}

struct PalEntry {
    title: &'static str,
    subtitle: &'static str,
    hint: &'static str,
    icon: &'static [u8],
    cmd: PalCmd,
}

const PALETTE: [PalEntry; 8] = [
    PalEntry {
        title: "新建本地标签",
        subtitle: "在当前窗口打开本地 BusyBox shell",
        hint: "Ctrl+Shift+T",
        icon: icons::TERMINAL,
        cmd: PalCmd::NewLocal,
    },
    PalEntry {
        title: "左右分屏",
        subtitle: "当前窗格新增一个右侧窗格",
        hint: "Ctrl+Shift+D",
        icon: icons::SPLIT_RIGHT,
        cmd: PalCmd::SplitRight,
    },
    PalEntry {
        title: "上下分屏",
        subtitle: "当前窗格新增一个下方窗格",
        hint: "Ctrl+Shift+E",
        icon: icons::SPLIT_DOWN,
        cmd: PalCmd::SplitDown,
    },
    PalEntry {
        title: "导入 kubeconfig",
        subtitle: "保存为本地连接，并在新标签中打开",
        hint: "",
        icon: icons::UPLOAD,
        cmd: PalCmd::Import,
    },
    PalEntry {
        title: "日志面板",
        subtitle: "选择 pod 并跟随它的日志",
        hint: "",
        icon: icons::LOGS,
        cmd: PalCmd::Logs,
    },
    PalEntry {
        title: "设置",
        subtitle: "外观、kubectl 与终端",
        hint: "",
        icon: icons::SETTINGS,
        cmd: PalCmd::Settings,
    },
    PalEntry {
        title: "快捷键与手势",
        subtitle: "常用操作一览",
        hint: "",
        icon: icons::KEYBOARD,
        cmd: PalCmd::Help,
    },
    PalEntry {
        title: "显示 / 隐藏侧栏",
        subtitle: "在宽屏下给终端更多空间",
        hint: "Ctrl+Shift+B",
        icon: icons::SIDEBAR,
        cmd: PalCmd::ToggleSidebar,
    },
];

struct Workbench {
    tabs: Vec<TabSpec>,
    active: usize,
    sidebar_open: bool,
    sidebar_page: Page,
    sidebar_epoch: u64,
    palette_open: bool,
    palette_epoch: u64,
    scene_text: SharedString,
    scene_highlights: Vec<(Range<usize>, HighlightStyle)>,
}

fn tab_subtitle(tab: &TabSpec) -> String {
    tab.namespace
        .clone()
        .unwrap_or_else(|| "本机 shell".to_string())
}

fn build_scene() -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
    let mut text = String::new();
    let mut highlights = Vec::new();
    let mut add = |s: &str, color: Option<u32>| {
        let start = text.len();
        text.push_str(s);
        if let Some(c) = color {
            highlights.push((
                start..text.len(),
                HighlightStyle {
                    color: Some(rgb(c).into()),
                    ..Default::default()
                },
            ));
        }
    };

    // Split the ANSI scene into plain text + GPUI highlight ranges once.
    for (i, seg) in SCENE.split('\u{1b}').enumerate() {
        if i == 0 {
            if !seg.is_empty() {
                add(seg, None);
            }
            continue;
        }
        let Some(pos) = seg.find('m') else { continue };
        let code = seg[..pos].strip_prefix('[').unwrap_or(&seg[..pos]);
        let tail = &seg[pos + 1..];
        let color = if code == "0" {
            None
        } else if let Some(rest) = code.strip_prefix("38;2;") {
            let mut parts = rest.split(';');
            let r: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
            let g: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
            let b: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
            Some((r << 16) | (g << 8) | b)
        } else {
            continue;
        };
        if !tail.is_empty() {
            add(tail, color);
        }
    }
    add("█", Some(C_TEXT));
    (text.into(), highlights)
}

impl Workbench {
    fn new() -> Self {
        let (scene_text, scene_highlights) = build_scene();
        Self {
            tabs: vec![
                TabSpec {
                    name: "demo".into(),
                    namespace: Some("kube-system".into()),
                    color: Some(C_ORANGE),
                    kind: TabKind::Cluster,
                },
                TabSpec {
                    name: "local".into(),
                    namespace: None,
                    color: None,
                    kind: TabKind::Local,
                },
                TabSpec {
                    name: "logs:web-a".into(),
                    namespace: Some("default".into()),
                    color: Some(C_CYAN),
                    kind: TabKind::Logs,
                },
            ],
            active: 1,
            sidebar_open: true,
            sidebar_page: Page::Sessions,
            sidebar_epoch: 0,
            palette_open: false,
            palette_epoch: 0,
            scene_text,
            scene_highlights,
        }
    }

    fn toggle_sidebar(&mut self) {
        self.sidebar_open = !self.sidebar_open;
        self.sidebar_epoch += 1;
    }

    fn toggle_page(&mut self, page: Page) {
        if self.sidebar_open && self.sidebar_page == page {
            self.sidebar_open = false;
        } else {
            self.sidebar_open = true;
            self.sidebar_page = page;
        }
        self.sidebar_epoch += 1;
    }

    fn add_local(&mut self) {
        self.tabs.push(TabSpec {
            name: "local".into(),
            namespace: None,
            color: None,
            kind: TabKind::Local,
        });
        self.active = self.tabs.len() - 1;
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
    }

    fn open_connection(&mut self, index: usize) {
        let c = CONNECTIONS[index];
        self.tabs.push(TabSpec {
            name: c.name.to_string(),
            namespace: Some(c.ns.to_string()),
            color: c.color.or(Some(C_ACCENT)),
            kind: TabKind::Cluster,
        });
        self.active = self.tabs.len() - 1;
        self.sidebar_page = Page::Sessions;
    }

    fn open_palette(&mut self) {
        self.palette_open = true;
        self.palette_epoch += 1;
    }

    fn run_pal_cmd(&mut self, cmd: PalCmd) {
        match cmd {
            PalCmd::NewLocal => self.add_local(),
            PalCmd::ToggleSidebar => self.toggle_sidebar(),
            _ => {}
        }
        self.palette_open = false;
    }
}

fn caption_button(
    id: &'static str,
    icon: &'static [u8],
    area: WindowControlArea,
    close: bool,
) -> AnyElement {
    let base = div()
        .id(id)
        .w(px(CAPTION_W))
        .h_full()
        .flex()
        .justify_center()
        .items_center()
        .window_control_area(area)
        .child(svg().size(px(15.)).data(icon).text_color(rgb(C_TEXT)));
    if close {
        base.hover(|s| s.bg(rgba(0xf7768edd))).into_any_element()
    } else {
        base.hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
            .into_any_element()
    }
}

fn rail_icon(icon: &'static [u8], active: bool) -> AnyElement {
    let base = div()
        .w(px(30.))
        .h(px(30.))
        .flex()
        .justify_center()
        .items_center()
        .rounded(px(6.))
        .cursor_pointer()
        .child(svg().size(px(15.)).data(icon).text_color(if active {
            rgb(C_ACCENT)
        } else {
            rgb(C_MUTED)
        }));
    if active {
        base.bg(rgba(C_ACCENT_RAIL))
            .border_l_2()
            .border_color(rgb(C_ACCENT))
            .into_any_element()
    } else {
        base.hover(|s| s.bg(rgba(C_WHITE_HOVER))).into_any_element()
    }
}

impl Workbench {
    fn titlebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let maximized = window.is_maximized();
        let open = self.sidebar_open;

        let brand = div()
            .id("titlebar-brand")
            .w(px(CHROME_SIDE))
            .h_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(10.))
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .w(px(22.))
                    .h(px(22.))
                    .rounded(px(6.))
                    .bg(rgb(C_ACCENT))
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(
                        svg()
                            .size(px(12.))
                            .data(icons::TERMINAL)
                            .text_color(rgb(0x10121c)),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("kubeterm"),
            )
            .child(
                div()
                    .text_size(px(9.5))
                    .text_color(rgb(C_FAINT))
                    .child("0.1.0"),
            )
            .child(
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(rgba(C_ACCENT_SOFT))
                    .text_size(px(8.5))
                    .text_color(rgb(C_ACCENT))
                    .child("GPUI"),
            );

        let pill = div()
            .id("command-pill")
            .w(px(360.))
            .h(px(28.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .bg(rgb(C_FIELD))
            .border_1()
            .border_color(rgb(C_BORDER))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(C_BORDER_STRONG)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_palette();
                cx.notify();
            }))
            .child(
                svg()
                    .size(px(12.))
                    .data(icons::SEARCH)
                    .text_color(rgb(C_MUTED)),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(11.5))
                    .text_color(rgb(C_MUTED))
                    .whitespace_nowrap()
                    .child("搜索会话、连接或运行命令…"),
            )
            .child(
                div()
                    .text_size(px(9.5))
                    .text_color(rgb(C_FAINT))
                    .child("Ctrl+Shift+P"),
            );

        let center = div()
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .child(
                div()
                    .id("titlebar-drag-a")
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(pill)
            .child(
                div()
                    .id("titlebar-drag-b")
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            );

        let toggle = div()
            .id("sidebar-toggle")
            .w(px(SIDEBAR_TOGGLE_W))
            .h_full()
            .flex()
            .justify_center()
            .items_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_sidebar();
                cx.notify();
            }))
            .child(
                svg()
                    .size(px(15.))
                    .data(icons::SIDEBAR)
                    .text_color(if open { rgb(C_ACCENT) } else { rgb(C_MUTED) }),
            );

        let right = div()
            .w(px(CHROME_SIDE))
            .h_full()
            .flex()
            .items_center()
            .justify_end()
            .child(toggle)
            .child(div().w(px(1.)).h(px(16.)).bg(rgb(C_BORDER)))
            .child(caption_button(
                "caption-min",
                icons::MINIMIZE,
                WindowControlArea::Min,
                false,
            ))
            .child(caption_button(
                "caption-max",
                if maximized {
                    icons::RESTORE
                } else {
                    icons::MAXIMIZE
                },
                WindowControlArea::Max,
                false,
            ))
            .child(caption_button(
                "caption-close",
                icons::CLOSE,
                WindowControlArea::Close,
                true,
            ));

        div()
            .h(px(CHROME_H))
            .w_full()
            .flex()
            .items_center()
            .flex_none()
            .border_t_1()
            .border_b_1()
            .border_color(rgb(C_BORDER))
            .child(brand)
            .child(center)
            .child(right)
            .into_any_element()
    }

    fn rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = self.sidebar_page;
        let open = self.sidebar_open;

        let button = |id: &'static str,
                      icon: &'static [u8],
                      active: bool,
                      cx: &mut Context<Self>,
                      action: Option<Page>|
         -> AnyElement {
            let inner = rail_icon(icon, active);
            div()
                .id(id)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = action {
                        this.toggle_page(p);
                        cx.notify();
                    }
                }))
                .child(inner)
                .into_any_element()
        };

        div()
            .w(px(RAIL_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(8.))
            .pb(px(6.))
            .gap(px(2.))
            .border_r_1()
            .border_color(rgb(C_BORDER))
            .child(button(
                "rail-sessions",
                icons::TERMINAL,
                open && page == Page::Sessions,
                cx,
                Some(Page::Sessions),
            ))
            .child(button(
                "rail-connections",
                icons::CLUSTER,
                open && page == Page::Connections,
                cx,
                Some(Page::Connections),
            ))
            .child(button("rail-logs", icons::LOGS, false, cx, None))
            .child(div().flex_1())
            .child(button("rail-settings", icons::SETTINGS, false, cx, None))
            .child(button("rail-help", icons::KEYBOARD, false, cx, None))
            .into_any_element()
    }

    fn session_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[i];
        let active = i == self.active;
        let color = tab.color.unwrap_or(C_ACCENT);
        let icon: &'static [u8] = match tab.kind {
            TabKind::Cluster => icons::CLUSTER,
            TabKind::Local => icons::TERMINAL,
            TabKind::Logs => icons::LOGS,
        };
        let row = div()
            .id(("sidebar-tab", i))
            .mx(px(8.))
            .mt(px(2.))
            .h(px(42.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active = i;
                cx.notify();
            }))
            .child(svg().size(px(14.)).data(icon).text_color(rgb(color)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(px(1.))
                    .child(div().text_size(px(12.5)).child(tab.name.clone()))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(C_MUTED))
                            .child(tab_subtitle(tab)),
                    ),
            );

        let row = if active {
            row.bg(rgba(C_ACCENT_SOFT))
                .border_l_2()
                .border_color(rgb(C_ACCENT))
        } else {
            row.hover(|s| s.bg(rgba(C_WHITE_HOVER)))
        };

        let row = if active {
            let n = format!("{:?}", i);
            let close_id = SharedString::from(format!("sidebar-close-{n}"));
            row.child(
                div()
                    .id(close_id)
                    .w(px(20.))
                    .h(px(20.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(4.))
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_tab(i);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .size(px(9.))
                            .data(icons::CLOSE)
                            .text_color(rgb(C_MUTED)),
                    ),
            )
        } else {
            row
        };

        row.into_any_element()
    }

    fn connection_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let c = CONNECTIONS[i];
        let color = c.color.unwrap_or(C_ACCENT);
        div()
            .id(("sidebar-conn", i))
            .mx(px(8.))
            .mt(px(2.))
            .h(px(44.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(C_WHITE_HOVER)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_connection(i);
                cx.notify();
            }))
            .child(
                svg()
                    .size(px(14.))
                    .data(icons::CLUSTER)
                    .text_color(rgb(color)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(px(1.))
                    .child(div().text_size(px(12.5)).child(c.name))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(C_MUTED))
                            .whitespace_nowrap()
                            .child(format!("ctx {} · ns {}", c.ctx, c.ns)),
                    ),
            )
            .into_any_element()
    }

    fn sidebar_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = self.sidebar_page;
        let title = match page {
            Page::Sessions => "会话",
            Page::Connections => "连接",
        };
        let count = match page {
            Page::Sessions => self.tabs.len(),
            Page::Connections => CONNECTIONS.len(),
        };
        let header_icon = match page {
            Page::Sessions => icons::PLUS,
            Page::Connections => icons::UPLOAD,
        };

        let header = div()
            .h(px(SIDEBAR_HEADER_H))
            .flex_none()
            .flex()
            .items_center()
            .px(px(12.))
            .gap(px(6.))
            .border_b_1()
            .border_color(rgb(C_BORDER))
            .child(div().text_size(px(12.5)).child(title))
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(C_FAINT))
                    .child(count.to_string()),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("sidebar-new")
                    .w(px(22.))
                    .h(px(22.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if page == Page::Sessions {
                            this.add_local();
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .size(px(12.))
                            .data(header_icon)
                            .text_color(rgb(C_MUTED)),
                    ),
            );

        let search_word = match page {
            Page::Sessions => "过滤会话…",
            Page::Connections => "过滤连接…",
        };
        let search = div()
            .mx(px(10.))
            .mt(px(10.))
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .bg(rgb(C_FIELD))
            .border_1()
            .border_color(rgb(C_BORDER))
            .child(
                svg()
                    .size(px(12.))
                    .data(icons::SEARCH)
                    .text_color(rgb(C_MUTED)),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(C_MUTED))
                    .child(search_word),
            );

        let rows: Vec<AnyElement> = match page {
            Page::Sessions => (0..self.tabs.len())
                .map(|i| self.session_row(i, cx))
                .collect(),
            Page::Connections => (0..CONNECTIONS.len())
                .map(|i| self.connection_row(i, cx))
                .collect(),
        };

        let footer_label = match page {
            Page::Sessions => "新建标签",
            Page::Connections => "导入 kubeconfig",
        };
        let footer_icon = match page {
            Page::Sessions => icons::PLUS,
            Page::Connections => icons::UPLOAD,
        };
        let footer = div()
            .id("sidebar-footer")
            .h(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(12.))
            .border_t_1()
            .border_color(rgb(C_BORDER))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(C_WHITE_HOVER)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if page == Page::Sessions {
                    this.add_local();
                }
                cx.notify();
            }))
            .child(
                svg()
                    .size(px(12.))
                    .data(footer_icon)
                    .text_color(rgb(C_MUTED)),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(C_MUTED))
                    .child(footer_label),
            );

        div()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(C_BORDER))
            .child(header)
            .child(search)
            .child(
                div()
                    .flex_1()
                    .pt(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(0.))
                    .children(rows),
            )
            .child(footer)
            .into_any_element()
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.sidebar_open;
        let epoch = self.sidebar_epoch;
        let width_now = if open { SIDEBAR_W } else { 0. };
        let inner = div()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(self.sidebar_content(cx));
        let anim_id = SharedString::from(format!("sidebar-width-{epoch}-{open}"));
        div()
            .h_full()
            .flex_none()
            .overflow_hidden()
            .w(px(width_now))
            .child(inner)
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                move |el, delta| {
                    let t = if open { delta } else { 1.0 - delta };
                    el.w(px(SIDEBAR_W * t))
                },
            )
            .into_any_element()
    }

    fn tab_chip(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[i];
        let active = i == self.active;
        let color = tab.color.unwrap_or(C_ACCENT);
        let icon: &'static [u8] = match tab.kind {
            TabKind::Cluster => icons::CLUSTER,
            TabKind::Local => icons::TERMINAL,
            TabKind::Logs => icons::LOGS,
        };

        let base = div()
            .id(("tab-chip", i))
            .h_full()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .relative()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active = i;
                cx.notify();
            }))
            .child(svg().size(px(13.)).data(icon).text_color(rgb(color)))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(if active { rgb(C_TEXT) } else { rgb(C_MUTED) })
                    .child(tab.name.clone()),
            );

        let base = if let Some(ns) = &tab.namespace {
            base.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(C_MUTED))
                    .child(format!("· {ns}")),
            )
        } else {
            base
        };

        let base = if active {
            base.bg(rgb(C_BG)).child(
                div()
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .right(px(0.))
                    .h(px(2.))
                    .bg(rgb(color)),
            )
        } else {
            base.hover(|s| s.bg(rgb(C_TAB_HOVER)))
        };

        let base = if active {
            base.child(
                div()
                    .id(SharedString::from(format!("tab-close-{i}")))
                    .w(px(16.))
                    .h(px(16.))
                    .ml(px(2.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(4.))
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_tab(i);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .size(px(9.))
                            .data(icons::CLOSE)
                            .text_color(rgb(C_MUTED)),
                    ),
            )
        } else {
            base
        };

        base.into_any_element()
    }

    fn tab_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .h(px(TAB_STRIP_H))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .overflow_hidden()
            .border_b_1()
            .border_color(rgb(C_BORDER))
            .children((0..self.tabs.len()).map(|i| self.tab_chip(i, cx)))
            .child(
                div()
                    .id("tab-add")
                    .w(px(28.))
                    .h(px(28.))
                    .ml(px(4.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.add_local();
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .size(px(12.))
                            .data(icons::PLUS)
                            .text_color(rgb(C_MUTED)),
                    ),
            )
            .into_any_element()
    }

    fn terminal(&self) -> AnyElement {
        let styled =
            StyledText::new(self.scene_text.clone()).with_highlights(self.scene_highlights.clone());
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .pt(px(8.))
            .px(px(12.))
            .font_family("Consolas")
            .text_size(px(14.))
            .line_height(px(18.))
            .child(styled)
            .into_any_element()
    }

    fn status_bar(&self) -> AnyElement {
        let tab = self.tabs.get(self.active);
        let (name, ns, kind, color) = match tab {
            Some(t) => (
                t.name.as_str(),
                t.namespace.clone().unwrap_or_default(),
                t.kind,
                t.color.unwrap_or(C_ACCENT),
            ),
            None => ("—", String::new(), TabKind::Local, C_ACCENT),
        };
        let mut bar = div()
            .h(px(26.))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(12.))
            .border_t_1()
            .border_color(rgb(C_BORDER))
            .text_size(px(11.))
            .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(rgb(color)))
            .child(div().text_color(rgb(C_TEXT)).child(name.to_string()));

        let k = |label: &str| -> AnyElement {
            div()
                .text_size(px(10.5))
                .text_color(rgb(C_FAINT))
                .child(label.to_string())
                .into_any_element()
        };
        let v = |value: String| -> AnyElement {
            div()
                .text_size(px(10.5))
                .text_color(rgb(C_MUTED))
                .child(value)
                .into_any_element()
        };

        if kind == TabKind::Local {
            bar = bar.child(k("· shell")).child(v("本机 BusyBox".to_string()));
        } else {
            bar = bar
                .child(k("· ctx"))
                .child(v("demo-ctx".to_string()))
                .child(k("· ns"))
                .child(v(if ns.is_empty() {
                    "default".to_string()
                } else {
                    ns
                }))
                .child(k("· kubectl"))
                .child(v("1.31.6".to_string()));
        }

        bar.child(div().flex_1())
            .child(v("1 / 1".to_string()))
            .into_any_element()
    }

    fn palette(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut panel = div()
            .id("palette-panel")
            .w(px(640.))
            .mt(px(84.))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(rgb(C_SURFACE))
            .border_1()
            .border_color(rgb(C_BORDER_STRONG))
            .shadow_lg()
            .overflow_hidden()
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .h(px(46.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(14.))
                    .child(
                        svg()
                            .size(px(14.))
                            .data(icons::SEARCH)
                            .text_color(rgb(C_MUTED)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .text_color(rgb(C_MUTED))
                            .child("搜索标签、连接或命令…"),
                    )
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(rgb(C_BORDER_STRONG))
                            .text_size(px(10.))
                            .text_color(rgb(C_MUTED))
                            .child("Esc"),
                    ),
            )
            .child(div().h(px(1.)).bg(rgb(C_BORDER)))
            .child(
                div()
                    .px(px(14.))
                    .pt(px(10.))
                    .pb(px(4.))
                    .text_size(px(10.))
                    .text_color(rgb(C_FAINT))
                    .child("命令"),
            );

        for (i, entry) in PALETTE.iter().enumerate() {
            let selected = i == 0;
            let row = div()
                .id(("palette-row", i))
                .mx(px(8.))
                .h(px(42.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(C_SURFACE_HOVER)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_pal_cmd(entry.cmd);
                    cx.notify();
                }))
                .child(
                    svg()
                        .size(px(14.))
                        .data(entry.icon)
                        .text_color(rgb(if selected { C_ACCENT } else { C_MUTED })),
                )
                .child(div().text_size(px(12.5)).child(entry.title))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(C_MUTED))
                        .child(entry.subtitle),
                )
                .child(div().flex_1());

            let row = if selected {
                row.bg(rgba(C_ACCENT_SOFT))
                    .border_l_2()
                    .border_color(rgb(C_ACCENT))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(C_MUTED))
                            .child(entry.hint),
                    )
            } else if !entry.hint.is_empty() {
                row.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(C_FAINT))
                        .child(entry.hint),
                )
            } else {
                row
            };

            panel = panel.child(row);
        }

        panel = panel.child(
            div()
                .h(px(34.))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .border_t_1()
                .border_color(rgb(C_BORDER))
                .text_size(px(10.))
                .text_color(rgb(C_FAINT))
                .child("↑↓ 选择")
                .child("↵ 执行")
                .child("Esc 关闭"),
        );

        div()
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .bg(rgba(0x000000a0))
            .id("palette-backdrop")
            .on_click(cx.listener(|this, _, _, cx| {
                this.palette_open = false;
                cx.notify();
            }))
            .child(panel)
            .with_animation(
                ("palette-fade", self.palette_epoch),
                Animation::new(Duration::from_millis(130)).with_easing(ease_out_quint()),
                |el, delta| el.opacity(delta),
            )
            .into_any_element()
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(C_BG))
            .text_color(rgb(C_TEXT))
            .font_family("Segoe UI")
            .overflow_hidden()
            .child(self.titlebar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.rail(cx))
                    .child(self.sidebar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(self.tab_strip(cx))
                            .child(self.terminal())
                            .child(self.status_bar()),
                    ),
            );

        if self.palette_open {
            root = root.child(self.palette(cx));
        }
        root
    }
}

fn log(msg: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let path = exe.with_file_name("gpui.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "{msg}");
        }
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        log(&format!("PANIC: {info}"));
    }));
    log("startup");

    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("kubeterm — GPUI".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                window_min_size: Some(size(px(720.), px(480.))),
                ..Default::default()
            },
            |_, cx| cx.new(|_| Workbench::new()),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
        log("window opened");
    });
}
