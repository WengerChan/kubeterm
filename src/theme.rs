//! The app's visual language: one quiet dark palette and the egui styling that
//! carries it. The terminal grid has its own palette in `canvas.rs`; its background
//! matches `WINDOW_BG` so the active tab flows into the terminal.

use egui::{Color32, CornerRadius, FontId, Margin, Shadow, Stroke, TextStyle};

pub const WINDOW_BG: Color32 = Color32::from_rgb(11, 14, 20);
pub const BAR_BG: Color32 = Color32::from_rgb(15, 19, 27);
pub const SURFACE: Color32 = Color32::from_rgb(23, 29, 40);
pub const SURFACE_HOVER: Color32 = Color32::from_rgb(33, 41, 56);
pub const BORDER: Color32 = Color32::from_rgb(35, 43, 58);
pub const TEXT: Color32 = Color32::from_rgb(214, 220, 232);
pub const MUTED: Color32 = Color32::from_rgb(132, 143, 162);
pub const ACCENT: Color32 = Color32::from_rgb(99, 148, 240);
pub const DANGER: Color32 = Color32::from_rgb(230, 112, 120);
pub const SUCCESS: Color32 = Color32::from_rgb(132, 205, 150);

pub fn install(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut style = (*ctx.global_style()).clone();

    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = BAR_BG;
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_shadow = Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    visuals.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(100),
    };
    visuals.extreme_bg_color = WINDOW_BG;
    visuals.faint_bg_color = Color32::from_rgb(19, 24, 33);
    visuals.code_bg_color = SURFACE;
    visuals.hyperlink_color = ACCENT;
    visuals.warn_fg_color = Color32::from_rgb(230, 190, 120);
    visuals.error_fg_color = DANGER;
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(99, 148, 240, 70);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);

    let radius = CornerRadius::same(6);
    let mut inactive = visuals.widgets.inactive;
    inactive.bg_fill = SURFACE;
    inactive.weak_bg_fill = SURFACE;
    inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    inactive.corner_radius = radius;
    inactive.expansion = 0.0;
    visuals.widgets.inactive = inactive;

    let mut hovered = visuals.widgets.hovered;
    hovered.bg_fill = SURFACE_HOVER;
    hovered.weak_bg_fill = SURFACE_HOVER;
    hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(58, 71, 93));
    hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    hovered.corner_radius = radius;
    hovered.expansion = 0.0;
    visuals.widgets.hovered = hovered;

    let mut active = visuals.widgets.active;
    active.bg_fill = ACCENT;
    active.weak_bg_fill = ACCENT;
    active.bg_stroke = Stroke::NONE;
    active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    active.corner_radius = radius;
    active.expansion = 0.0;
    visuals.widgets.active = active;

    let mut open = visuals.widgets.open;
    open.bg_fill = SURFACE_HOVER;
    open.weak_bg_fill = SURFACE_HOVER;
    open.bg_stroke = Stroke::new(1.0_f32, BORDER);
    open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    open.corner_radius = radius;
    visuals.widgets.open = open;

    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);

    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(8);
    style.text_styles = [
        (TextStyle::Body, FontId::proportional(13.5)),
        (TextStyle::Button, FontId::proportional(13.5)),
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
        (TextStyle::Heading, FontId::proportional(17.0)),
    ]
    .into();

    ctx.set_global_style(style);
}
