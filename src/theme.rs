//! The app's visual language, derived from the selected terminal scheme the way
//! motty does it: chrome colours are mixes of the scheme background towards white
//! (dark schemes) or black (light schemes), so one scheme re-skins the whole window.
//! The terminal grid consumes `TermPalette` through its own canvas.
//!
//! The ladder is deliberate: `window_bg` (the terminal) < `bar_bg` (tab strip) <
//! `surface` (dialogs) < `surface_hover` < `surface_active`. Borders are two
//! strengths: `border` for hairlines inside a surface, `border_strong` for the edge
//! of a floating dialog. Accents come from the scheme's ANSI blue so the chrome and
//! the terminal always belong to the same palette.

use egui::{Color32, CornerRadius, FontId, Margin, Shadow, Stroke, TextStyle};

use crate::schemes::{luminance, Scheme};

#[derive(Clone, Debug, PartialEq)]
pub struct TermPalette {
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub cursor: [u8; 3],
    pub ansi: [[u8; 3]; 16],
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub dark: bool,
    /// The terminal background, also the window/panel background.
    pub window_bg: Color32,
    /// The window bar (tab strip) colour, a touch above the terminal background.
    pub bar_bg: Color32,
    /// A hairline highlight at the top edge of the tab strip.
    pub bar_top: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub surface_active: Color32,
    pub field_bg: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_soft: Color32,
    pub accent_prompt: Color32,
    pub on_accent: Color32,
    /// The terminal grid's own surface (design: #11141A), distinct from the
    /// floating islands' `surface` (#13161D).
    pub terminal_bg: Color32,
    // Semantic badge tokens from the design specification.
    pub green_fg: Color32,
    pub green_bg: Color32,
    pub green_bd: Color32,
    pub amber_fg: Color32,
    pub amber_bg: Color32,
    pub amber_bd: Color32,
    pub blue_fg: Color32,
    pub blue_bg: Color32,
    pub blue_bd: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub tab_hover: Color32,
    pub tab_active: Color32,
    pub tab_close_hot: Color32,
    pub status_bg: Color32,
    pub divider: Color32,
    pub scrollbar_track: Color32,
    pub scrollbar_thumb: Color32,
    pub scrollbar_thumb_hover: Color32,
    pub term: TermPalette,
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let blend = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [blend(a[0], b[0]), blend(a[1], b[1]), blend(a[2], b[2])]
}

fn rgb(color: [u8; 3]) -> Color32 {
    Color32::from_rgb(color[0], color[1], color[2])
}

fn rgb_of(color: Color32) -> [u8; 3] {
    [color.r(), color.g(), color.b()]
}

