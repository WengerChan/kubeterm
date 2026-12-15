//! GPUI workbench preview for kubeterm (branch experiment).

use std::io::Write;

use gpui::{
    App, AppContext as _, Bounds, Context, Render, TaskExt as _, TitlebarOptions, Window,
    WindowBounds, WindowControlArea, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

const BG: u32 = 0x1a1b26;
const TEXT: u32 = 0xc0caf5;
const MUTED: u32 = 0x848baa;
const BORDER: u32 = 0x33343e;
const ACCENT: u32 = 0x7aa2f7;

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

struct Probe;

impl Render for Probe {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family("Segoe UI")
            .child(
                div()
                    .h(px(40.))
                    .w_full()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .px(px(12.))
                            .window_control_area(WindowControlArea::Drag)
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("kubeterm GPUI probe"),
                            ),
                    )
                    .child(
                        div()
                            .id("minimize")
                            .w(px(46.))
                            .h_full()
                            .flex()
                            .justify_center()
                            .items_center()
                            .hover(|s| s.bg(gpui::rgba(0xffffff14)))
                            .window_control_area(WindowControlArea::Min)
                            .child("—"),
                    )
                    .child(
                        div()
                            .id("maximize")
                            .w(px(46.))
                            .h_full()
                            .flex()
                            .justify_center()
                            .items_center()
                            .hover(|s| s.bg(gpui::rgba(0xffffff14)))
                            .window_control_area(WindowControlArea::Max)
                            .child("▢"),
                    )
                    .child(
                        div()
                            .id("close")
                            .w(px(46.))
                            .h_full()
                            .flex()
                            .justify_center()
                            .items_center()
                            .hover(|s| s.bg(gpui::rgba(0xf7768eff)))
                            .window_control_area(WindowControlArea::Close)
                            .child("✕"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(22.))
                            .text_color(rgb(ACCENT))
                            .child("GPUI is alive on DirectX 11."),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child("Drag the title bar · double-click to maximize · traffic-light hit tests"),
                    ),
            )
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        log(&format!("PANIC: {info}"));
    }));
    log("startup");

    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(900.), px(560.)), cx);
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
            |_, cx| cx.new(|_| Probe),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
        log("window opened");
    });
}
