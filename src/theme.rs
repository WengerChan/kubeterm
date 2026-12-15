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
    pub on_accent: Color32,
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
    /// The palette motty's `paletteFromScheme` produces, extended with the few
    /// tokens the refined chrome needs. For a dark scheme the ladder climbs from the
    /// scheme background towards white; a light scheme instead shadows the background.
    pub fn from_scheme(scheme: &Scheme) -> Theme {
        let background = scheme.background;
        let foreground = scheme.foreground;
        let dark = scheme.is_dark();
        let white = [255u8, 255, 255];
        let black = [0u8, 0, 0];
        let towards = |t: f32| mix(background, if dark { white } else { black }, t);
        // A "well" that goes the other way: darker than the terminal in dark mode,
        // purer white than the tinted surface in light mode.
        let well = |t: f32| mix(background, if dark { black } else { white }, t);

        // Unified canvas: the chrome, sidebar and terminal share one ground (the
        // "quiet precision" workbench rule); depth comes from hairlines and
        // sunken/elevated controls, not from a stack of tinted bands.
        let bar_bg = background;
        let bar_top = towards(0.11);
        let surface = towards(0.075);
        let surface_hover = towards(0.12);
        let surface_active = towards(0.18);
        let field_bg = well(if dark { 0.14 } else { 0.55 });
        let border = towards(0.15);
        let border_strong = towards(0.26);
        let muted = mix(background, foreground, 0.64);
        let faint = mix(background, foreground, 0.42);

        let accent_rgb = scheme.ansi[4];
        let accent = rgb(accent_rgb);
        let accent_hover = rgb(mix(accent_rgb, if dark { white } else { black }, 0.18));
        let accent_soft = Theme::alpha(accent, if dark { 40 } else { 30 });
        let on_accent = if luminance(rgb_of(accent)) > 0.55 {
            Color32::from_rgb(8, 10, 14)
        } else {
            Color32::from_rgb(250, 250, 252)
        };
        Theme {
            dark,
            window_bg: rgb(background),
            bar_bg: rgb(bar_bg),
            bar_top: rgb(bar_top),
            surface: rgb(surface),
            surface_hover: rgb(surface_hover),
            surface_active: rgb(surface_active),
            field_bg: rgb(field_bg),
            border: rgb(border),
            border_strong: rgb(border_strong),
            text: rgb(foreground),
            muted: rgb(muted),
            faint: rgb(faint),
            accent,
            accent_hover,
            accent_soft,
            on_accent,
            danger: rgb(scheme.ansi[1]),
            success: rgb(scheme.ansi[2]),
            warning: rgb(scheme.ansi[3]),
            tab_hover: rgb(towards(0.06)),
            // The active tab is the terminal background itself: it reads as one
            // continuous surface with the grid below, like a browser tab.
            tab_active: rgb(background),
            tab_close_hot: rgb(towards(0.24)),
            status_bg: rgb(background),
            divider: rgb(towards(0.11)),
            scrollbar_track: rgb(towards(0.02)),
            scrollbar_thumb: rgb(mix(background, foreground, 0.26)),
            scrollbar_thumb_hover: rgb(mix(background, foreground, 0.45)),
            term: TermPalette {
                background,
                foreground,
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
    fn chrome_is_derived_from_the_scheme_background() {
        let scheme = crate::schemes::by_id("tokyo-night").unwrap();
        let theme = Theme::from_scheme(&scheme);
        assert!(theme.dark);
        assert_eq!(theme.window_bg, rgb(scheme.background));
        // The workbench sits on one unified ground; only hover lifts a tab.
        assert_eq!(theme.bar_bg, theme.window_bg);
        assert_eq!(theme.status_bg, theme.window_bg);
        assert!(luminance(rgb_of(theme.tab_hover)) > luminance(rgb_of(theme.window_bg)));
        assert_eq!(theme.tab_active, theme.window_bg);
        // dialogs float above the canvas, controls above dialogs
        assert!(luminance(rgb_of(theme.surface)) > luminance(rgb_of(theme.window_bg)));
        assert!(luminance(rgb_of(theme.surface_hover)) > luminance(rgb_of(theme.surface)));
        // the terminal paints the scheme itself, not a hard-coded palette
        assert_eq!(theme.term.background, scheme.background);
        assert_eq!(theme.term.ansi[4], scheme.ansi[4]);
    }

    #[test]
    fn a_light_scheme_gives_a_light_theme() {
        let scheme = crate::schemes::by_id("github-light").unwrap();
        let theme = Theme::from_scheme(&scheme);
        assert!(!theme.dark);
        assert!(luminance(rgb_of(theme.window_bg)) > 0.8);
        assert!(luminance(rgb_of(theme.text)) < 0.3);
        // light chrome shares the terminal ground too
        assert_eq!(theme.bar_bg, theme.window_bg);
    }

    #[test]
    fn every_builtin_scheme_derives_a_theme() {
        for scheme in crate::schemes::builtin() {
            let theme = Theme::from_scheme(&scheme);
            assert_eq!(theme.dark, scheme.is_dark());
            assert_eq!(theme.term.ansi, scheme.ansi);
            assert_eq!(theme.tab_active, theme.window_bg);
            assert_ne!(theme.accent, theme.surface);
        }
    }
}