impl Theme {
    /// The Floating-Island design tokens from
    /// `docs/gemini_generated/ui_design_specification.md`: one fixed dark chrome
    /// palette (canvas #0D1015, island #13161D, terminal #11141A, …). The terminal
    /// ANSI colours and cursor still come from the selected scheme so power users
    /// can keep their colour scheme for command output.
    pub fn from_scheme(scheme: &Scheme) -> Theme {
        let rgb8 = |r: u8, g: u8, b: u8| Color32::from_rgb(r, g, b);
        let accent = rgb8(0x3B, 0x82, 0xF6);
        Theme {
            dark: true,
            window_bg: rgb8(0x0D, 0x10, 0x15),
            bar_bg: rgb8(0x0D, 0x10, 0x15),
            bar_top: rgb8(0x1F, 0x24, 0x2E),
            surface: rgb8(0x13, 0x16, 0x1D),
            surface_hover: rgb8(0x1A, 0x1F, 0x28),
            surface_active: rgb8(0x1E, 0x23, 0x2D),
            field_bg: rgb8(0x18, 0x1C, 0x24),
            border: rgb8(0x24, 0x29, 0x34),
            border_strong: rgb8(0x2C, 0x33, 0x42),
            text: rgb8(0xE6, 0xED, 0xF3),
            muted: rgb8(0x8B, 0x94, 0x9E),
            faint: rgb8(0x63, 0x6C, 0x78),
            accent,
            accent_hover: rgb8(0x56, 0x96, 0xF8),
            accent_soft: Theme::alpha(accent, 40),
            accent_prompt: rgb8(0x58, 0xA6, 0xFF),
            on_accent: Color32::WHITE,
            terminal_bg: rgb8(0x11, 0x14, 0x1A),
            green_fg: rgb8(0x4A, 0xDE, 0x80),
            green_bg: rgb8(0x14, 0x30, 0x22),
            green_bd: rgb8(0x1F, 0x4D, 0x36),
            amber_fg: rgb8(0xF5, 0x9E, 0x0B),
            amber_bg: rgb8(0x30, 0x24, 0x13),
            amber_bd: rgb8(0x52, 0x3B, 0x1B),
            blue_fg: rgb8(0x60, 0xA5, 0xFA),
            blue_bg: rgb8(0x15, 0x28, 0x42),
            blue_bd: rgb8(0x22, 0x41, 0x6B),
            danger: rgb8(0xE5, 0x48, 0x4D),
            success: rgb8(0x4A, 0xDE, 0x80),
            warning: rgb8(0xF5, 0x9E, 0x0B),
            tab_hover: rgb8(0x1A, 0x1F, 0x28),
            tab_active: rgb8(0x1E, 0x23, 0x2D),
            tab_close_hot: rgb8(0x2C, 0x33, 0x42),
            status_bg: rgb8(0x13, 0x16, 0x1D),
            divider: rgb8(0x1F, 0x24, 0x2E),
            scrollbar_track: rgb8(0x11, 0x14, 0x1A),
            scrollbar_thumb: rgb8(0x2C, 0x33, 0x42),
            scrollbar_thumb_hover: rgb8(0x3E, 0x4A, 0x5E),
            term: TermPalette {
                background: [0x11, 0x14, 0x1A],
                foreground: [0xE6, 0xED, 0xF3],
                cursor: scheme.cursor,
                ansi: scheme.ansi,
            },
        }
    }

    /// The same colour with an explicit alpha channel (for soft accents and
    /// badges that have to let the surface underneath show through).
    pub fn alpha(color: Color32, alpha: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
    }

    /// The floating-dialog shadow; soft and wide so the card reads as lifted.
    pub fn modal_shadow(&self) -> Shadow {
        if self.dark {
            Shadow {
                offset: [0, 18],
                blur: 48,
                spread: 0,
                color: Color32::from_black_alpha(150),
            }
        } else {
            Shadow {
                offset: [0, 14],
                blur: 36,
                spread: 0,
                color: Color32::from_black_alpha(55),
            }
        }
    }
}

