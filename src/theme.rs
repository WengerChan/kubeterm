//! The app's visual language: a quiet, light "paper" workspace that follows the
//! wireframe in `docs/ui/`. Chrome is deliberately monochrome — white paper, ink
//! text (#17181A), 1px rules — and the old blue accent is now ink too: selected
//! tab, session and connection are marked with a black outline instead.
//!
//! The terminal grid consumes `TermPalette` through its own canvas. The selected
//! terminal scheme still owns that palette (the default is the light GitHub
//! scheme), so command output can carry colour without changing the calm shell
//! around it.

use egui::{Color32, CornerRadius, FontId, Margin, Shadow, Stroke, TextStyle};

use crate::schemes::Scheme;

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
    /// The tab strip's surface inside the workspace. It stays white paper even
    /// when the terminal itself uses a dark palette.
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

fn rgb_of(color: Color32) -> [u8; 3] {
    [color.r(), color.g(), color.b()]
}

impl Theme {
    /// The minimal-paper tokens from `docs/ui/kubeterm-简约版.svg`: a white
    /// workspace, ink-black type, hairline borders and an ink accent (selected =
    /// black outline). The shell is always light; the selected terminal scheme
    /// still owns the terminal canvas, foreground, cursor and ANSI palette.
    pub fn from_scheme(scheme: &Scheme) -> Theme {
        let rgb8 = |r: u8, g: u8, b: u8| Color32::from_rgb(r, g, b);
        let accent = rgb8(0x17, 0x18, 0x1A);
        Theme {
            dark: false,
            window_bg: rgb8(0xFF, 0xFF, 0xFF),
            bar_bg: rgb8(0xFF, 0xFF, 0xFF),
            bar_top: rgb8(0xE4, 0xE5, 0xE2),
            surface: rgb8(0xFF, 0xFF, 0xFF),
            surface_hover: rgb8(0xF2, 0xF2, 0xEF),
            surface_active: rgb8(0xF3, 0xF3, 0xF0),
            field_bg: rgb8(0xFF, 0xFF, 0xFF),
            border: rgb8(0xDC, 0xDD, 0xD9),
            border_strong: rgb8(0x9A, 0x9E, 0x98),
            text: rgb8(0x17, 0x18, 0x1A),
            muted: rgb8(0x5E, 0x61, 0x66),
            faint: rgb8(0x97, 0x9B, 0x9F),
            accent,
            accent_hover: rgb8(0x00, 0x00, 0x00),
            accent_soft: Theme::alpha(accent, 22),
            accent_prompt: accent,
            on_accent: Color32::WHITE,
            terminal_bg: rgb8(0xFF, 0xFF, 0xFF),
            green_fg: rgb8(0x2E, 0x7D, 0x4F),
            green_bg: rgb8(0xEF, 0xF6, 0xF1),
            green_bd: rgb8(0xC7, 0xDD, 0xD0),
            amber_fg: rgb8(0x91, 0x5C, 0x00),
            amber_bg: rgb8(0xFA, 0xF4, 0xE6),
            amber_bd: rgb8(0xE5, 0xD3, 0xAE),
            blue_fg: accent,
            blue_bg: rgb8(0xEE, 0xF5, 0xFB),
            blue_bd: rgb8(0xBE, 0xD6, 0xEC),
            danger: rgb8(0xC9, 0x37, 0x2C),
            success: rgb8(0x2E, 0x7D, 0x4F),
            warning: rgb8(0x9A, 0x67, 0x00),
            tab_hover: rgb8(0xF2, 0xF2, 0xEF),
            tab_active: rgb8(0xF3, 0xF3, 0xF0),
            tab_close_hot: rgb8(0xE8, 0xE8, 0xE5),
            status_bg: rgb8(0xFF, 0xFF, 0xFF),
            divider: rgb8(0xE1, 0xE2, 0xDE),
            scrollbar_track: rgb8(0xFF, 0xFF, 0xFF),
            scrollbar_thumb: rgb8(0xC9, 0xCC, 0xC8),
            scrollbar_thumb_hover: rgb8(0x8D, 0x92, 0x97),
            term: TermPalette {
                background: scheme.background,
                foreground: scheme.foreground,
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

    /// A restrained paper shadow: just enough lift for a modal without any glow.
    pub fn modal_shadow(&self) -> Shadow {
        Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(36),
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
    visuals.window_corner_radius = CornerRadius::same(7);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.window_shadow = theme.modal_shadow();
    visuals.popup_shadow = Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(30),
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

    let radius = CornerRadius::same(4);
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
    style.spacing.window_margin = Margin::same(14);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.scroll.floating = true;
    style.spacing.scroll.bar_width = 8.0;
    style.text_styles = [
        (TextStyle::Body, FontId::proportional(13.0)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
        (TextStyle::Heading, FontId::proportional(16.5)),
    ]
    .into();

    ctx.set_global_style(style);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_uses_the_minimal_paper_design_tokens() {
        let scheme = crate::schemes::by_id("tokyo-night").unwrap();
        let theme = Theme::from_scheme(&scheme);
        assert!(!theme.dark);
        assert_eq!(theme.window_bg, Color32::from_rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(theme.surface, Color32::from_rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(theme.terminal_bg, Color32::from_rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(theme.surface_hover, Color32::from_rgb(0xF2, 0xF2, 0xEF));
        assert_eq!(theme.surface_active, Color32::from_rgb(0xF3, 0xF3, 0xF0));
        assert_eq!(theme.field_bg, Color32::from_rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(theme.border, Color32::from_rgb(0xDC, 0xDD, 0xD9));
        assert_eq!(theme.border_strong, Color32::from_rgb(0x9A, 0x9E, 0x98));
        assert_eq!(theme.text, Color32::from_rgb(0x17, 0x18, 0x1A));
        assert_eq!(theme.muted, Color32::from_rgb(0x5E, 0x61, 0x66));
        assert_eq!(theme.faint, Color32::from_rgb(0x97, 0x9B, 0x9F));
        assert_eq!(theme.accent, Color32::from_rgb(0x17, 0x18, 0x1A));
        assert_eq!(theme.tab_active, Color32::from_rgb(0xF3, 0xF3, 0xF0));
        assert_eq!(theme.divider, Color32::from_rgb(0xE1, 0xE2, 0xDE));
        assert_eq!(theme.green_fg, Color32::from_rgb(0x2E, 0x7D, 0x4F));
        assert_eq!(theme.amber_fg, Color32::from_rgb(0x91, 0x5C, 0x00));
        assert_eq!(theme.blue_fg, Color32::from_rgb(0x17, 0x18, 0x1A));
    }

    #[test]
    fn terminal_colours_still_come_from_the_scheme() {
        let scheme = crate::schemes::by_id("dracula").unwrap();
        let theme = Theme::from_scheme(&scheme);
        assert_eq!(theme.term.ansi, scheme.ansi);
        assert_eq!(theme.term.cursor, scheme.cursor);
        // The paper shell stays light while the chosen scheme still owns the
        // terminal canvas and ANSI palette.
        assert_eq!(theme.term.background, scheme.background);
        assert_eq!(theme.term.foreground, scheme.foreground);
        assert_eq!(theme.term.cursor, scheme.cursor);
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
