//! The app's visual language, derived from the selected terminal scheme the way
//! motty does it: chrome colours are mixes of the scheme background towards white
//! (dark schemes) or black (light schemes), so one scheme re-skins the whole window.
//! The terminal grid consumes `TermPalette` through its own canvas.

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
    pub surface: Color32,
    pub surface_hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub tab: Color32,
    pub tab_hover: Color32,
    pub tab_active: Color32,
    pub tab_close_hot: Color32,
    pub status_bg: Color32,
    pub divider: Color32,
    pub scrollbar_track: Color32,
    pub scrollbar_thumb: Color32,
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
    /// The palette motty's `paletteFromScheme` produces: for a dark scheme the
    /// chrome sits 4% (shell) to 24% (close-button hot) of the way from the scheme
    /// background towards white; a light scheme instead shadows the background.
    pub fn from_scheme(scheme: &Scheme) -> Theme {
        let background = scheme.background;
        let foreground = scheme.foreground;
        let dark = scheme.is_dark();
        let white = [255u8, 255, 255];
        let toward = |t: f32| mix(background, if dark { white } else { [0, 0, 0] }, t);
        let (shell, surface, surface_hover, border, tab, tab_hover, tab_active, tab_close_hot) =
            if dark {
                (
                    toward(0.04),
                    toward(0.07),
                    toward(0.11),
                    toward(0.15),
                    toward(0.07),
                    toward(0.12),
                    toward(0.19),
                    toward(0.24),
                )
            } else {
                (
                    toward(0.05),
                    mix(background, white, 0.45),
                    toward(0.04),
                    toward(0.11),
                    toward(0.08),
                    toward(0.03),
                    mix(background, white, 0.45),
                    toward(0.07),
                )
            };
        let accent = rgb(scheme.ansi[4]);
        let on_accent = if luminance(rgb_of(accent)) > 0.55 {
            Color32::from_rgb(8, 10, 14)
        } else {
            Color32::from_rgb(250, 250, 252)
        };
        Theme {
            dark,
            window_bg: rgb(background),
            bar_bg: rgb(shell),
            surface: rgb(surface),
            surface_hover: rgb(surface_hover),
            border: rgb(border),
            text: rgb(foreground),
            muted: rgb(mix(background, foreground, 0.58)),
            accent,
            on_accent,
            danger: rgb(scheme.ansi[1]),
            success: rgb(scheme.ansi[2]),
            warning: rgb(scheme.ansi[3]),
            tab: rgb(tab),
            tab_hover: rgb(tab_hover),
            tab_active: rgb(tab_active),
            tab_close_hot: rgb(tab_close_hot),
            status_bg: rgb(shell),
            divider: rgb(border),
            scrollbar_track: rgb(surface),
            scrollbar_thumb: rgb(mix(background, foreground, 0.32)),
            term: TermPalette {
                background,
                foreground,
                cursor: scheme.cursor,
                ansi: scheme.ansi,
            },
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
    visuals.window_stroke = Stroke::new(1.0_f32, theme.border);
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
    visuals.extreme_bg_color = theme.window_bg;
    visuals.faint_bg_color = theme.surface;
    visuals.code_bg_color = theme.surface;
    visuals.hyperlink_color = theme.accent;
    visuals.warn_fg_color = theme.warning;
    visuals.error_fg_color = theme.danger;
    let accent = rgb_of(theme.accent);
    visuals.selection.bg_fill =
        Color32::from_rgba_unmultiplied(accent[0], accent[1], accent[2], 70);
    visuals.selection.stroke = Stroke::new(1.0_f32, theme.accent);

    let radius = CornerRadius::same(6);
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
    hovered.bg_stroke = Stroke::new(1.0_f32, theme.border);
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
    open.bg_stroke = Stroke::new(1.0_f32, theme.border);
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
        assert_ne!(theme.bar_bg, theme.window_bg);
        // motty's ladder: tab < tabHover < tabActive
        assert!(luminance(rgb_of(theme.tab_active)) > luminance(rgb_of(theme.tab_hover)));
        assert!(luminance(rgb_of(theme.tab_hover)) > luminance(rgb_of(theme.tab)));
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
    }

    #[test]
    fn every_builtin_scheme_derives_a_theme() {
        for scheme in crate::schemes::builtin() {
            let theme = Theme::from_scheme(&scheme);
            assert_eq!(theme.dark, scheme.is_dark());
            assert_eq!(theme.term.ansi, scheme.ansi);
        }
    }
}