/// Installs the egui look that goes with the scheme. Terminal text is not egui.
pub fn install(ctx: &egui::Context, theme: &Theme) {
    ctx.set_theme(if theme.dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    let mut style = (*ctx.global_style()).clone();

    let mut visuals = if theme.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.override_text_color = Some(theme.text);
    visuals.panel_fill = theme.bar_bg;
    visuals.window_fill = theme.surface;
    visuals.window_stroke = Stroke::new(1.0_f32, theme.border_strong);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.window_shadow = theme.modal_shadow();
    visuals.popup_shadow = Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    visuals.extreme_bg_color = theme.field_bg;
    visuals.text_edit_bg_color = Some(theme.field_bg);
    visuals.faint_bg_color = theme.surface;
    visuals.code_bg_color = theme.surface;
    visuals.hyperlink_color = theme.accent;
    visuals.warn_fg_color = theme.warning;
    visuals.error_fg_color = theme.danger;
    let accent = rgb_of(theme.accent);
    visuals.selection.bg_fill =
        Color32::from_rgba_unmultiplied(accent[0], accent[1], accent[2], 70);
    visuals.selection.stroke = Stroke::new(1.0_f32, theme.accent);

    let radius = CornerRadius::same(7);
    let mut inactive = visuals.widgets.inactive;
    inactive.bg_fill = theme.surface;
    inactive.weak_bg_fill = theme.surface;
    inactive.bg_stroke = Stroke::new(1.0_f32, theme.border);
    inactive.fg_stroke = Stroke::new(1.0_f32, theme.text);
    inactive.corner_radius = radius;
    inactive.expansion = 0.0;
    visuals.widgets.inactive = inactive;

    let mut hovered = visuals.widgets.hovered;
    hovered.bg_fill = theme.surface_hover;
    hovered.weak_bg_fill = theme.surface_hover;
    hovered.bg_stroke = Stroke::new(1.0_f32, theme.border_strong);
    hovered.fg_stroke = Stroke::new(1.0_f32, theme.text);
    hovered.corner_radius = radius;
    hovered.expansion = 0.0;
    visuals.widgets.hovered = hovered;

    let mut active = visuals.widgets.active;
    active.bg_fill = theme.accent;
    active.weak_bg_fill = theme.accent;
    active.bg_stroke = Stroke::NONE;
    active.fg_stroke = Stroke::new(1.0_f32, theme.on_accent);
    active.corner_radius = radius;
    active.expansion = 0.0;
    visuals.widgets.active = active;

    let mut open = visuals.widgets.open;
    open.bg_fill = theme.surface_hover;
    open.weak_bg_fill = theme.surface_hover;
    open.bg_stroke = Stroke::new(1.0_f32, theme.border_strong);
    open.fg_stroke = Stroke::new(1.0_f32, theme.text);
    open.corner_radius = radius;
    visuals.widgets.open = open;

    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, theme.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, theme.text);

    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.scroll.floating = true;
    style.spacing.scroll.bar_width = 8.0;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_uses_the_floating_island_design_tokens() {
        let scheme = crate::schemes::by_id("tokyo-night").unwrap();
        let theme = Theme::from_scheme(&scheme);
        assert!(theme.dark);
        assert_eq!(theme.window_bg, Color32::from_rgb(0x0D, 0x10, 0x15));
        assert_eq!(theme.surface, Color32::from_rgb(0x13, 0x16, 0x1D));
        assert_eq!(theme.terminal_bg, Color32::from_rgb(0x11, 0x14, 0x1A));
        assert_eq!(theme.surface_hover, Color32::from_rgb(0x1A, 0x1F, 0x28));
        assert_eq!(theme.surface_active, Color32::from_rgb(0x1E, 0x23, 0x2D));
        assert_eq!(theme.field_bg, Color32::from_rgb(0x18, 0x1C, 0x24));
        assert_eq!(theme.border, Color32::from_rgb(0x24, 0x29, 0x34));
        assert_eq!(theme.border_strong, Color32::from_rgb(0x2C, 0x33, 0x42));
        assert_eq!(theme.text, Color32::from_rgb(0xE6, 0xED, 0xF3));
        assert_eq!(theme.muted, Color32::from_rgb(0x8B, 0x94, 0x9E));
        assert_eq!(theme.faint, Color32::from_rgb(0x63, 0x6C, 0x78));
        assert_eq!(theme.accent, Color32::from_rgb(0x3B, 0x82, 0xF6));
        assert_eq!(theme.tab_active, Color32::from_rgb(0x1E, 0x23, 0x2D));
        assert_eq!(theme.divider, Color32::from_rgb(0x1F, 0x24, 0x2E));
        assert_eq!(theme.green_fg, Color32::from_rgb(0x4A, 0xDE, 0x80));
        assert_eq!(theme.amber_fg, Color32::from_rgb(0xF5, 0x9E, 0x0B));
        assert_eq!(theme.blue_fg, Color32::from_rgb(0x60, 0xA5, 0xFA));
    }

    #[test]
    fn terminal_colours_still_come_from_the_scheme() {
        let scheme = crate::schemes::by_id("dracula").unwrap();
        let theme = Theme::from_scheme(&scheme);
        assert_eq!(theme.term.ansi, scheme.ansi);
        assert_eq!(theme.term.cursor, scheme.cursor);
        // the grid surface is the design's terminal token, not the scheme bg
        assert_eq!(theme.term.background, [0x11, 0x14, 0x1A]);
        assert_eq!(theme.term.foreground, [0xE6, 0xED, 0xF3]);
    }

    #[test]
    fn every_builtin_scheme_gives_the_same_chrome() {
        let first = Theme::from_scheme(&crate::schemes::builtin()[0]);
        for scheme in crate::schemes::builtin() {
            let theme = Theme::from_scheme(&scheme);
            assert_eq!(theme.window_bg, first.window_bg);
            assert_eq!(theme.accent, first.accent);
            assert_eq!(theme.term.ansi, scheme.ansi);
        }
    }
}
