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
// Reference-image palette (2026-12-16): dark navy, cool blue, green/orange badges.
const C_BG: u32 = 0x0c0f18;
const C_TOPBAR: u32 = 0x111924;
const C_SIDEBAR: u32 = 0x0e1622;
const C_CARD: u32 = 0x111a28;
const C_CARD_HOVER: u32 = 0x162235;
const C_CARD_BORDER: u32 = 0x24334a;
const C_TEXT: u32 = 0xd6dded;
const C_MUTED: u32 = 0x8b98ae;
const C_FAINT: u32 = 0x5f6d84;
const C_ACCENT: u32 = 0x5ea7ff;
const C_BORDER: u32 = 0x1d2839;
const C_BORDER_STRONG: u32 = 0x33445c;
const C_SURFACE: u32 = 0x151f2e;
const C_SURFACE_HOVER: u32 = 0x1c2a3e;
const C_FIELD: u32 = 0x0f1825;
const C_TAB_HOVER: u32 = 0x141f2d;
const C_TAB_ACTIVE: u32 = 0x162130;
const C_ACCENT_SOFT: u32 = 0x5ea7ff26;
const C_ACCENT_RAIL: u32 = 0x5ea7ff22;
const C_WHITE_HOVER: u32 = 0xffffff0d;
const C_WHITE_HOVER_MORE: u32 = 0xffffff14;
const C_CLOSE_HOVER: u32 = 0xd5232f;
const C_CYAN: u32 = 0x7dcfff;
const C_GREEN: u32 = 0x5dd68b;
const C_ORANGE: u32 = 0xe0a15f;
const C_DANGER: u32 = 0xf7768e;
const C_WARNING: u32 = 0xe0af68;
const C_GREEN_BG: u32 = 0x123a2c;
const C_ORANGE_BG: u32 = 0x3a2c1c;
const C_BLUE_BG: u32 = 0x173957;

const CHROME_H: f32 = 58.;
const TAB_STRIP_H: f32 = 38.;
const RAIL_W: f32 = 40.;
const SIDEBAR_W: f32 = 344.;
const SIDEBAR_HEADER_H: f32 = 44.;
const CHROME_SIDE: f32 = 240.;
const CAPTION_W: f32 = 40.;
const SIDEBAR_TOGGLE_W: f32 = 30.;
const STATUS_H: f32 = 32.;

const SCENE: &str = "\x1b[38;2;90;166;255m⎈ \x1b[38;2;122;162;247mdemo-ctx (kube-system)\x1b[0m ~ # kubectl get pods -n kube-system\nNAME                               READY   STATUS    RESTARTS   AGE\n\x1b[38;2;124;200;255mcoredns-6f6b679f8f-4t8lq\x1b[0m           1/1    \x1b[38;2;126;224;160m\x1b[48;2;18;58;44m Running \x1b[0m  0          18d\n\x1b[38;2;124;200;255metcd-demo-control-plane\x1b[0m            1/1    \x1b[38;2;126;224;160m\x1b[48;2;18;58;44m Running \x1b[0m  0          18d\n\x1b[38;2;124;200;255mkube-apiserver-demo-control-plane\x1b[0m  1/1    \x1b[38;2;126;224;160m\x1b[48;2;18;58;44m Running \x1b[0m  0          18d\n\x1b[38;2;124;200;255mkube-controller-manager-demo\x1b[0m       1/1    \x1b[38;2;126;224;160m\x1b[48;2;18;58;44m Running \x1b[0m  0          18d\nkube-scheduler-demo                1/1    \x1b[38;2;126;224;160m\x1b[48;2;18;58;44m Running \x1b[0m  0          18d\n\n\x1b[38;2;90;166;255m⎈ \x1b[38;2;122;162;247mdemo-ctx (kube-system)\x1b[0m ~ # kubectl get nodes\nNAME                 STATUS   ROLES           AGE   VERSION\ndemo-control-plane  \x1b[38;2;126;224;160m\x1b[48;2;18;58;44m Ready \x1b[0m    control-plane   18d   v1.31.6\ndemo-worker-01      \x1b[38;2;126;224;160m\x1b[48;2;18;58;44m Ready \x1b[0m    <none>          18d   v1.31.6\n\n\x1b[38;2;90;166;255m⎈ \x1b[38;2;122;162;247mdemo-ctx (kube-system)\x1b[0m ~ # kubectl █ get services -n kube-system\n";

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
struct ConnCardSpec {
    name: &'static str,
    badge: &'static str,
    badge_fg: u32,
    badge_bg: u32,
    dot: u32,
    ctx: &'static str,
    ns: &'static str,
    pods: &'static str,
}

