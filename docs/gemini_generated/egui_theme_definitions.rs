use egui::{Color32, CornerRadius, FontId, Frame, Margin, Stroke, TextStyle, Visuals};

pub struct Theme;

impl Theme {
    // Surfaces
    pub const BG_CANVAS: Color32 = Color32::from_rgb(0x0D, 0x10, 0x15);
    pub const BG_ISLAND: Color32 = Color32::from_rgb(0x13, 0x16, 0x1D);
    pub const BG_TERMINAL: Color32 = Color32::from_rgb(0x11, 0x14, 0x1A);
    pub const BG_INPUT: Color32 = Color32::from_rgb(0x18, 0x1C, 0x24);
    pub const BG_HOVER: Color32 = Color32::from_rgb(0x1A, 0x1F, 0x28);
    pub const BG_SELECTED: Color32 = Color32::from_rgb(0x1E, 0x23, 0x2D);

    // Borders
    pub const BORDER_ISLAND: Color32 = Color32::from_rgb(0x24, 0x29, 0x34);
    pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x1F, 0x24, 0x2E);
    pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x2C, 0x33, 0x42);

    // Text
    pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xE6, 0xED, 0xF3);
    pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0x8B, 0x94, 0x9E);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x63, 0x6C, 0x78);

    // Accent
    pub const ACCENT_PRIMARY: Color32 = Color32::from_rgb(0x3B, 0x82, 0xF6);
    pub const ACCENT_PROMPT: Color32 = Color32::from_rgb(0x58, 0xA6, 0xFF);

    // Semantic: Green (Prod / Running / Ready)
    pub const GREEN_FG: Color32 = Color32::from_rgb(0x4A, 0xDE, 0x80);
    pub const GREEN_DOT: Color32 = Color32::from_rgb(0x22, 0xC5, 0x5E);
    pub const GREEN_BG: Color32 = Color32::from_rgb(0x14, 0x30, 0x22);
    pub const GREEN_BD: Color32 = Color32::from_rgb(0x1F, 0x4D, 0x36);

    // Semantic: Amber (Staging)
    pub const AMBER_FG: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);
    pub const AMBER_BG: Color32 = Color32::from_rgb(0x30, 0x24, 0x13);
    pub const AMBER_BD: Color32 = Color32::from_rgb(0x52, 0x3B, 0x1B);

    // Semantic: Blue (Testing)
    pub const BLUE_FG: Color32 = Color32::from_rgb(0x60, 0xA5, 0xFA);
    pub const BLUE_BG: Color32 = Color32::from_rgb(0x15, 0x28, 0x42);
    pub const BLUE_BD: Color32 = Color32::from_rgb(0x22, 0x41, 0x6B);

    // Metrics
    pub const GUTTER: i8 = 6;
    pub const WINDOW_PAD: i8 = 8;
    pub const ISLAND_RADIUS: u8 = 8;
    pub const CONTROL_RADIUS: u8 = 6;

    pub fn apply(ctx: &egui::Context) {
        let mut visuals = Visuals::dark();
        visuals.panel_fill = Self::BG_CANVAS;
        visuals.window_fill = Self::BG_ISLAND;
        visuals.extreme_bg_color = Self::BG_INPUT;
        visuals.faint_bg_color = Self::BG_HOVER;
        visuals.override_text_color = Some(Self::TEXT_PRIMARY);

        visuals.selection.bg_fill = Self::ACCENT_PRIMARY.gamma_multiply(0.25);
        visuals.selection.stroke = Stroke::new(1.0, Self::ACCENT_PRIMARY);

        visuals.widgets.noninteractive.bg_fill = Color32::TRANSPARENT;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Self::BORDER_SUBTLE);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, Self::TEXT_SECONDARY);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(Self::CONTROL_RADIUS);

        visuals.widgets.inactive.bg_fill = Color32::TRANSPARENT;
        visuals.widgets.inactive.bg_stroke = Stroke::NONE;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, Self::TEXT_SECONDARY);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(Self::CONTROL_RADIUS);

        visuals.widgets.hovered.bg_fill = Self::BG_HOVER;
        visuals.widgets.hovered.bg_stroke = Stroke::NONE;
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Self::TEXT_PRIMARY);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(Self::CONTROL_RADIUS);

        visuals.widgets.active.bg_fill = Self::BG_SELECTED;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, Self::BORDER_STRONG);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, Self::TEXT_PRIMARY);
        visuals.widgets.active.corner_radius = CornerRadius::same(Self::CONTROL_RADIUS);

        ctx.set_visuals(visuals);

        let mut style = (*ctx.style()).clone();
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(14.0));
        style.text_styles.insert(TextStyle::Body, FontId::proportional(13.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
        style.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.0));
        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        ctx.set_style(style);
    }

    /// 通用悬浮圆角岛屿容器
    pub fn island_frame() -> Frame {
        Frame::new()
            .fill(Self::BG_ISLAND)
            .stroke(Stroke::new(1.0, Self::BORDER_ISLAND))
            .corner_radius(CornerRadius::same(Self::ISLAND_RADIUS))
            .inner_margin(Margin::ZERO)
    }

    /// 终端主区域容器
    pub fn terminal_frame() -> Frame {
        Frame::new()
            .fill(Self::BG_TERMINAL)
            .stroke(Stroke::new(1.0, Self::BORDER_ISLAND))
            .corner_radius(CornerRadius::same(Self::ISLAND_RADIUS))
            .inner_margin(Margin::ZERO)
    }
}