const CONN_CARDS: [ConnCardSpec; 3] = [
    ConnCardSpec { name: "生产集群 A", badge: "Prod", badge_fg: C_GREEN, badge_bg: C_GREEN_BG, dot: C_GREEN, ctx: "demo-ctx", ns: "kube-system", pods: "14/14 Pods · 22ms" },
    ConnCardSpec { name: "预发环境", badge: "Staging", badge_fg: C_ORANGE, badge_bg: C_ORANGE_BG, dot: C_ORANGE, ctx: "demo-ctx", ns: "staging", pods: "8/8 Pods" },
    ConnCardSpec { name: "测试集群", badge: "Testing", badge_fg: 0x69c0ff, badge_bg: C_BLUE_BG, dot: 0x69c0ff, ctx: "demo-ctx", ns: "default", pods: "4/4 Pods" },
];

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
    active_conn: usize,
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
    let mut fg: Option<u32> = None;
    let mut bg: Option<u32> = None;
    let mut add = |s: &str, fg: Option<u32>, bg: Option<u32>| {
        if s.is_empty() {
            return;
        }
        let start = text.len();
        text.push_str(s);
        if fg.is_some() || bg.is_some() {
            highlights.push((
                start..text.len(),
                HighlightStyle {
                    color: fg.map(|c| rgb(c).into()),
                    background_color: bg.map(|c| rgb(c).into()),
                    ..Default::default()
                },
            ));
        }
    };

    for (i, seg) in SCENE.split('\u{1b}').enumerate() {
        if i == 0 {
            if !seg.is_empty() {
                add(seg, fg, bg);
            }
            continue;
        }
        let Some(pos) = seg.find('m') else { continue };
        let code = seg[..pos].strip_prefix('[').unwrap_or(&seg[..pos]);
        let tail = &seg[pos + 1..];
        if code == "0" {
            fg = None;
            bg = None;
        } else {
            let parts: Vec<&str> = code.split(';').collect();
            if parts.len() == 5 {
                let r = parts[2].parse::<u32>().unwrap_or(0);
                let g = parts[3].parse::<u32>().unwrap_or(0);
                let b = parts[4].parse::<u32>().unwrap_or(0);
                let c = (r << 16) | (g << 8) | b;
                if parts[0] == "38" {
                    fg = Some(c);
                } else if parts[0] == "48" {
                    bg = Some(c);
                }
            }
        }
        if !tail.is_empty() {
            add(tail, fg, bg);
        }
    }
    add("█", Some(C_TEXT), None);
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
            active_conn: 0,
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

fn kube_mark(size: f32) -> AnyElement {
    div()
        .w(px(size))
        .h(px(size))
        .rounded_full()
        .bg(rgb(C_ACCENT))
        .flex()
        .justify_center()
        .items_center()
        .child(
            svg()
                .size(px(size * 0.8))
                .data(icons::KUBE_WHEEL)
                .text_color(rgb(0xffffff)),
        )
        .into_any_element()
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
            .gap(px(8.))
            .pl(px(14.))
            .window_control_area(WindowControlArea::Drag)
            .child(kube_mark(26.))
            .child(
                div()
                    .text_size(px(15.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("kubeterm"),
            )
            .child(
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(7.))
                    .bg(rgb(0x1c2636))
                    .text_size(px(10.5))
                    .text_color(rgb(C_MUTED))
                    .child("v0.1.0"),
            );

        let pill = div()
            .id("command-pill")
            .w(px(320.))
            .h(px(32.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .bg(rgb(C_FIELD))
            .border_1()
            .border_color(rgb(C_BORDER))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(C_BORDER_STRONG)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_palette();
                cx.notify();
            }))
            .child(svg().size(px(14.)).data(icons::SEARCH).text_color(rgb(C_MUTED)))
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.5))
                    .text_color(rgb(C_MUTED))
                    .whitespace_nowrap()
                    .child("搜索会话..."),
            )
            .child(
                div()
                    .text_size(px(10.5))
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
            .w(px(32.))
            .h(px(32.))
            .flex()
            .justify_center()
            .items_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_sidebar();
                cx.notify();
            }))
            .child(
                svg()
                    .size(px(17.))
                    .data(icons::SIDEBAR)
                    .text_color(if open { rgb(C_ACCENT) } else { rgb(C_MUTED) }),
            );

        let top_icons = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(toggle)
            .child(
                div()
                    .id("top-split")
                    .w(px(32.))
                    .h(px(32.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .child(
                        svg()
                            .size(px(16.))
                            .data(icons::SPLIT_RIGHT)
                            .text_color(rgb(C_MUTED)),
                    ),
            )
            .child(
                div()
                    .id("top-settings")
                    .w(px(32.))
                    .h(px(32.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .child(svg().size(px(16.)).data(icons::SETTINGS).text_color(rgb(C_MUTED))),
            );

        let right = div()
            .w(px(CHROME_SIDE))
            .h_full()
            .flex()
            .items_center()
            .justify_end()
            .child(top_icons)
            .child(div().w(px(1.)).h(px(20.)).mx(px(8.)).bg(rgb(C_BORDER)))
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
            .bg(rgb(C_TOPBAR))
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

    fn conn_card(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let card = &CONN_CARDS[i];
        let selected = i == self.active_conn;
        div()
            .id(("conn-card", i))
            .mx(px(12.))
            .h(px(88.))
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(px(10.))
            .border_1()
            .bg(rgb(if selected { C_CARD_HOVER } else { C_CARD }))
            .border_color(rgb(if selected {
                C_BORDER_STRONG
            } else {
                C_CARD_BORDER
            }))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(C_BORDER_STRONG)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active_conn = i;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(kube_mark(20.))
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(card.name),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(7.))
                            .bg(rgb(card.badge_bg))
                            .text_color(rgb(card.badge_fg))
                            .text_size(px(10.5))
                            .child(card.badge),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(7.)).h(px(7.)).rounded_full().bg(rgb(card.dot)))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(C_MUTED))
                            .whitespace_nowrap()
                            .child(format!("ctx: {} · ns: {}", card.ctx, card.ns)),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(C_MUTED))
                    .child(card.pods),
            )
            .into_any_element()
    }

    fn sidebar_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .h(px(SIDEBAR_HEADER_H))
            .flex_none()
            .flex()
            .items_center()
            .px(px(14.))
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(15.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("连接"),
            )
            .child(div().text_size(px(12.5)).text_color(rgb(C_MUTED)).child("(3)"))
            .child(div().flex_1())
            .child(
                div()
                    .id("conn-add")
                    .w(px(24.))
                    .h(px(24.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.add_local();
                        cx.notify();
                    }))
                    .child(svg().size(px(15.)).data(icons::PLUS).text_color(rgb(C_MUTED))),
            )
            .child(
                div()
                    .id("conn-refresh")
                    .w(px(24.))
                    .h(px(24.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .child(svg().size(px(15.)).data(icons::REFRESH).text_color(rgb(C_MUTED))),
            )
            .child(
                div()
                    .id("conn-swap")
                    .w(px(24.))
                    .h(px(24.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .child(svg().size(px(15.)).data(icons::SWAP).text_color(rgb(C_MUTED))),
            );

        let search = div()
            .mx(px(12.))
            .mt(px(2.))
            .mb(px(10.))
            .h(px(34.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(8.))
            .bg(rgb(C_FIELD))
            .border_1()
            .border_color(rgb(C_BORDER))
            .child(svg().size(px(14.)).data(icons::SEARCH).text_color(rgb(C_MUTED)))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(C_MUTED))
                    .child("过滤连接..."),
            );

        let import = div()
            .id("import-kubeconfig")
            .mx(px(12.))
            .mb(px(10.))
            .h(px(40.))
            .flex()
            .justify_center()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(C_CARD_BORDER))
            .bg(rgb(C_CARD))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(C_BORDER_STRONG)))
            .child(svg().size(px(15.)).data(icons::UPLOAD).text_color(rgb(C_TEXT)))
            .child(div().text_size(px(12.5)).child("导入 kubeconfig"));

        let footer = div()
            .h(px(34.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .border_t_1()
            .border_color(rgb(C_BORDER))
            .child(svg().size(px(15.)).data(icons::SETTINGS).text_color(rgb(C_MUTED)))
            .child(svg().size(px(14.)).data(icons::LOGS).text_color(rgb(C_GREEN)))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(C_MUTED))
                    .child("14/14 Pods · 8/8 Pods"),
            );

        div()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(C_SIDEBAR))
            .border_r_1()
            .border_color(rgb(C_BORDER))
            .child(header)
            .child(search)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .children((0..CONN_CARDS.len()).map(|i| self.conn_card(i, cx))),
            )
            .child(import)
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
            TabKind::Cluster => icons::KUBE,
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
            .rounded(px(6.))
            .relative()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active = i;
                cx.notify();
            }))
            .child(if tab.kind == TabKind::Cluster { kube_mark(15.) } else { svg().size(px(15.)).data(icon).text_color(rgb(color)).into_any_element() })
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
            base.bg(rgb(C_TAB_ACTIVE)).border_1().border_color(rgb(C_BORDER_STRONG)).child(
                div()
                    .absolute()
                    .bottom(px(0.))
                    .left(px(0.))
                    .right(px(0.))
                    .h(px(2.))
                    .bg(rgb(C_ACCENT)),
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
            .px(px(12.))
            .gap(px(4.))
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
                    .child(svg().size(px(13.)).data(icons::PLUS).text_color(rgb(C_MUTED))),
            )
            .child(
                div()
                    .id("tab-split")
                    .w(px(28.))
                    .h(px(28.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(C_WHITE_HOVER_MORE)))
                    .child(svg().size(px(15.)).data(icons::SPLIT_RIGHT).text_color(rgb(C_MUTED))),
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
            .pt(px(14.))
            .px(px(16.))
            .font_family("Consolas")
            .text_size(px(15.))
            .line_height(px(24.))
            .text_color(rgb(C_TEXT))
            .child(styled)
            .into_any_element()
    }
    fn status_bar(&self) -> AnyElement {
        let item = |text: &'static str| {
            div()
                .text_size(px(11.))
                .text_color(rgb(0xc3cddd))
                .child(text)
        };
        div()
            .h(px(STATUS_H))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(18.))
            .px(px(18.))
            .border_t_1()
            .border_color(rgb(C_BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(rgb(C_GREEN)))
                    .child(div().text_size(px(11.)).child("Connected: demo-ctx (local)")),
            )
            .child(item("Namespace: kube-system"))
            .child(item("Shell: BusyBox"))
            .child(item("KBs: v1.31.6"))
            .child(item("Latency: 12ms"))
            .child(item("GPUI: 144 FPS"))
            .child(div().flex_1())
            .child(item("1/1 Panes"))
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
